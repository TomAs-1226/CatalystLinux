use super::*;

/// A straight path along +x from the origin, points `step` apart, every point
/// with reference heading `theta_deg` and recorded speed `speed`.
fn line_path(len: f64, step: f64, theta_deg: f64, speed: f64) -> ReferencePath {
    let n = (len / step).round() as usize + 1;
    let points: Vec<Pose2> = (0..n).map(|i| Pose2 { x: i as f64 * step, y: 0.0, theta_deg }).collect();
    ReferencePath { curvature: vec![0.0; n], speed: vec![speed; n], arc_len: (n - 1) as f64 * step, points }
}

/// A left-turning arc of radius `r` starting at the origin heading +x,
/// sweeping `sweep` radians. The reference heading follows the tangent.
fn arc_path(r: f64, sweep: f64, step: f64, speed: f64) -> ReferencePath {
    let n = (r * sweep / step).round() as usize + 1;
    let points: Vec<Pose2> = (0..n)
        .map(|i| {
            let phi = sweep * i as f64 / (n - 1) as f64;
            Pose2 { x: r * phi.sin(), y: r * (1.0 - phi.cos()), theta_deg: wrap_deg(phi.to_degrees()) }
        })
        .collect();
    ReferencePath { curvature: vec![1.0 / r; n], speed: vec![speed; n], arc_len: r * sweep, points }
}

fn pose(x: f64, y: f64, theta_deg: f64) -> Pose2 {
    Pose2 { x, y, theta_deg }
}

fn step(p: &mut Pose2, c: Command, dt: f64) {
    p.x += c.vx * dt;
    p.y += c.vy * dt;
    p.theta_deg = wrap_deg(p.theta_deg + c.omega.to_degrees() * dt);
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

// --- projection -------------------------------------------------------------

#[test]
fn projection_on_a_line() {
    let path = line_path(10.0, 0.05, 30.0, 1.0);
    let p = project(&path, 3.02, 0.5).unwrap();
    assert!((p.s - 3.02).abs() < 1e-9);
    assert!((p.lateral - 0.5).abs() < 1e-9, "left is positive");
    assert!((p.distance - 0.5).abs() < 1e-9);
    assert!((p.heading_deg - 30.0).abs() < 1e-9, "reference heading, not the tangent");
    assert!(p.tangent_deg.abs() < 1e-9);
    let q = project(&path, 3.0, -0.25).unwrap();
    assert!((q.lateral + 0.25).abs() < 1e-9, "right is negative");
    let end = project(&path, 12.0, 0.0).unwrap();
    assert!((end.s - 10.0).abs() < 1e-9 && (end.distance - 2.0).abs() < 1e-9);
    assert!((path_length(&path) - 10.0).abs() < 1e-9);
}

#[test]
fn project_near_stays_in_its_window() {
    // A path that runs out along +x and back along y = 0.2.
    let mut points: Vec<Pose2> = (0..=100).map(|i| pose(i as f64 * 0.05, 0.0, 0.0)).collect();
    points.extend((0..=100).map(|i| pose(5.0 - i as f64 * 0.05, 0.2, 180.0)));
    let n = points.len();
    let path = ReferencePath { points, curvature: vec![0.0; n], speed: vec![1.0; n], arc_len: 10.2 };
    // At (2, 0.15): globally the return leg is closer…
    let g = project(&path, 2.0, 0.15).unwrap();
    assert!(g.s > 5.0, "global projection picks the return leg, s = {}", g.s);
    // …but near s = 2 it stays on the outward leg.
    let l = project_near(&path, 2.0, 0.15, 2.0, 1.0, 1.0).unwrap();
    assert!((l.s - 2.0).abs() < 1e-9, "s = {}", l.s);
}

#[test]
fn sample_at_interpolates_and_clamps() {
    let path = arc_path(2.0, std::f64::consts::FRAC_PI_2, 0.05, 1.0);
    let mid = sample_at(&path, path_length(&path) / 2.0).unwrap();
    assert!((mid.theta_deg - 45.0).abs() < 0.5, "{mid:?}");
    let past = sample_at(&path, 1e9).unwrap();
    assert!((past.x - 2.0).abs() < 1e-6 && (past.y - 2.0).abs() < 1e-6);
    let before = sample_at(&path, -5.0).unwrap();
    assert!(before.x.abs() < 1e-12 && before.y.abs() < 1e-12);
}

// --- pure pursuit -----------------------------------------------------------

#[test]
fn pure_pursuit_converges_onto_a_straight_path() {
    let path = line_path(12.0, 0.05, 0.0, 1.5);
    let pp = PurePursuit::default();
    let mut p = pose(0.0, 1.0, 0.0);
    let dt = 0.02;
    let mut min_y = f64::INFINITY;
    for _ in 0..(5.0 / dt) as usize {
        let c = pp.command(&path, p, 1.5);
        assert!((c.speed() - 1.5).abs() < 1e-9, "full speed away from the end");
        step(&mut p, c, dt);
        min_y = min_y.min(p.y);
        if p.x > 4.0 {
            assert!(p.y.abs() < 0.05, "still {} off at x = {}", p.y, p.x);
        }
    }
    assert!(p.y.abs() < 0.01, "y = {}", p.y);
    assert!(min_y > -0.01, "no overshoot past the path: {min_y}");
    assert!(p.x > 5.0, "made progress: x = {}", p.x);
}

#[test]
fn pure_pursuit_does_not_cut_the_inside_of_a_curve() {
    // Aiming at a point on a 2 m circle 1.1 m ahead would settle ~0.3 m inside.
    let path = arc_path(2.0, std::f64::consts::PI, 0.05, 2.0);
    let pp = PurePursuit::default();
    let mut p = pose(0.0, 0.0, 0.0);
    let dt = 0.02;
    let mut worst: f64 = 0.0;
    for _ in 0..(2.5 / dt) as usize {
        let c = pp.command(&path, p, 2.0);
        step(&mut p, c, dt);
        worst = worst.max(project(&path, p.x, p.y).unwrap().distance);
    }
    assert!(worst < 0.03, "worst {worst}");
}

#[test]
fn pure_pursuit_heading_is_independent_of_travel() {
    // Drive along +x while the recorded heading says face +y.
    let path = line_path(10.0, 0.05, 90.0, 1.0);
    let pp = PurePursuit::default();
    let mut p = pose(0.0, 0.0, 0.0);
    let dt = 0.02;
    for _ in 0..(2.0 / dt) as usize {
        let c = pp.command(&path, p, 1.0);
        assert!(c.vx > 0.99 && c.vy.abs() < 1e-9, "travel stays along the path: {c:?}");
        assert!(c.omega.abs() <= pp.max_omega + 1e-12);
        step(&mut p, c, dt);
    }
    assert!((p.theta_deg - 90.0).abs() < 1.0, "heading tracked the reference: {}", p.theta_deg);
    assert!(p.y.abs() < 1e-9);
}

#[test]
fn pure_pursuit_turns_the_short_way_across_the_seam() {
    let path = line_path(5.0, 0.05, -170.0, 1.0);
    let pp = PurePursuit::default();
    let c = pp.command(&path, pose(0.0, 0.0, 170.0), 1.0);
    assert!(c.omega > 0.0, "170° → -170° is +20°, not -340°: {}", c.omega);
    assert!((c.omega - pp.heading_kp * 20f64.to_radians()).abs() < 1e-9);
    // A large error (20° → -170° is +170°) saturates at the limit.
    let c = pp.command(&path, pose(0.0, 0.0, 20.0), 1.0);
    assert!((c.omega - pp.max_omega).abs() < 1e-9, "{}", c.omega);
}

#[test]
fn pure_pursuit_slows_down_and_stops_at_the_end() {
    let path = line_path(3.0, 0.05, 0.0, 1.0);
    let pp = PurePursuit::default();
    let mut p = pose(0.0, 0.0, 0.0);
    let dt = 0.02;
    for _ in 0..(10.0 / dt) as usize {
        let c = pp.command(&path, p, 1.0);
        step(&mut p, c, dt);
    }
    assert!((p.x - 3.0).abs() < 0.01 && p.y.abs() < 1e-9, "{p:?}");
    assert!(pp.command(&path, p, 1.0).speed() < 0.05);
    assert!(pp.lookahead_for(100.0) <= pp.max_lookahead + 1e-12);
}

#[test]
fn pure_pursuit_command_near_follows_the_right_leg() {
    let mut points: Vec<Pose2> = (0..=100).map(|i| pose(i as f64 * 0.05, 0.0, 0.0)).collect();
    points.extend((0..=100).map(|i| pose(5.0 - i as f64 * 0.05, 0.2, 180.0)));
    let n = points.len();
    let path = ReferencePath { points, curvature: vec![0.0; n], speed: vec![1.0; n], arc_len: 10.2 };
    let pp = PurePursuit::default();
    let c = pp.command_near(&path, pose(2.0, 0.15, 0.0), 1.0, 2.0);
    assert!(c.vx > 0.0, "outward leg means +x: {c:?}");
}

// --- DWA --------------------------------------------------------------------

#[test]
fn dwa_follows_the_path_on_an_empty_field() {
    let path = line_path(8.0, 0.05, 45.0, 2.0);
    let dwa = Dwa::default();
    let dt = dwa.dt;
    let mut p = pose(0.0, 0.0, 0.0);
    let mut cur = Command::default();
    let mut s = 0.0;
    let mut arrived = false;
    for _ in 0..(10.0 / dt) as usize {
        let c = dwa.plan_near(p, cur, &path, &[], s).expect("nothing to hit");
        step(&mut p, c, dt);
        cur = c;
        let proj = project_near(&path, p.x, p.y, s, 1.0, 2.0).unwrap();
        s = proj.s;
        assert!(proj.distance < 0.05, "left the path by {} at s = {s}", proj.distance);
        assert!(c.speed() <= dwa.max_v + 1e-9);
        if (8.0 - p.x).hypot(p.y) < 0.05 {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "reached the end: {p:?}");
    assert!((p.theta_deg - 45.0).abs() < 2.0, "heading followed the reference: {}", p.theta_deg);
}

#[test]
fn dwa_respects_acceleration_limits() {
    let path = line_path(10.0, 0.05, 90.0, 3.0);
    let obstacles = [Obstacle::new(4.0, 0.0, 0.3)];
    let dwa = Dwa::default();
    let dt = dwa.dt;
    let mut p = pose(0.0, 0.0, -90.0);
    let mut cur = Command { vx: 0.0, vy: 1.5, omega: 0.0 };
    let mut s = 0.0;
    for _ in 0..(6.0 / dt) as usize {
        let Some(c) = dwa.plan_near(p, cur, &path, &obstacles, s) else { break };
        let dv = (c.vx - cur.vx).hypot(c.vy - cur.vy);
        assert!(dv <= dwa.max_accel * dt + 1e-9, "|Δv| = {dv}");
        assert!((c.omega - cur.omega).abs() <= dwa.max_alpha * dt + 1e-9, "Δω = {}", c.omega - cur.omega);
        assert!(c.omega.abs() <= dwa.max_omega + 1e-9);
        assert!(c.speed() <= dwa.max_v + 1e-9);
        step(&mut p, c, dt);
        cur = c;
        s = project_near(&path, p.x, p.y, s, 1.0, 2.0).unwrap().s;
    }
}

#[test]
fn dwa_goes_around_an_obstacle_and_rejoins() {
    let path = line_path(10.0, 0.05, 0.0, 2.0);
    let obs = Obstacle::new(5.0, 0.0, 0.3);
    let params = RebuildParams::default();
    let r = params.dwa.robot_radius + obs.radius;
    let traj = rebuild(&path, &[obs], &params);
    assert!(traj.reached_end, "ended at {:?}", traj.points.last());
    let mut max_dev: f64 = 0.0;
    for q in &traj.points {
        let d = dist((q.x, q.y), (obs.x, obs.y));
        assert!(d >= r - 1e-9, "inside the inflated obstacle: {d} < {r} at {q:?}");
        max_dev = max_dev.max(q.y.abs());
        if q.x > 8.0 {
            assert!(q.y.abs() < 0.1, "did not rejoin: {q:?}");
        }
    }
    assert!(max_dev > r - 0.05, "it went around, max deviation {max_dev}");
    let last = traj.points.last().unwrap();
    assert!(dist((last.x, last.y), (10.0, 0.0)) <= params.goal_tolerance + 1e-9);
}

#[test]
fn dwa_returns_none_when_it_cannot_avoid_a_wall() {
    // A wall across the path 1.5 m ahead, and the robot already at 4 m/s:
    // its stopping distance is 2.7 m, and nothing reachable gets round.
    let path = line_path(10.0, 0.05, 0.0, 4.0);
    let wall: Vec<Obstacle> = (-30..=30).map(|i| Obstacle::new(1.5, i as f64 * 0.2, 0.2)).collect();
    let dwa = Dwa::default();
    let fast = Command { vx: 4.0, vy: 0.0, omega: 0.0 };
    assert_eq!(dwa.plan(pose(0.0, 0.0, 0.0), fast, &path, &wall), None);
    // At rest it can always stay put, so it still answers.
    let c = dwa.plan(pose(0.0, 0.0, 0.0), Command::default(), &path, &wall).expect("can stop");
    let wall_gap = 1.5 - 0.2 - dwa.robot_radius;
    assert!(c.speed() * c.speed() / (2.0 * dwa.max_accel) < wall_gap);
}

#[test]
fn dwa_only_moves_outward_when_inside_an_obstacle() {
    let path = line_path(10.0, 0.05, 0.0, 2.0);
    let obs = Obstacle::new(0.3, 0.0, 0.2); // the robot at the origin is inside 0.7 m
    let dwa = Dwa::default();
    let c = dwa.plan(pose(0.0, 0.0, 0.0), Command::default(), &path, &[obs]).expect("an escape exists");
    let outward = (0.0 - obs.x) * c.vx + (0.0 - obs.y) * c.vy;
    assert!(outward > 0.0, "moves away from the obstacle: {c:?}");
}

#[test]
fn dwa_on_an_empty_path_brakes() {
    let empty = ReferencePath::default();
    let dwa = Dwa::default();
    let c = dwa.plan(pose(0.0, 0.0, 0.0), Command { vx: 1.0, vy: 0.0, omega: 1.0 }, &empty, &[]).unwrap();
    assert!((c.vx - (1.0 - dwa.max_accel * dwa.dt)).abs() < 1e-12 && c.vy == 0.0);
    assert!((c.omega - (1.0 - dwa.max_alpha * dwa.dt)).abs() < 1e-12);
    assert_eq!(dwa.plan_near(pose(0.0, 0.0, 0.0), Command::default(), &empty, &[], 3.0), Some(Command::default()));
}

#[test]
fn bad_inputs_do_not_panic() {
    let path = line_path(2.0, 0.05, 0.0, f64::NAN);
    let dwa = Dwa { dt: 0.0, horizon: f64::NAN, max_accel: -1.0, speed_samples: 0, angle_samples: 0, ..Dwa::default() };
    let obs = [Obstacle::new(f64::NAN, 0.0, 1.0), Obstacle::new(1.0, 1.0, -3.0)];
    let c = dwa.plan(pose(0.0, 0.0, f64::NAN), Command { vx: f64::NAN, ..Command::default() }, &path, &obs);
    assert!(c.is_some());
    let pp = PurePursuit::default();
    let c = pp.command(&path, pose(0.0, 0.0, 0.0), f64::INFINITY);
    assert!(c.vx.is_finite() && c.vy.is_finite() && c.omega.is_finite());
    // Repeated points (zero-length segments).
    let dup = ReferencePath { points: vec![pose(1.0, 1.0, 0.0); 4], ..ReferencePath::default() };
    assert!(project(&dup, 0.0, 0.0).is_some());
    let _ = rebuild(&dup, &[], &RebuildParams::default());
}

// --- rebuild ----------------------------------------------------------------

#[test]
fn rebuild_has_monotonic_time_and_respects_the_curvature_cap() {
    // Radius 2 m, a_lat 2 m/s² → at most 2 m/s, though the driver did 4.
    let path = arc_path(2.0, std::f64::consts::PI, 0.05, 4.0);
    let params = RebuildParams { max_lat_accel: 2.0, ..RebuildParams::default() };
    let cap = (params.max_lat_accel * 2.0).sqrt();
    let traj = rebuild(&path, &[], &params);
    assert!(traj.reached_end, "ended at {:?}", traj.points.last());
    assert_eq!(traj.points[0].t, 0.0);
    for w in traj.points.windows(2) {
        assert!(w[1].t > w[0].t, "time must increase");
        assert!((w[1].t - w[0].t - params.dwa.dt).abs() < 1e-9);
    }
    let vmax = traj.points.iter().map(|q| q.v).fold(0.0, f64::max);
    assert!(vmax <= cap + params.dwa.max_accel * params.dwa.dt + 1e-9, "top speed {vmax} over the cap {cap}");
    assert!(vmax > 0.8 * cap, "it should use the speed it has: {vmax}");
    for q in &traj.points {
        let proj = project(&path, q.x, q.y).unwrap();
        assert!(proj.distance < 0.05, "tracked the arc: {} off at {q:?}", proj.distance);
    }
    // At least the arc length at the cap.
    assert!(traj.duration() > path_length(&path) / cap);
}

#[test]
fn speed_profile_caps_and_ends_at_rest() {
    let path = arc_path(2.0, std::f64::consts::PI, 0.05, 4.0);
    let params = RebuildParams { max_lat_accel: 2.0, ..RebuildParams::default() };
    let v = speed_profile(&path, &params);
    assert_eq!(v.len(), path.points.len());
    assert_eq!(*v.last().unwrap(), 0.0);
    assert!(v.iter().all(|&x| (0.0..=2.0 + 1e-12).contains(&x)));
    let cum: Vec<f64> = path.points.windows(2).map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y)).collect();
    for (i, ds) in cum.iter().enumerate() {
        let dv2 = (v[i + 1] * v[i + 1] - v[i] * v[i]).abs();
        assert!(dv2 <= 2.0 * params.dwa.max_accel * ds + 1e-9);
    }
    // Practice speed.
    let line = line_path(10.0, 0.05, 0.0, 3.0);
    let slow = RebuildParams { speed_scale: 0.5, ..RebuildParams::default() };
    assert!(speed_profile(&line, &slow).iter().all(|&x| x <= 1.5 + 1e-12));
    assert!(speed_profile(&ReferencePath::default(), &slow).is_empty());
}

#[test]
fn rebuild_follows_the_speed_scale() {
    let path = line_path(8.0, 0.05, 0.0, 3.0);
    let full = rebuild(&path, &[], &RebuildParams::default());
    let half_params = RebuildParams { speed_scale: 0.5, ..RebuildParams::default() };
    let half = rebuild(&path, &[], &half_params);
    assert!(full.reached_end && half.reached_end);
    let top = |t: &RebuiltTrajectory| t.points.iter().map(|q| q.v).fold(0.0, f64::max);
    assert!(top(&full) <= 3.0 + 0.07 && top(&full) > 2.8, "{}", top(&full));
    assert!(top(&half) <= 1.5 + 0.07, "{}", top(&half));
    assert!(half.duration() > 1.5 * full.duration());
}

#[test]
fn rebuild_of_a_closed_loop_drives_all_the_way_round() {
    let path = arc_path(1.5, std::f64::consts::TAU, 0.05, 2.0);
    let traj = rebuild(&path, &[], &RebuildParams::default());
    assert!(traj.reached_end);
    assert!(traj.duration() > path_length(&path) / 4.0, "did not stop at the start: {}", traj.duration());
    let far = traj.points.iter().map(|q| q.y).fold(0.0, f64::max);
    assert!(far > 2.5, "went round the far side: {far}");
}

#[test]
fn rebuild_reports_a_blocked_path() {
    let path = line_path(10.0, 0.05, 0.0, 2.0);
    let wall: Vec<Obstacle> = (-30..=30).map(|i| Obstacle::new(5.0, i as f64 * 0.2, 0.2)).collect();
    let params = RebuildParams { max_time: 20.0, ..RebuildParams::default() };
    let traj = rebuild(&path, &wall, &params);
    assert!(!traj.reached_end);
    for q in &traj.points {
        assert!(q.x < 5.0 - 0.2 - params.dwa.robot_radius + 1e-9, "went through the wall: {q:?}");
    }
    assert!(traj.duration() < params.max_time, "stall detection stopped it early");
}

#[test]
fn rebuild_of_empty_and_single_point_paths() {
    let t = rebuild(&ReferencePath::default(), &[], &RebuildParams::default());
    assert!(t.points.is_empty() && !t.reached_end && t.duration() == 0.0);
    assert_eq!(t.to_csv().lines().count(), 1, "header only");
    let one = ReferencePath { points: vec![pose(1.0, 2.0, 30.0)], curvature: vec![0.0], speed: vec![0.0], arc_len: 0.0 };
    let t = rebuild(&one, &[], &RebuildParams::default());
    assert!(t.reached_end);
    assert_eq!(t.points, vec![TrajPoint { t: 0.0, x: 1.0, y: 2.0, theta_deg: 30.0, v: 0.0 }]);
    assert_eq!(PurePursuit::default().command(&ReferencePath::default(), pose(0.0, 0.0, 0.0), 1.0), Command::default());
}

#[test]
fn rebuilt_trajectory_writes_ghost_csv() {
    let path = line_path(1.0, 0.05, 15.0, 1.0);
    let traj = rebuild(&path, &[], &RebuildParams::default());
    let samples = traj.samples();
    assert_eq!(samples.len(), traj.points.len());
    assert_eq!(samples[3].t, traj.points[3].t);
    assert_eq!(samples[3].pose.x, traj.points[3].x);
    let csv = traj.to_csv();
    let mut lines = csv.lines();
    assert!(lines.next().unwrap().starts_with('#'));
    assert_eq!(lines.next().unwrap(), "0.000000,0.0000,0.0000,15.000");
    assert_eq!(csv.lines().count(), traj.points.len() + 1);
}

