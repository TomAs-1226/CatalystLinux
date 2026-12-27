//! Unit tests for the smoothing pipeline and the path queries.

use super::*;
use ghost_replay::Pose;

/// Deterministic noise in [-1, 1] (a 64-bit LCG), so tests never flake.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }
}

fn sample(t: f64, x: f64, y: f64, th: f64) -> Sample {
    Sample { t, pose: Pose { x, y, theta_deg: th } }
}

/// `n + 1` samples at 50 Hz from a function of time.
fn record(n: usize, f: impl Fn(f64) -> (f64, f64, f64)) -> Vec<Sample> {
    (0..=n)
        .map(|i| {
            let t = i as f64 * 0.02;
            let (x, y, th) = f(t);
            sample(t, x, y, th)
        })
        .collect()
}

fn gaps(path: &ReferencePath) -> Vec<f64> {
    path.points.windows(2).map(|p| (p[1].x - p[0].x).hypot(p[1].y - p[0].y)).collect()
}

fn assert_consistent(path: &ReferencePath) {
    assert_eq!(path.points.len(), path.curvature.len());
    assert_eq!(path.points.len(), path.speed.len());
    assert!(path.arc_len.is_finite() && path.arc_len >= 0.0);
    for (i, p) in path.points.iter().enumerate() {
        assert!(p.x.is_finite() && p.y.is_finite(), "point {i} not finite: {p:?}");
        assert!(p.theta_deg > -180.0 && p.theta_deg <= 180.0, "heading {i} not wrapped: {p:?}");
        assert!(path.curvature[i].is_finite() && path.speed[i].is_finite());
    }
}

/// Gaps all equal to `spacing()` (to `rel`), and never above `arc`.
fn assert_even(path: &ReferencePath, arc: f64, rel: f64) {
    let sp = path.spacing();
    assert!(sp <= arc + 1e-12, "spacing {sp} over {arc}");
    for (i, g) in gaps(path).iter().enumerate() {
        assert!((g - sp).abs() <= rel * sp, "gap {i} = {g}, spacing {sp}");
    }
}

// --------------------------------------------------------------------------
// Shape.

#[test]
fn noisy_straight_line_comes_out_straight_and_evenly_spaced() {
    let mut nz = Noise(7);
    let raw: Vec<Sample> = record(200, |t| (1.5 * t, 0.0, 0.0))
        .into_iter()
        .map(|mut s| {
            s.pose.x += 0.005 * nz.next();
            s.pose.y += 0.005 * nz.next();
            s
        })
        .collect();
    let p = SmoothParams::default();
    let path = smooth(&raw, &p);
    assert_consistent(&path);
    assert!((path.arc_len - 6.0).abs() < 0.05, "length {}", path.arc_len);
    assert_even(&path, p.resample_arc, 1e-3);
    let max_y = path.points.iter().map(|q| q.y.abs()).fold(0.0, f64::max);
    assert!(max_y < 0.004, "max |y| = {max_y}");
    let max_k = path.curvature.iter().map(|k| k.abs()).fold(0.0, f64::max);
    assert!(max_k < 0.25, "max |curvature| = {max_k}");
    // Monotone along x.
    assert!(path.points.windows(2).all(|w| w[1].x > w[0].x));
}

fn circle(r: f64, ccw: bool, noise: f64) -> Vec<Sample> {
    let mut nz = Noise(42);
    let omega = if ccw { 1.0 / r } else { -1.0 / r }; // 1 m/s
    record(470, move |t| {
        let a = omega * t - std::f64::consts::FRAC_PI_2 * omega.signum();
        (r * a.cos(), r * a.sin(), 0.0)
    })
    .into_iter()
    .map(|mut s| {
        s.pose.x += noise * nz.next();
        s.pose.y += noise * nz.next();
        s
    })
    .collect()
}

#[test]
fn circle_gives_curvature_one_over_r_turning_left() {
    // ±2 mm of noise on every 20 ms sample.
    let r = 2.0;
    let path = smooth(&circle(r, true, 0.002), &SmoothParams::default());
    assert_consistent(&path);
    assert!((path.arc_len - 9.4).abs() < 0.1, "length {}", path.arc_len);
    assert_even(&path, 0.05, 1e-3);
    let n = path.len();
    for i in 6..n - 6 {
        let k = path.curvature[i];
        assert!((k - 1.0 / r).abs() < 0.08, "curvature[{i}] = {k}");
        let q = path.points[i];
        assert!((q.x.hypot(q.y) - r).abs() < 0.01, "point {i} off the circle: {q:?}");
    }
    // Ends keep the turn (parabolic run-out, not natural zero curvature).
    assert!((path.curvature[0] - 0.5).abs() < 0.15, "start curvature {}", path.curvature[0]);
    assert!((path.curvature[n - 1] - 0.5).abs() < 0.15, "end curvature {}", path.curvature[n - 1]);
}

#[test]
fn clockwise_circle_has_negative_curvature() {
    let path = smooth(&circle(1.0, false, 0.002), &SmoothParams::default());
    assert_consistent(&path);
    for (i, k) in path.curvature.iter().enumerate() {
        assert!((k + 1.0).abs() < 0.1, "curvature[{i}] = {k}");
    }
}

#[test]
fn a_clean_circle_is_exact_away_from_the_ends() {
    let path = smooth(&circle(1.0, true, 0.0), &SmoothParams::default());
    let n = path.len();
    for (i, k) in path.curvature.iter().enumerate().take(n - 10).skip(10) {
        assert!((k - 1.0).abs() < 0.01, "curvature[{i}] = {k}");
    }
    for (i, k) in path.curvature.iter().enumerate() {
        assert!((k - 1.0).abs() < 0.05, "curvature[{i}] = {k}");
    }
}

#[test]
fn a_wider_window_smooths_noisy_curvature_more() {
    let err = |win: usize| {
        let p = SmoothParams { median_window: win, ..SmoothParams::default() };
        let path = smooth(&circle(2.0, true, 0.003), &p);
        path.curvature.iter().map(|k| (k - 0.5).abs()).fold(0.0, f64::max)
    };
    let (e5, e9) = (err(5), err(9));
    assert!(e5 < 0.12, "window 5: {e5}");
    assert!(e9 < 0.7 * e5, "window 9: {e9} vs window 5: {e5}");
}

#[test]
fn curvature_is_continuous() {
    // A straight then a constant-radius turn: the spline has no curvature
    // jumps between neighbouring points beyond what the turn-in needs.
    let raw = record(300, |t| {
        if t < 2.0 {
            (t, 0.0, 0.0)
        } else {
            let a = t - 2.0; // radius 1 at 1 m/s
            (2.0 + a.sin(), 1.0 - a.cos(), 0.0)
        }
    });
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    let max_jump = path.curvature.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
    assert!(max_jump < 0.25, "curvature jumps by {max_jump} between 5 cm points");
    let max_k = path.curvature.iter().copied().fold(f64::MIN, f64::max);
    assert!(max_k < 1.3, "overshoot: max curvature {max_k}");
}

// --------------------------------------------------------------------------
// Slips.

fn line_with_spike(spike: f64) -> Vec<Sample> {
    let mut raw = record(150, |t| (t, 0.0, 0.0));
    raw[75].pose.y += spike;
    raw
}

#[test]
fn single_slip_spike_is_suppressed() {
    let path = smooth(&line_with_spike(0.3), &SmoothParams::default());
    assert_consistent(&path);
    let max_y = path.points.iter().map(|q| q.y.abs()).fold(0.0, f64::max);
    assert!(max_y < 0.005, "spike survived: max |y| = {max_y}");
}

#[test]
fn slip_weighting_alone_suppresses_a_spike() {
    // Median off, so the weights have to do the work.
    let p = SmoothParams { median_window: 1, ..SmoothParams::default() };
    let (path, stats) = smooth_with_stats(&line_with_spike(0.3), &p);
    assert!(stats.slip_samples >= 1, "{stats:?}");
    let max_y = path.points.iter().map(|q| q.y.abs()).fold(0.0, f64::max);
    assert!(max_y < 0.01, "spike survived: max |y| = {max_y}");

    // The same smoother without the slip weights keeps most of the spike.
    let raw = line_with_spike(0.3);
    let y: Vec<f64> = raw.iter().map(|s| s.pose.y).collect();
    let t: Vec<f64> = raw.iter().map(|s| s.t).collect();
    let flat = whittaker(&t, &y, &vec![1.0; y.len()], smoothing_lambda(1));
    assert!(flat[75] > 0.1, "unweighted smoother at the spike: {}", flat[75]);
}

#[test]
fn slip_weights_flag_the_spike_and_not_clean_driving() {
    let raw = line_with_spike(0.3);
    let t: Vec<f64> = raw.iter().map(|s| s.t).collect();
    let x: Vec<f64> = raw.iter().map(|s| s.pose.x).collect();
    let y: Vec<f64> = raw.iter().map(|s| s.pose.y).collect();
    let w = slip_weights(&t, &x, &y, 12.0);
    assert!(w[75] <= 0.01, "spike weight {}", w[75]);
    assert!(w[..60].iter().all(|&wi| wi == 1.0));

    // A real 1 m-radius turn at 2 m/s pulls 4 m/s²: not a slip.
    let turn = record(200, |t| ((2.0 * t).sin(), 1.0 - (2.0 * t).cos(), 0.0));
    let (tt, tx, ty): (Vec<f64>, Vec<f64>, Vec<f64>) = (
        turn.iter().map(|s| s.t).collect(),
        turn.iter().map(|s| s.pose.x).collect(),
        turn.iter().map(|s| s.pose.y).collect(),
    );
    assert!(slip_weights(&tt, &tx, &ty, 12.0).iter().all(|&wi| wi == 1.0));
    // Detection off: all ones.
    assert!(slip_weights(&t, &x, &y, f64::INFINITY).iter().all(|&wi| wi == 1.0));
}

// --------------------------------------------------------------------------
// Heading (swerve: independent of travel).

#[test]
fn heading_wraps_the_short_way() {
    // 170° → 190° (= -170°) while driving 2 m along x.
    let raw = record(100, |t| (t, 0.0, wrap_deg(170.0 + 10.0 * t)));
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    for q in &path.points {
        assert!(wrap_deg(q.theta_deg - 180.0).abs() <= 10.5, "heading went the long way: {q:?}");
    }
    for w in path.points.windows(2) {
        assert!(wrap_deg(w[1].theta_deg - w[0].theta_deg).abs() < 1.0);
    }
    let mid = path.sample(1.0).unwrap();
    assert!(wrap_deg(mid.theta_deg - 180.0).abs() < 0.5, "mid heading {}", mid.theta_deg);
}

#[test]
fn heading_359_to_1_is_a_two_degree_step() {
    let raw = record(100, |t| (t, 0.0, if t < 1.0 { 359.0 } else { 1.0 }));
    let path = smooth(&raw, &SmoothParams::default());
    for q in &path.points {
        assert!(q.theta_deg.abs() <= 1.2, "heading {q:?}");
    }
}

#[test]
fn heading_is_not_the_direction_of_travel() {
    // Strafing along +y facing 0°.
    let raw = record(100, |t| (0.0, t, 0.0));
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert!(path.points.iter().all(|q| q.theta_deg.abs() < 1e-6));
    let dir = path.travel_direction_deg(0.5).unwrap();
    assert!((dir - 90.0).abs() < 0.5, "travel direction {dir}");

    // Driving straight along x while spinning 90°/s: the heading follows the
    // recording, a full turn and a bit, through the ±180 seam.
    let raw = record(250, |t| (t, 0.0, wrap_deg(90.0 * t)));
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    for s in [0.5, 1.0, 2.5, 3.3, 4.5] {
        let got = path.sample(s).unwrap().theta_deg;
        let want = wrap_deg(90.0 * s);
        assert!(wrap_deg(got - want).abs() < 1.5, "at s={s}: heading {got}, want {want}");
        assert!(path.travel_direction_deg(s).unwrap().abs() < 0.5);
    }
}

#[test]
fn lerp_angle_goes_the_short_way() {
    assert!((lerp_angle(350.0, 10.0, 0.5)).abs() < 1e-9);
    assert!((lerp_angle(10.0, 350.0, 0.5)).abs() < 1e-9);
    assert!((lerp_angle(170.0, -170.0, 0.5) - 180.0).abs() < 1e-9);
    assert!((lerp_angle(-170.0, 170.0, 0.25) + 175.0).abs() < 1e-9);
    assert!((lerp_angle(0.0, 90.0, 0.0)).abs() < 1e-9);
    assert!((lerp_angle(0.0, 90.0, 1.0) - 90.0).abs() < 1e-9);
    assert!((lerp_angle(720.0, 0.0, 0.3)).abs() < 1e-9);
}

// --------------------------------------------------------------------------
// Speed.

#[test]
fn speed_is_recovered_from_timing() {
    let path = smooth(&record(150, |t| (2.0 * t, 0.0, 0.0)), &SmoothParams::default());
    for (i, v) in path.speed.iter().enumerate() {
        assert!((v - 2.0).abs() < 0.02, "speed[{i}] = {v}");
    }

    // Accelerating at 1 m/s² from rest: v = sqrt(2 s).
    let path = smooth(&record(200, |t| (0.5 * t * t, 0.0, 0.0)), &SmoothParams::default());
    for s in [1.0, 2.0, 4.0, 6.0] {
        let v = path.speed_at(s).unwrap();
        let want = (2.0 * s).sqrt();
        assert!((v - want).abs() < 0.03 * want, "at s={s}: speed {v}, want {want}");
    }
}

#[test]
fn a_stop_in_the_middle_reads_as_a_stop() {
    // 1 m at 1 m/s, 1 s still (with jitter), 1 m more.
    let mut nz = Noise(3);
    let raw = record(150, |t| {
        let x = if t < 1.0 {
            t
        } else if t < 2.0 {
            1.0
        } else {
            t - 1.0
        };
        (x, 0.0, 0.0)
    })
    .into_iter()
    .map(|mut s| {
        s.pose.x += 0.001 * nz.next();
        s.pose.y += 0.001 * nz.next();
        s
    })
    .collect::<Vec<_>>();
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert!((path.arc_len - 2.0).abs() < 0.05, "length {}", path.arc_len);
    let at_stop = path.speed_at(1.0).unwrap();
    assert!(at_stop < 0.2, "speed at the stop {at_stop}");
    assert!((path.speed_at(0.5).unwrap() - 1.0).abs() < 0.05);
    assert!((path.speed_at(1.6).unwrap() - 1.0).abs() < 0.05);
}

// --------------------------------------------------------------------------
// Input handling and degenerate cases.

#[test]
fn empty_input_gives_an_empty_path() {
    let path = smooth(&[], &SmoothParams::default());
    assert!(path.is_empty());
    assert_eq!(path, ReferencePath::default());
    assert!(path.sample(0.0).is_none());
    assert!(path.project(&Pose::default()).is_none());
    assert!(path.curvature_at(0.0).is_none());
    assert!(path.speed_at(0.0).is_none());
    assert!(path.travel_direction_deg(0.0).is_none());
    assert_eq!(path.spacing(), 0.0);
}

#[test]
fn one_sample_gives_one_point() {
    let path = smooth(&[sample(0.0, 1.0, 2.0, 370.0)], &SmoothParams::default());
    assert_eq!(path.len(), 1);
    assert_eq!(path.points[0], Pose { x: 1.0, y: 2.0, theta_deg: 10.0 });
    assert_eq!(path.arc_len, 0.0);
    assert_eq!(path.curvature, vec![0.0]);
    assert_eq!(path.speed, vec![0.0]);
    let pr = path.project(&Pose { x: 4.0, y: 6.0, theta_deg: 0.0 }).unwrap();
    assert_eq!(pr.distance, 5.0);
    assert_eq!(pr.lateral_error, 0.0);
    assert!((pr.heading_error_deg + 10.0).abs() < 1e-9);
    assert!(path.travel_direction_deg(0.0).is_none());
}

#[test]
fn duplicate_and_backwards_timestamps_are_dropped() {
    let mut raw = record(100, |t| (t, 0.0, 0.0));
    raw.insert(50, raw[50]); // duplicate
    raw.insert(30, sample(0.1, 9.0, 9.0, 0.0)); // clock stepped back
    raw.push(sample(f64::NAN, 0.0, 0.0, 0.0));
    raw.push(sample(5.0, f64::INFINITY, 0.0, 0.0));
    let (path, stats) = smooth_with_stats(&raw, &SmoothParams::default());
    assert_eq!(stats.input_samples, 105);
    assert_eq!(stats.kept_samples, 101);
    assert_consistent(&path);
    assert!((path.arc_len - 2.0).abs() < 0.01);
    assert!(path.points.iter().all(|q| q.y.abs() < 1e-9));
}

#[test]
fn all_samples_at_one_time_give_one_point() {
    let raw: Vec<Sample> = (0..10).map(|i| sample(1.0, i as f64, 0.0, 0.0)).collect();
    let path = smooth(&raw, &SmoothParams::default());
    assert_eq!(path.len(), 1);
    assert_eq!(path.points[0].x, 0.0);
}

#[test]
fn standing_still_gives_the_start_pose() {
    let mut nz = Noise(11);
    let raw = record(250, |_| (3.0, 4.0, 45.0))
        .into_iter()
        .map(|mut s| {
            s.pose.x += 0.003 * nz.next();
            s.pose.y += 0.003 * nz.next();
            s.pose.theta_deg += 0.2 * nz.next();
            s
        })
        .collect::<Vec<_>>();
    let path = smooth(&raw, &SmoothParams::default());
    assert_eq!(path.len(), 1);
    assert_eq!(path.arc_len, 0.0);
    let q = path.points[0];
    assert!((q.x - 3.0).abs() < 0.005 && (q.y - 4.0).abs() < 0.005, "{q:?}");
    assert!((q.theta_deg - 45.0).abs() < 0.5, "{q:?}");
}

#[test]
fn spinning_in_place_does_not_panic_and_gives_one_point() {
    let raw = record(200, |t| (1.0, 1.0, wrap_deg(180.0 * t)));
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert_eq!(path.len(), 1);
    assert!(path.points[0].theta_deg.abs() < 1.0);
}

#[test]
fn very_short_paths() {
    // 1 cm: below half a spacing, one point.
    let path = smooth(&[sample(0.0, 0.0, 0.0, 0.0), sample(0.1, 0.01, 0.0, 0.0)], &SmoothParams::default());
    assert_eq!(path.len(), 1);

    // 3 cm: one segment.
    let path = smooth(&[sample(0.0, 0.0, 0.0, 0.0), sample(0.1, 0.03, 0.0, 20.0)], &SmoothParams::default());
    assert_consistent(&path);
    assert_eq!(path.len(), 2);
    assert!((path.arc_len - 0.03).abs() < 1e-9);
    assert!((path.points[1].theta_deg - 20.0).abs() < 1e-9);
    assert!((path.speed[0] - 0.3).abs() < 1e-9);

    // 10 cm in two samples: two 5 cm segments.
    let path = smooth(&[sample(0.0, 0.0, 0.0, 0.0), sample(0.1, 0.0, 0.1, 0.0)], &SmoothParams::default());
    assert_eq!(path.len(), 3);
    assert_even(&path, 0.05, 1e-9);

    // Three samples, a corner.
    let raw = [sample(0.0, 0.0, 0.0, 0.0), sample(0.5, 0.5, 0.0, 0.0), sample(1.0, 0.5, 0.5, 0.0)];
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert!(path.len() > 10);
    // A tight rounded corner: equal steps along the arc, so the straight-line
    // gaps across the bend run a little shorter.
    assert_even(&path, 0.05, 0.03);
}

#[test]
fn odd_parameters_fall_back_sensibly() {
    let raw = record(100, |t| (t, 0.5 * t, 0.0));
    for p in [
        SmoothParams { resample_arc: 0.0, ..SmoothParams::default() },
        SmoothParams { resample_arc: f64::NAN, ..SmoothParams::default() },
        SmoothParams { resample_arc: -1.0, ..SmoothParams::default() },
        SmoothParams { median_window: 0, ..SmoothParams::default() },
        SmoothParams { median_window: 4, ..SmoothParams::default() },
        SmoothParams { median_window: 1000, ..SmoothParams::default() },
        SmoothParams { slip_accel_thresh: 0.0, ..SmoothParams::default() },
        SmoothParams { slip_accel_thresh: f64::NAN, ..SmoothParams::default() },
        SmoothParams { resample_arc: 1.0, ..SmoothParams::default() },
    ] {
        let path = smooth(&raw, &p);
        assert_consistent(&path);
        assert!(path.len() >= 2, "{p:?}");
        assert!((path.arc_len - 5f64.sqrt()).abs() < 0.02, "{p:?}: length {}", path.arc_len);
    }
}

#[test]
fn uneven_sampling_still_resamples_evenly() {
    let mut nz = Noise(5);
    let mut t = 0.0;
    let mut raw = Vec::new();
    while t < 4.0 {
        raw.push(sample(t, t.cos() * 2.0, t.sin() * 2.0, 0.0));
        t += 0.02 + 0.015 * nz.next(); // 5–35 ms
    }
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert_even(&path, 0.05, 1e-3);
    let n = path.len();
    for i in 6..n - 6 {
        assert!((path.curvature[i] - 0.5).abs() < 0.05, "curvature[{i}] = {}", path.curvature[i]);
        assert!((path.speed[i] - 2.0).abs() < 0.1, "speed[{i}] = {}", path.speed[i]);
    }
}

#[test]
fn a_long_recording_is_handled() {
    // 150 s at 50 Hz: laps of a 3 m-radius circle at 3 m/s.
    let raw = record(7500, |t| (3.0 * t.cos(), 3.0 * t.sin(), wrap_deg(t * 30.0)));
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    assert!((path.arc_len - 450.0).abs() < 1.0, "length {}", path.arc_len);
}

// --------------------------------------------------------------------------
// Queries.

fn straight_path() -> ReferencePath {
    smooth(&record(100, |t| (t, 0.0, 0.0)), &SmoothParams::default())
}

#[test]
fn projection_on_a_straight_path() {
    let path = straight_path();
    let left = path.project(&Pose { x: 1.0, y: 0.2, theta_deg: 10.0 }).unwrap();
    assert!((left.s - 1.0).abs() < 1e-6);
    assert!((left.lateral_error - 0.2).abs() < 1e-9);
    assert!((left.distance - 0.2).abs() < 1e-9);
    assert!((left.heading_error_deg - 10.0).abs() < 1e-9);
    assert!((left.point.x - 1.0).abs() < 1e-6 && left.point.y.abs() < 1e-9);
    assert!(left.index == 19 || left.index == 20, "index {}", left.index);

    let right = path.project(&Pose { x: 0.53, y: -0.1, theta_deg: -179.0 }).unwrap();
    assert!((right.s - 0.53).abs() < 1e-6);
    assert!((right.lateral_error + 0.1).abs() < 1e-9);
    assert!((right.heading_error_deg - 181.0 + 360.0).abs() < 1e-9);

    // Past the ends: clamped, with the along-track distance in `distance`.
    let before = path.project(&Pose { x: -1.0, y: 0.3, theta_deg: 0.0 }).unwrap();
    assert_eq!(before.s, 0.0);
    assert!((before.lateral_error - 0.3).abs() < 1e-9);
    assert!((before.distance - 1.0f64.hypot(0.3)).abs() < 1e-9);
    let after = path.project(&Pose { x: 5.0, y: 0.0, theta_deg: 0.0 }).unwrap();
    assert!((after.s - path.arc_len).abs() < 1e-12);
    assert!((after.distance - 3.0).abs() < 1e-6);
}

#[test]
fn projection_heading_error_wraps() {
    let path = smooth(&record(100, |t| (t, 0.0, -179.0)), &SmoothParams::default());
    let pr = path.project(&Pose { x: 1.0, y: 0.0, theta_deg: 179.0 }).unwrap();
    assert!((pr.heading_error_deg + 2.0).abs() < 1e-6, "{}", pr.heading_error_deg);
}

#[test]
fn project_near_stays_on_the_hinted_branch() {
    // Out along y = 0 to x = 2, a U-turn, back along y = 0.4.
    let raw = record(500, |t| {
        if t < 2.0 {
            (t, 0.0, 0.0)
        } else if t < 2.0 + std::f64::consts::PI * 0.2 / 1.0 {
            let a = (t - 2.0) / 0.2; // radius 0.2 at 1 m/s
            (2.0 + 0.2 * a.sin(), 0.2 - 0.2 * a.cos(), 0.0)
        } else {
            let back = t - 2.0 - std::f64::consts::PI * 0.2;
            (2.0 - back, 0.4, 0.0)
        }
    });
    let path = smooth(&raw, &SmoothParams::default());
    assert_consistent(&path);
    let pose = Pose { x: 1.0, y: 0.15, theta_deg: 0.0 };

    let global = path.project(&pose).unwrap();
    assert!(global.s < 1.5, "nearest is the outbound branch: s = {}", global.s);
    assert!((global.lateral_error - 0.15).abs() < 0.01);

    // On the way back, x = 1 is 2 m + the half circle + 1 m along.
    let return_s = 3.0 + std::f64::consts::PI * 0.2;
    let local = path.project_near(&pose, return_s, 0.5).unwrap();
    assert!((local.s - return_s).abs() < 0.1, "local s = {}", local.s);
    // Travelling −x on y = 0.4, the pose at y = 0.15 is on the left.
    assert!((local.lateral_error - 0.25).abs() < 0.01, "lateral {}", local.lateral_error);
    assert!(local.s > 2.0);

    // Hints past the ends are clamped, not panics.
    assert!(path.project_near(&pose, -10.0, 0.1).is_some());
    assert!(path.project_near(&pose, 1e9, 0.1).is_some());
    assert!(path.project_near(&pose, f64::NAN, 0.1).is_some());
}

#[test]
fn sample_and_lookups_follow_the_points() {
    let path = straight_path();
    let sp = path.spacing();
    assert!((sp - 0.05).abs() < 1e-3);
    assert_eq!(path.station(0), 0.0);
    assert!((path.station(path.len() - 1) - path.arc_len).abs() < 1e-12);
    for i in 0..path.len() {
        let q = path.sample(path.station(i)).unwrap();
        assert!((q.x - path.points[i].x).abs() < 1e-9);
    }
    let mid = path.sample(0.025 + 0.05 * 3.0).unwrap();
    assert!((mid.x - 0.175).abs() < 1e-3);
    // Clamped.
    assert_eq!(path.sample(-1.0).unwrap(), path.points[0]);
    assert_eq!(path.sample(99.0).unwrap(), *path.points.last().unwrap());
    assert_eq!(path.sample(f64::NAN).unwrap(), path.points[0]);
    assert!(path.curvature_at(1.0).unwrap().abs() < 1e-6);
    assert!((path.speed_at(1.0).unwrap() - 1.0).abs() < 0.01);
}

// --------------------------------------------------------------------------
// Pieces.

#[test]
fn whittaker_keeps_straight_lines_and_smooths_noise() {
    let idx = |n: usize| (0..n).map(|i| i as f64).collect::<Vec<f64>>();
    let y: Vec<f64> = (0..50).map(|i| 0.3 * i as f64 - 2.0).collect();
    let z = whittaker(&idx(50), &y, &vec![1.0; 50], 40.0);
    for (a, b) in y.iter().zip(&z) {
        assert!((a - b).abs() < 1e-9);
    }
    let mut nz = Noise(9);
    let noisy: Vec<f64> = (0..400).map(|_| 0.01 * nz.next()).collect();
    let z = whittaker(&idx(400), &noisy, &vec![1.0; 400], 40.0);
    let rms = |v: &[f64]| (v.iter().map(|a| a * a).sum::<f64>() / v.len() as f64).sqrt();
    assert!(rms(&z) < 0.5 * rms(&noisy), "{} vs {}", rms(&z), rms(&noisy));
    assert_eq!(whittaker(&idx(2), &[1.0, 2.0], &[1.0, 1.0], 40.0), vec![1.0, 2.0]);

    // Unevenly sampled constant speed: still a straight line in time.
    let mut nz = Noise(4);
    let mut tt = vec![0.0];
    for _ in 1..200 {
        tt.push(tt[tt.len() - 1] + 1.0 + 0.7 * nz.next());
    }
    let y: Vec<f64> = tt.iter().map(|t| 2.0 * t + 1.0).collect();
    let z = whittaker(&tt, &y, &vec![1.0; 200], 40.0);
    for (a, b) in y.iter().zip(&z) {
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }
}

#[test]
fn median_filter_removes_a_spike_and_keeps_the_ends() {
    let v = [0.0, 1.0, 2.0, 30.0, 4.0, 5.0, 6.0];
    assert_eq!(median_filter(&v, 3), vec![0.0, 1.0, 2.0, 4.0, 5.0, 5.0, 6.0]);
    assert_eq!(median_filter(&v, 1), v.to_vec());
}

#[test]
fn unwrap_crosses_the_seam() {
    let u = unwrap_deg([170.0, 179.0, -179.0, -170.0, 10.0].into_iter());
    assert_eq!(u, vec![170.0, 179.0, 181.0, 190.0, 370.0]);
}

#[test]
fn spline_interpolates_and_runs_out_parabolically() {
    let u = [0.0, 1.0, 2.0, 3.0];
    let v = [0.0, 1.0, 4.0, 9.0]; // u²
    let s = Spline::new(&u, &v);
    for (a, b) in u.iter().zip(v) {
        assert!((s.eval(*a).0 - b).abs() < 1e-12);
    }
    // A parabola is reproduced exactly by parabolic run-out.
    let (val, d1, d2) = s.eval(1.5);
    assert!((val - 2.25).abs() < 1e-12 && (d1 - 3.0).abs() < 1e-12 && (d2 - 2.0).abs() < 1e-12);
}
