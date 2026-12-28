//! Flow-sensor calibration: the arithmetic behind `ghostd calibrate`.
//!
//! The PMW3901 reports how far the carpet moved under it, in counts, along
//! its own two axes. To turn that into the robot's travel, ghostd needs four
//! numbers, and each comes from one move on the real robot:
//!
//! 1. **Push** the robot straight forward a measured distance. The counts'
//!    length over the distance is the counts per metre (`FLOW_CPM`); their
//!    direction is how the sensor is turned on the robot (`FLOW_ROTATE`).
//! 2. **Strafe** it a measured distance to its left (a swerve robot can).
//!    If, after the rotation, that reads as travel to the *right*, the sensor
//!    sees the carpet mirrored (`FLOW_MIRROR`), as a board fitted upside down
//!    does.
//! 3. **Spin** it on the spot. Spinning moves the carpet under a sensor that
//!    is not at the centre of rotation, and that false travel is
//!    `ω × r` for the sensor's offset `r`. Fitting the counts against the
//!    gyro's rate gives the offset (`FLOW_OFFSET`). The fit finds the offset
//!    as the gyro sees it, so a gyro whose sign is reversed only flips the
//!    fitted offset; `FLOW_SIGN` stays `+1` and the compensation is right
//!    either way.
//!
//! All pure: `main.rs` reads the sensor and the gyro.

/// How the sensor sits on the robot: its axes turned by `rotate_deg`
/// (counter-clockwise, seen from above), after an optional mirror of its y.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FlowMount {
    pub rotate_deg: f32,
    pub mirror: bool,
}

impl FlowMount {
    /// Sensor counts to the robot's frame (x forward, y left).
    pub fn to_robot(&self, dx: f32, dy: f32) -> (f32, f32) {
        let dy = if self.mirror { -dy } else { dy };
        let (s, c) = self.rotate_deg.to_radians().sin_cos();
        (c * dx - s * dy, s * dx + c * dy)
    }
}

/// Everything ghostd needs to turn flow counts into robot travel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowCalibration {
    pub counts_per_metre: f32,
    pub mount: FlowMount,
    /// The sensor's offset from the centre of rotation, robot frame, metres.
    pub offset: (f32, f32),
    /// +1, or -1 to reverse the gyro rate used for compensation.
    pub omega_sign: f32,
}

impl FlowCalibration {
    /// One frame's travel in the robot's frame, metres, with the false travel
    /// from turning at `omega_z` rad/s for `dt` seconds taken out.
    pub fn travel(&self, dx: i16, dy: i16, omega_z: f32, dt: f32) -> (f32, f32) {
        let (rx, ry) = self.mount.to_robot(dx as f32, dy as f32);
        let (mx, my) = (rx / self.counts_per_metre, ry / self.counts_per_metre);
        let w = omega_z * self.omega_sign * dt;
        // The carpet moves under the sensor by ω × r while the robot turns.
        (mx + w * self.offset.1, my - w * self.offset.0)
    }
}

/// From a straight push forward of `metres`: counts per metre, and the
/// rotation that turns the counts' direction onto the robot's +x.
pub fn fit_push(sum_dx: f64, sum_dy: f64, metres: f64) -> Result<(f32, f32), String> {
    let counts = sum_dx.hypot(sum_dy);
    if metres.is_nan() || metres <= 0.05 {
        return Err(format!("push distance {metres} m: push at least 0.05 m (1 m or more is better)"));
    }
    if counts < 100.0 {
        return Err(format!("only {counts:.0} counts over {metres} m: is the sensor reading the carpet?"));
    }
    // The counts point along sensor angle a; the robot's +x is that direction,
    // so the sensor's axes are turned by -a on the robot.
    let a = sum_dy.atan2(sum_dx).to_degrees();
    Ok(((counts / metres) as f32, (-a) as f32))
}

/// From a strafe to the robot's left: whether the sensor's y is mirrored.
pub fn fit_mirror(sum_dx: f64, sum_dy: f64, rotate_deg: f32) -> Result<bool, String> {
    let (x, y) = FlowMount { rotate_deg, mirror: false }.to_robot(sum_dx as f32, sum_dy as f32);
    if y.abs() < 100.0 {
        return Err(format!("the strafe read {y:.0} counts sideways: strafe further to the left"));
    }
    if x.abs() > y.abs() * 0.5 {
        return Err(format!("the strafe read ({x:.0}, {y:.0}) counts: mostly forward, not sideways"));
    }
    Ok(y < 0.0)
}

/// From the push forward and the strafe left together: counts per metre and
/// the mount. A mirrored sensor turns the push's direction the other way, so
/// the rotation is taken again once the mirror is known.
pub fn fit_mount(push: (f64, f64), push_metres: f64, strafe: (f64, f64)) -> Result<(f32, FlowMount), String> {
    let (cpm, rotate_deg) = fit_push(push.0, push.1, push_metres)?;
    let mirror = fit_mirror(strafe.0, strafe.1, rotate_deg)?;
    let rotate_deg = if mirror { fit_push(push.0, -push.1, push_metres)?.1 } else { rotate_deg };
    Ok((cpm, FlowMount { rotate_deg, mirror }))
}

/// One frame of a spin: the counts already in the robot's frame, the gyro's
/// yaw rate (rad/s) and the frame's length (s).
#[derive(Debug, Clone, Copy)]
pub struct SpinFrame {
    pub robot_counts: (f32, f32),
    pub omega: f32,
    pub dt: f32,
}

/// The fitted offset from a spin on the spot, and how well it fits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpinFit {
    /// Metres, robot frame, as the gyro sees it (see the module docs).
    pub offset: (f32, f32),
    /// Radians the robot turned, by the gyro.
    pub turned_rad: f32,
    /// Root-mean-square travel left after compensation, metres per frame.
    pub residual_m: f32,
}

/// Least squares for the offset: while spinning in place, each frame's
/// travel should be all false travel, `(-w·oy, w·ox)` with `w = ω·dt`.
pub fn fit_spin(frames: &[SpinFrame], counts_per_metre: f32) -> Result<SpinFit, String> {
    let (mut ww, mut xw, mut yw, mut turned) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for f in frames {
        let w = f64::from(f.omega) * f64::from(f.dt);
        let (x, y) = (f64::from(f.robot_counts.0), f64::from(f.robot_counts.1));
        let cpm = f64::from(counts_per_metre);
        ww += w * w;
        xw += x / cpm * w;
        yw += y / cpm * w;
        turned += w;
    }
    if turned.abs() < std::f64::consts::PI {
        return Err(format!("the gyro saw {:.0} degrees of turning: spin at least half a turn", turned.to_degrees()));
    }
    let offset = ((yw / ww) as f32, (-xw / ww) as f32);
    let cal = FlowCalibration {
        counts_per_metre,
        mount: FlowMount::default(),
        offset,
        omega_sign: 1.0,
    };
    let mut sq = 0.0f64;
    for f in frames {
        // The counts are already in the robot's frame: travel() with an
        // identity mount, via the same arithmetic ghostd runs.
        let (rx, ry) = f.robot_counts;
        let (mx, my) = cal.travel(rx.round() as i16, ry.round() as i16, f.omega, f.dt);
        sq += f64::from(mx).powi(2) + f64::from(my).powi(2);
    }
    let residual_m = (sq / frames.len().max(1) as f64).sqrt() as f32;
    Ok(SpinFit { offset, turned_rad: turned as f32, residual_m })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sensor turned 90° and mirrored, 4500 counts per metre, 0.12 m
    /// ahead and 0.05 m left of the centre: what it would report.
    fn sensor(robot_dx_m: f32, robot_dy_m: f32, omega: f32, dt: f32) -> (i16, i16) {
        let cpm = 4500.0;
        let (ox, oy) = (0.12f32, 0.05f32);
        // True travel of the carpet under the sensor in the robot frame.
        let w = omega * dt;
        let (tx, ty) = (robot_dx_m - w * oy, robot_dy_m + w * ox);
        // Robot frame → sensor frame: inverse of to_robot with rotate 90, mirror.
        let (s, c) = 90f32.to_radians().sin_cos();
        let (sx, sy) = (c * tx + s * ty, -s * tx + c * ty);
        ((sx * cpm).round() as i16, (-sy * cpm).round() as i16)
    }

    #[test]
    fn to_robot_turns_and_mirrors() {
        let m = FlowMount { rotate_deg: 90.0, mirror: false };
        let (x, y) = m.to_robot(1.0, 0.0);
        assert!(x.abs() < 1e-6 && (y - 1.0).abs() < 1e-6);
        let m = FlowMount { rotate_deg: 0.0, mirror: true };
        assert_eq!(m.to_robot(2.0, 3.0), (2.0, -3.0));
    }

    #[test]
    fn push_strafe_spin_recover_the_sensor() {
        // 1. Push 1.5 m forward in 75 frames.
        let (mut sx, mut sy) = (0.0f64, 0.0f64);
        for _ in 0..75 {
            let (dx, dy) = sensor(0.02, 0.0, 0.0, 0.02);
            sx += f64::from(dx);
            sy += f64::from(dy);
        }
        let push = (sx, sy);

        // 2. Strafe 1 m left.
        let (mut sx, mut sy) = (0.0f64, 0.0f64);
        for _ in 0..50 {
            let (dx, dy) = sensor(0.0, 0.02, 0.0, 0.02);
            sx += f64::from(dx);
            sy += f64::from(dy);
        }
        let (cpm, mount) = fit_mount(push, 1.5, (sx, sy)).unwrap();
        assert!((cpm - 4500.0).abs() < 10.0, "{cpm}");
        assert!(mount.mirror, "{mount:?}");
        let fwd = sensor(0.02, 0.0, 0.0, 0.02);
        let (x, y) = mount.to_robot(f32::from(fwd.0), f32::from(fwd.1));
        assert!((x / cpm - 0.02).abs() < 1e-3 && (y / cpm).abs() < 1e-3, "forward reads ({x}, {y})");
        let left = sensor(0.0, 0.02, 0.0, 0.02);
        let (x, y) = mount.to_robot(f32::from(left.0), f32::from(left.1));
        assert!((x / cpm).abs() < 1e-3 && (y / cpm - 0.02).abs() < 1e-3, "left reads ({x}, {y})");

        // 3. Spin a full turn in place at 2 rad/s.
        let frames: Vec<SpinFrame> = (0..160)
            .map(|_| {
                let (dx, dy) = sensor(0.0, 0.0, 2.0, 0.02);
                SpinFrame { robot_counts: mount.to_robot(dx as f32, dy as f32), omega: 2.0, dt: 0.02 }
            })
            .collect();
        let fit = fit_spin(&frames, cpm).unwrap();
        assert!((fit.offset.0 - 0.12).abs() < 0.01 && (fit.offset.1 - 0.05).abs() < 0.01, "{fit:?}");
        assert!(fit.residual_m < 2e-4, "{fit:?}");

        // And the whole calibration takes the spin out of a drive that turns.
        let cal = FlowCalibration { counts_per_metre: cpm, mount, offset: fit.offset, omega_sign: 1.0 };
        let (dx, dy) = sensor(0.02, 0.01, 1.5, 0.02);
        let (mx, my) = cal.travel(dx, dy, 1.5, 0.02);
        assert!((mx - 0.02).abs() < 5e-4 && (my - 0.01).abs() < 5e-4, "({mx}, {my})");
    }

    #[test]
    fn a_reversed_gyro_only_flips_the_fitted_offset() {
        let frames: Vec<SpinFrame> = (0..160)
            .map(|_| {
                // Robot-frame counts of a sensor 0.1 m ahead, spinning at +2 rad/s,
                // but the gyro reports -2.
                let w = 2.0f32 * 0.02;
                SpinFrame { robot_counts: (0.0, w * 0.1 * 4000.0), omega: -2.0, dt: 0.02 }
            })
            .collect();
        let fit = fit_spin(&frames, 4000.0).unwrap();
        assert!((fit.offset.0 + 0.1).abs() < 1e-3, "{fit:?}");
        let cal = FlowCalibration {
            counts_per_metre: 4000.0,
            mount: FlowMount::default(),
            offset: fit.offset,
            omega_sign: 1.0,
        };
        // 0.04 rad × 0.1 m × 4000 counts/m = 16 counts of false travel.
        let (mx, my) = cal.travel(0, 16, -2.0, 0.02);
        assert!(mx.abs() < 1e-4 && my.abs() < 1e-4, "({mx}, {my})");
    }

    #[test]
    fn bad_moves_are_refused_with_a_reason() {
        assert!(fit_push(5.0, 0.0, 1.0).unwrap_err().contains("carpet"));
        assert!(fit_push(5000.0, 0.0, 0.0).is_err());
        assert!(fit_mirror(5000.0, 0.0, 0.0).unwrap_err().contains("sideways"));
        let few = [SpinFrame { robot_counts: (0.0, 0.0), omega: 1.0, dt: 0.02 }; 10];
        assert!(fit_spin(&few, 4000.0).unwrap_err().contains("half a turn"));
    }
}
