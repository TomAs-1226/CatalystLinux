//! Writing Ghost's results where FrcCatalyst reads them (spec §6.6).
//!
//! * **CSV**: `ghosts/<name>.rebuilt.csv`, in exactly the format FrcCatalyst's
//!   `GhostReplay` writes (`# Catalyst ghost replay — t,x,y,thetaDeg`), so the
//!   robot can replay it unchanged as the ghost named `<name>.rebuilt`.
//! * **NetworkTables**, through `catalyst-nt`: `Ghost/Pose` (`struct:Pose2d`),
//!   `Ghost/Ref` (`struct:Pose2d[]`) and `Ghost/State` (a string), under
//!   `/Catalyst/`. The base key is configurable: see [`GhostTopics`].
//!
//! These are the only functions in the Ghost crates that touch files or the
//! network.

use std::path::{Path, PathBuf};

use ghost_replay::Sample;

use crate::{Pose2, RebuildState};

/// Where the rebuilt CSV for `name` goes under `dir`:
/// `<dir>/ghosts/<name>.rebuilt.csv`.
pub fn rebuilt_path(dir: &str, name: &str) -> PathBuf {
    Path::new(dir).join("ghosts").join(format!("{name}.rebuilt.csv"))
}

/// Write a rebuilt trajectory as `<dir>/ghosts/<name>.rebuilt.csv`, and
/// return the path. The format is FrcCatalyst's own.
pub fn write_rebuilt_csv(name: &str, dir: &str, samples: &[Sample]) -> Result<PathBuf, ghost_replay::Error> {
    let path = rebuilt_path(dir, name);
    ghost_replay::write_file(&path, samples)?;
    Ok(path)
}

/// Where the Ghost topics live, under `/Catalyst/`.
///
/// The spec puts them at `Ghost/{Pose,Ref,State}`. FrcCatalyst's own
/// `GhostReplay` also publishes `Ghost/Pose` (the plain replayed ghost) from
/// the roboRIO; if both run at once, give the Arc another base, e.g.
/// `Ghost/Rebuilt`, so the two do not fight over one topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhostTopics {
    pub base: String,
}

impl Default for GhostTopics {
    fn default() -> Self {
        GhostTopics { base: "Ghost".into() }
    }
}

impl GhostTopics {
    pub fn pose(&self) -> String {
        format!("{}/Pose", self.base)
    }
    pub fn reference(&self) -> String {
        format!("{}/Ref", self.base)
    }
    pub fn state(&self) -> String {
        format!("{}/State", self.base)
    }
}

/// What Ghost publishes into. `catalyst_nt::Publisher` is one; tests use a
/// recorder.
pub trait GhostSink {
    /// A `Pose2d`: metres, radians.
    fn pose2d(&mut self, key: &str, x_m: f64, y_m: f64, theta_rad: f64) -> Result<(), String>;
    /// A `Pose2d[]` of `(x m, y m, theta rad)`.
    fn pose2d_array(&mut self, key: &str, poses: &[(f64, f64, f64)]) -> Result<(), String>;
    /// A string.
    fn string(&mut self, key: &str, value: &str) -> Result<(), String>;
}

impl GhostSink for catalyst_nt::Publisher {
    fn pose2d(&mut self, key: &str, x_m: f64, y_m: f64, theta_rad: f64) -> Result<(), String> {
        self.set_pose2d(key, x_m, y_m, theta_rad)
    }
    fn pose2d_array(&mut self, key: &str, poses: &[(f64, f64, f64)]) -> Result<(), String> {
        self.set_pose2d_array(key, poses)
    }
    fn string(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.set(key, catalyst_nt::Value::String(value.to_string()))
    }
}

fn wpilib(p: Pose2) -> (f64, f64, f64) {
    (p.x, p.y, p.theta_deg.to_radians())
}

/// Stage Ghost's current pose, the reference points to show, and its state.
/// With a `catalyst_nt::Publisher`, call its `flush()` afterwards.
///
/// `reference` is drawn as-is: pass the whole path once, or the part ahead
/// of the robot each cycle (a few hundred points is fine).
pub fn publish_rebuilt(
    sink: &mut impl GhostSink,
    topics: &GhostTopics,
    pose: Pose2,
    reference: &[Pose2],
    state: RebuildState,
) -> Result<(), String> {
    let (x, y, th) = wpilib(pose);
    sink.pose2d(&topics.pose(), x, y, th)?;
    let r: Vec<(f64, f64, f64)> = reference.iter().copied().map(wpilib).collect();
    sink.pose2d_array(&topics.reference(), &r)?;
    sink.string(&topics.state(), state.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder(Vec<String>);

    impl GhostSink for Recorder {
        fn pose2d(&mut self, key: &str, x: f64, y: f64, th: f64) -> Result<(), String> {
            self.0.push(format!("{key} pose {x:.3} {y:.3} {th:.4}"));
            Ok(())
        }
        fn pose2d_array(&mut self, key: &str, poses: &[(f64, f64, f64)]) -> Result<(), String> {
            self.0.push(format!("{key} poses {}", poses.len()));
            Ok(())
        }
        fn string(&mut self, key: &str, value: &str) -> Result<(), String> {
            self.0.push(format!("{key} = {value}"));
            Ok(())
        }
    }

    fn sample(t: f64, x: f64, y: f64, th: f64) -> Sample {
        Sample { t, pose: Pose2 { x, y, theta_deg: th } }
    }

    #[test]
    fn rebuilt_csv_round_trips_in_frccatalyst_format() {
        let dir = std::env::temp_dir().join(format!("ghost-landing-{}", std::process::id()));
        let dir = dir.to_str().unwrap();
        let s = [sample(0.0, 1.0, 2.0, 30.0), sample(0.5, 1.5, 2.25, -179.5)];
        let path = write_rebuilt_csv("auto-left", dir, &s).unwrap();
        assert!(path.ends_with("ghosts/auto-left.rebuilt.csv"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Catalyst ghost replay — t,x,y,thetaDeg\n0.000000,1.0000,2.0000,30.000\n"));
        // FrcCatalyst (and ghost-replay) read it back as the ghost "auto-left.rebuilt".
        let back = ghost_replay::load(dir, "auto-left.rebuilt").unwrap();
        assert_eq!(back, s.to_vec());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn publishes_pose_ref_and_state_in_wpilib_units() {
        let mut r = Recorder::default();
        let path = [Pose2 { x: 0.0, y: 0.0, theta_deg: 0.0 }, Pose2 { x: 1.0, y: 0.0, theta_deg: 90.0 }];
        publish_rebuilt(&mut r, &GhostTopics::default(), Pose2 { x: 1.0, y: 2.0, theta_deg: 180.0 }, &path, RebuildState::Follow)
            .unwrap();
        assert_eq!(r.0, vec!["Ghost/Pose pose 1.000 2.000 3.1416", "Ghost/Ref poses 2", "Ghost/State = FOLLOW"]);
    }

    #[test]
    fn topics_can_move_off_frccatalysts_own() {
        let t = GhostTopics { base: "Ghost/Rebuilt".into() };
        assert_eq!((t.pose(), t.reference(), t.state()), ("Ghost/Rebuilt/Pose".into(), "Ghost/Rebuilt/Ref".into(), "Ghost/Rebuilt/State".into()));
    }
}
