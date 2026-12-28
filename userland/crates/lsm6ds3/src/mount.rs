//! How the chip sits on the robot: an axis remap with signs, taking the
//! sensor's x/y/z into the robot frame (x forward, y left, z up — the frame
//! `sensor_merge::Obs::Imu` wants).
//!
//! Written as three words, one per robot axis, each a signed sensor axis:
//! `"x,y,z"` is the chip mounted square (the identity); `"-y,x,z"` says the
//! robot's x is the sensor's -y, the robot's y the sensor's x, and z is z
//! (the chip turned 90° about z). Only proper rotations are accepted: a
//! remap that mirrors (`"-x,y,z"`, determinant -1) cannot be a way to mount a
//! chip, and would flip the gyro's sense of rotation, so it is an error.

use std::fmt;

use crate::{Error, Result};

/// A signed axis permutation with determinant +1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mount {
    /// For each robot axis (x, y, z): which sensor axis (0..3) and its sign.
    axes: [(usize, i8); 3],
}

impl Default for Mount {
    fn default() -> Mount {
        Mount::IDENTITY
    }
}

impl Mount {
    /// The chip's axes are the robot's.
    pub const IDENTITY: Mount = Mount { axes: [(0, 1), (1, 1), (2, 1)] };

    /// Parse `"x,y,z"`-style text (commas or spaces, any case, `+` optional).
    pub fn parse(text: &str) -> Result<Mount> {
        let words: Vec<&str> = text.split([',', ' ']).map(str::trim).filter(|w| !w.is_empty()).collect();
        let bad = |why: &str| Error::Invalid(format!("mount `{text}`: {why} (as `x,y,z` or `-y,x,z`)"));
        if words.len() != 3 {
            return Err(bad("needs three axes"));
        }
        let mut axes = [(0usize, 1i8); 3];
        let mut seen = [false; 3];
        for (slot, word) in axes.iter_mut().zip(&words) {
            let w = word.to_ascii_lowercase();
            let (sign, name) = match w.strip_prefix('-') {
                Some(n) => (-1i8, n),
                None => (1i8, w.strip_prefix('+').unwrap_or(&w)),
            };
            let axis = match name {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => return Err(bad(&format!("`{word}` is not an axis"))),
            };
            if seen[axis] {
                return Err(bad(&format!("sensor axis `{name}` is used twice")));
            }
            seen[axis] = true;
            *slot = (axis, sign);
        }
        let m = Mount { axes };
        if m.determinant() != 1 {
            return Err(bad("that is a mirror image, not a rotation"));
        }
        Ok(m)
    }

    /// +1 for a rotation, -1 for a reflection.
    fn determinant(&self) -> i8 {
        let perm = [self.axes[0].0, self.axes[1].0, self.axes[2].0];
        // Parity of a permutation of three: count inversions.
        let mut inversions = 0;
        for i in 0..3 {
            for j in i + 1..3 {
                if perm[i] > perm[j] {
                    inversions += 1;
                }
            }
        }
        let parity = if inversions % 2 == 0 { 1 } else { -1 };
        parity * self.axes.iter().map(|a| a.1).product::<i8>()
    }

    /// A sensor-frame vector in the robot frame.
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        let pick = |(axis, sign): (usize, i8)| v[axis] * f32::from(sign);
        [pick(self.axes[0]), pick(self.axes[1]), pick(self.axes[2])]
    }
}

impl fmt::Display for Mount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words: Vec<String> = self
            .axes
            .iter()
            .map(|&(axis, sign)| format!("{}{}", if sign < 0 { "-" } else { "" }, ["x", "y", "z"][axis]))
            .collect();
        f.write_str(&words.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_round_trip() {
        assert_eq!(Mount::parse("x,y,z").unwrap(), Mount::IDENTITY);
        assert_eq!(Mount::parse(" +X  Y z").unwrap(), Mount::IDENTITY);
        for text in ["x,y,z", "-y,x,z", "y,-x,z", "-x,-y,z", "z,x,y", "x,-z,y", "-x,y,-z"] {
            assert_eq!(Mount::parse(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn a_quarter_turn_about_z() {
        // The chip turned 90° CCW: its +x points along the robot's +y.
        let m = Mount::parse("-y,x,z").unwrap();
        assert_eq!(m.apply([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(m.apply([0.0, 1.0, 0.0]), [-1.0, 0.0, 0.0]);
        assert_eq!(m.apply([0.0, 0.0, 9.8]), [0.0, 0.0, 9.8]);
    }

    #[test]
    fn upside_down_is_a_rotation() {
        // Flipped about x: y and z change sign; gravity reads +g up again.
        let m = Mount::parse("x,-y,-z").unwrap();
        assert_eq!(m.apply([0.0, 0.0, -9.8]), [0.0, 0.0, 9.8]);
    }

    #[test]
    fn mirrors_and_nonsense_are_refused() {
        for text in ["-x,y,z", "y,x,z", "x,y", "x,y,z,x", "x,x,z", "x,y,w", ""] {
            let e = Mount::parse(text).unwrap_err().to_string();
            assert!(e.contains("mount"), "{text}: {e}");
        }
        assert!(Mount::parse("y,x,z").unwrap_err().to_string().contains("mirror"));
    }
}
