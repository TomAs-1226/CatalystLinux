//! Settings › Catalyst Code, and Share's row for it (1.6.0, the Catalyst
//! bridge): the iPad's way in. The link `catalyst-host pair` prints, as a
//! QR code as tall as the panel allows, the address beside it to type
//! instead, and how the host is: running or not, and whether an iPad is
//! connected now. Paired once, the iPad finds the handheld by itself; with
//! the iPad on the same Tailscale, it needs no pairing at all.
//!
//! The link carries the host's token, so it is only drawn: never logged,
//! never written anywhere. What it shows arrives on Bezel's `release`
//! spring (a short rise as it fades in), as the phone gallery's sheet does,
//! and an iPad arriving swells its dot.

use bezel::Rect;
use detent::{role, Animated};

use crate::gfx::{Gfx, H, PAD, W};
use crate::platform::Key;
use crate::robot::Robot;
use crate::shell::{Cx, Nav, Screen};

const RISE: f32 = 6.0;
/// How often the host's state is looked at again, in seconds.
const LOOK_EVERY: f32 = 2.0;
pub const PORT: u16 = 7333;
const HOST: &str = "/usr/bin/catalyst-host";
/// The service's home, where its token and certificate are.
const HOME: &str = "/data/catalyst-host";

/// What the page shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Showing {
    Asking,
    Link { addresses: Vec<String> },
    /// This handheld has no catalyst-host (an image built without it).
    NoHost,
    Failed(String),
}

/// The host as the page sees it: running, and how many iPads are connected.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HostState {
    pub running: bool,
    pub connected: usize,
}

pub struct PairScreen {
    showing: Showing,
    qr: Option<qrcodegen::QrCode>,
    state: HostState,
    asked: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    arrive: Animated,
    pulse: Animated,
    looked: f32,
    /// The shots: what the page is given, not asked of the system.
    fixed: bool,
}

/// The addresses a pairing link lists, in its order (`addr=a,b,c`).
pub fn addresses_of(link: &str) -> Vec<String> {
    let query = link.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("addr="))
        .map(|a| a.split(',').map(|s| s.replace("%3A", ":").replace("%2E", ".")).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// The pairing link in `catalyst-host pair`'s output.
pub fn link_in(output: &str) -> Option<String> {
    output.lines().map(str::trim).find(|l| l.starts_with("catalystcode://pair?")).map(str::to_owned)
}

/// Connections to the host's port that are made, in a `/proc/net/tcp`
/// table, other than from this handheld itself.
pub fn connections(table: &str, port: u16) -> usize {
    let local_port = format!(":{port:04X}");
    table
        .lines()
        .skip(1)
        .filter(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() > 3 && f[1].ends_with(&local_port) && f[3] == "01" && !f[2].starts_with("0100007F:") && !f[2].starts_with("00000000000000000000000001000000:")
        })
        .count()
}

/// Whether the host runs, and its iPads now, from the kernel's tables (no
/// connection made to it, nothing asked of it).
pub fn host_state() -> HostState {
    let table = ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect::<Vec<_>>();
    let listening = table.iter().any(|t| t.lines().skip(1).any(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        f.len() > 3 && f[1].ends_with(&format!(":{PORT:04X}")) && f[3] == "0A"
    }));
    HostState { running: listening, connected: table.iter().map(|t| connections(t, PORT)).sum() }
}

/// `catalyst-host pair`, as the service's own user with its home, so the
/// link carries the token the service checks (and a first run makes the
/// token the service then reads).
fn ask_host() -> Result<String, String> {
    let mut command = std::process::Command::new(HOST);
    command.arg("pair").env("HOME", HOME).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        if let Some((uid, gid)) = passwd.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&"catalyst")).then(|| Some((f.get(2)?.parse::<u32>().ok()?, f.get(3)?.parse::<u32>().ok()?))).flatten()
        }) {
            command.uid(uid).gid(gid);
        }
    }
    let out = command.output().map_err(|e| format!("could not run catalyst-host: {e}"))?;
    link_in(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "catalyst-host gave no pairing link".into())
}

impl PairScreen {
    pub fn new() -> Self {
        let mut s = Self::idle();
        if std::path::Path::new(HOST).exists() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("host-pair".into()).stack_size(128 * 1024).spawn(move || tx.send(ask_host()).ok()).ok();
            s.asked = Some(rx);
            s.state = host_state();
        } else {
            s.showing = Showing::NoHost;
            s.arrive.set(1.0);
        }
        s
    }

    fn idle() -> Self {
        PairScreen {
            showing: Showing::Asking,
            qr: None,
            state: HostState::default(),
            asked: None,
            arrive: Animated::new(0.0, role::release()).with_rest(0.002),
            pulse: Animated::new(0.0, role::release()).with_rest(0.002),
            looked: 0.0,
            fixed: false,
        }
    }

    /// A page as given (the screenshots and the tests).
    #[cfg(any(test, not(target_arch = "aarch64")))]
    pub fn showing(link: Option<&str>, showing: Option<Showing>, state: HostState) -> Self {
        let mut s = Self::idle();
        s.fixed = true;
        s.state = state;
        match link {
            Some(link) => s.take(Ok(link.to_owned())),
            None => s.showing = showing.unwrap_or(Showing::NoHost),
        }
        s.arrive.jump(1.0);
        s
    }

    fn take(&mut self, link: Result<String, String>) {
        match link {
            Ok(link) => match qrcodegen::QrCode::encode_text(&link, qrcodegen::QrCodeEcc::Low) {
                Ok(qr) => {
                    self.qr = Some(qr);
                    self.showing = Showing::Link { addresses: addresses_of(&link) };
                }
                Err(_) => self.showing = Showing::Failed("the link is too long for a code".into()),
            },
            Err(why) => self.showing = Showing::Failed(why),
        }
        self.arrive.jump(0.0);
        self.arrive.set(1.0);
    }

    /// "host running · iPad connected", in as few words as the room takes.
    fn status_words(&self) -> [String; 3] {
        match (self.state.running, self.state.connected) {
            (false, _) => ["host not running".into(), "not running".into(), "stopped".into()],
            (true, 0) => ["host running · no iPad yet".into(), "no iPad yet".into(), "waiting".into()],
            (true, 1) => ["host running · iPad connected".into(), "iPad connected".into(), "connected".into()],
            (true, n) => [format!("host running · {n} iPads"), format!("{n} iPads connected"), format!("{n} iPads")],
        }
    }

    fn draw_link(&mut self, g: &mut Gfx, addresses: &[String], a: f32, rise: f32) {
        let Some(qr) = &self.qr else { return };
        let t = g.tokens;
        let ty = g.ty;
        let top = g.top();
        let side = H - top - 6.0;
        let code = crate::share::draw_qr_faded(g, qr, Rect::new(PAD, top + rise, side, side), a);
        let x = code.right() + 12.0;
        let width = W - PAD - x;
        // From the foot up: the keys, then the host's state.
        let hint_cy = H - 4.0 - ty.caption.size * 0.5;
        let status_cy = hint_cy - ty.caption.size - 6.0;
        let floor = status_cy - ty.caption.size * 0.5 - 4.0;
        // From the top down, as much as fits above them.
        let first = addresses.first().map_or("", String::as_str);
        let address_style = [ty.label, ty.caption].into_iter().find(|s| g.measure(first, *s) <= width).unwrap_or(ty.caption);
        let others: Vec<&str> = addresses.iter().skip(1).filter(|a| !a.ends_with(".local")).map(String::as_str).collect();
        let title_h = ty.name.size + 7.0;
        let words_h = ty.caption.size + 5.0;
        let address_h = address_style.size + 7.0;
        let port_h = ty.caption.size + 5.0;
        let room = floor - (code.y + 1.0);
        let mut rows = vec![("address", address_h), ("port", port_h)];
        for (row, h) in [("title", title_h), ("words", words_h), ("others", words_h)] {
            if row == "others" && others.is_empty() {
                continue;
            }
            if rows.iter().map(|r| r.1).sum::<f32>() + h <= room {
                rows.push((row, h));
            }
        }
        let has = |name: &str| rows.iter().any(|r| r.0 == name);
        let order = ["title", "words", "address", "port", "others"];
        let mut y = code.y + 1.0;
        for (line, name) in order.iter().filter(|n| has(n)).enumerate() {
            let h = rows.iter().find(|r| r.0 == *name).map_or(0.0, |r| r.1);
            let cy = y + h * 0.5 + rise * (1.0 + 0.3 * line as f32);
            y += h;
            match *name {
                "title" => {
                    let title = g.text.fit("Catalyst Code", &ty.name, width);
                    g.text_alpha(x, cy - 2.0, &title, ty.name, t.ink, a);
                }
                "words" => {
                    let words = crate::sheet::first_fitting(g, &["scan with the iPad's camera", "scan with the iPad", "scan with an iPad", "scan it"], ty.caption, width);
                    g.text_alpha(x, cy, words, ty.caption, t.dim, a);
                }
                "address" => {
                    let address = g.text.fit(first, &address_style, width);
                    g.text_alpha(x, cy, &address, address_style, t.ink, a);
                }
                "port" => {
                    let port = format!("port {PORT}");
                    let words = crate::sheet::first_fitting(g, &[port.as_str(), "7333"], ty.caption, width);
                    g.text_alpha(x, cy, words, ty.caption, t.dim, a);
                }
                _ => {
                    let all = others.join(" · ");
                    let choices: Vec<&str> = [all.as_str()].into_iter().chain(others.iter().copied()).collect();
                    let text = crate::sheet::first_fitting(g, &choices, ty.caption, width);
                    let text = g.text.fit(text, &ty.caption, width);
                    g.text_alpha(x, cy, &text, ty.caption, t.dim, a);
                }
            }
        }
        self.draw_status(g, x, status_cy + rise * 1.6, width, a);
        let keys = crate::sheet::first_fitting(g, &["esc: back · the link stays the same", "esc: back"], ty.caption, width);
        g.text_alpha(x, hint_cy, keys, ty.caption, t.dim, a);
    }

    fn draw_status(&self, g: &mut Gfx, x: f32, cy: f32, width: f32, a: f32) {
        let t = g.tokens;
        let ty = g.ty;
        let lit = self.state.running && self.state.connected > 0;
        let dot = if lit { g.good() } else { t.faint };
        let swell = 1.0 + 0.7 * self.pulse.value().max(0.0);
        g.canvas.circle(x + 3.5 + g.ox, cy, 3.0 * swell, dot, a);
        let choices = self.status_words();
        let refs: Vec<&str> = choices.iter().map(String::as_str).collect();
        let status = crate::sheet::first_fitting(g, &refs, ty.caption, width - 12.0);
        g.text_alpha(x + 12.0, cy, status, ty.caption, if lit { t.ink } else { t.dim }, a);
    }

    /// A page with nothing to scan: what is so, in the longest telling that
    /// fits, and the keys.
    fn draw_note(&self, g: &mut Gfx, a: f32, rise: f32, icon: &str, title: &str, words: &[&str]) {
        let t = g.tokens;
        let ty = g.ty;
        let top = g.top();
        let width = W - 2.0 * PAD;
        let icon_size = ty.name.size + 5.0;
        let title_cy = top + 2.0 + ty.name.size * 0.5 + rise;
        g.icon_alpha(icon, false, PAD + icon_size * 0.5, title_cy, icon_size, t.dim, a);
        let title_x = PAD + icon_size + 8.0;
        let title = g.text.fit(title, &ty.name, W - PAD - title_x);
        g.text_alpha(title_x, title_cy, &title, ty.name, t.ink, a);
        let bottom = g.above_hint();
        let line_h = ty.body.size + 4.0;
        let words_top = top + ty.name.size + 10.0;
        let room = bottom - words_top - 4.0;
        let mut lines = Vec::new();
        for telling in words {
            lines = crate::help::wrap(g, telling, ty.body, width);
            if lines.len() as f32 * line_h <= room {
                break;
            }
        }
        let shown = ((room / line_h).floor().max(1.0) as usize).min(lines.len());
        let mut y = words_top + line_h * 0.5 + rise * 1.3;
        for line in lines.iter().take(shown) {
            g.text_alpha(PAD, y, line, ty.body, t.dim, a);
            y += line_h;
        }
        g.hint_any(&["esc: back"]);
    }
}

impl Screen for PairScreen {
    fn title(&self) -> &str {
        "Catalyst Code"
    }

    /// While the iPad may be scanning, the panel stays on.
    fn keeps_awake(&self) -> bool {
        matches!(self.showing, Showing::Link { .. })
    }

    /// The link is not kept among the recent apps.
    fn keep_in_recents(&self) -> bool {
        false
    }

    fn key_sheet(&self) -> Vec<crate::help::KeyGroup> {
        vec![crate::help::keys("catalyst code", &[("esc", "Back")])]
    }

    fn key(&mut self, key: Key, _cx: &mut Cx) -> Nav {
        match key {
            Key::Back | Key::Leave | Key::Left => Nav::Pop,
            _ => Nav::Stay,
        }
    }

    fn tick(&mut self, dt: f32) -> bool {
        let mut changed = self.arrive.tick(dt) | self.pulse.tick(dt);
        if let Some(rx) = &self.asked {
            if let Ok(link) = rx.try_recv() {
                self.asked = None;
                self.take(link);
                changed = true;
            }
        }
        self.looked += dt;
        if !self.fixed && self.looked >= LOOK_EVERY {
            self.looked = 0.0;
            let now = host_state();
            if now.connected > self.state.connected {
                self.pulse.jump(1.0);
                self.pulse.set(0.0);
            }
            changed |= now != self.state;
            self.state = now;
        }
        changed
    }

    fn draw(&mut self, g: &mut Gfx, _robot: &Robot) {
        if g.calm {
            for s in [&mut self.arrive, &mut self.pulse] {
                s.jump(s.target());
            }
        }
        let arrive = self.arrive.value();
        let a = arrive.clamp(0.0, 1.0);
        let rise = (1.0 - arrive) * RISE;
        match self.showing.clone() {
            Showing::Link { addresses } => self.draw_link(g, &addresses, a, rise),
            Showing::Asking => {}
            Showing::NoHost => self.draw_note(
                g,
                a,
                rise,
                "link_off",
                "No host here",
                &[
                    "This handheld was built without catalyst-host, the program Catalyst Code on the iPad reaches it through. An update that has it brings it.",
                    "This handheld was built without catalyst-host, which the iPad reaches it through.",
                    "Built without catalyst-host.",
                ],
            ),
            Showing::Failed(why) => {
                let long = format!("The pairing link could not be made: {why}. The host may still be starting; come back in a moment.");
                let short = format!("No pairing link: {why}.");
                self.draw_note(g, a, rise, "error", "No link yet", &[long.as_str(), short.as_str(), "No pairing link."]);
            }
        }
    }
}

/// Settings' line for it: how the host is.
pub fn summary() -> String {
    if !std::path::Path::new(HOST).exists() && crate::sys::on_handheld() {
        return "not in this build".into();
    }
    match host_state() {
        HostState { running: false, .. } => "pair the iPad".into(),
        HostState { connected: 0, .. } => "no iPad yet".into(),
        HostState { connected: 1, .. } => "iPad connected".into(),
        HostState { connected: n, .. } => format!("{n} iPads"),
    }
}

/// The page's pictures (`catalyst-shell --ipad-shots DIR`): the link with
/// no iPad yet, an iPad connected, the host stopped, and a build without
/// it, in dark and light at each text size, with a sheet of each.
#[cfg(not(target_arch = "aarch64"))]
pub fn shots(dir: &std::path::Path) {
    use crate::gfx::TextSize;
    use std::time::Duration;
    std::fs::create_dir_all(dir).expect("the shots folder");
    // A link as the host makes it, with a made-up token and fingerprint.
    let link = "catalystcode://pair?v=1&name=catalyst&port=7333&addr=192.168.7.1,100.80.1.2,catalyst.local&token=Zk3q9vX2bL7mN4pR8sT1wY6cD0fH5jK2nQ9uV3xA7eG&fp=4f2a9c1e7b3d5f8a0c2e4b6d8f1a3c5e7b9d0f2a4c6e8b1d3f5a7c9e0b2d4f6a";
    type Page = Box<dyn Fn() -> Box<dyn Screen>>;
    let pages: Vec<(&str, &str, Page)> = vec![
        ("ipad-1-waiting", "catalyst", Box::new(move || Box::new(PairScreen::showing(Some(link), None, HostState { running: true, connected: 0 })))),
        ("ipad-2-connected", "catalyst", Box::new(move || Box::new(PairScreen::showing(Some(link), None, HostState { running: true, connected: 1 })))),
        ("ipad-3-stopped", "catalyst", Box::new(move || Box::new(PairScreen::showing(Some(link), None, HostState { running: false, connected: 0 })))),
        ("ipad-4-bezel", "bezel", Box::new(move || Box::new(PairScreen::showing(Some(link), None, HostState { running: true, connected: 1 })))),
        ("ipad-5-no-host", "catalyst", Box::new(|| Box::new(PairScreen::showing(None, Some(Showing::NoHost), HostState::default())))),
        ("ipad-6-failed", "catalyst", Box::new(|| Box::new(PairScreen::showing(None, Some(Showing::Failed("catalyst-host gave no pairing link".into())), HostState::default())))),
        ("ipad-7-share-row", "catalyst", Box::new(|| Box::new(crate::share::Share::new(&crate::robot::Robot::none())))),
    ];
    let mut sheets: Vec<Vec<bezel::Canvas>> = (0..pages.len()).map(|_| Vec::new()).collect();
    for light in [false, true] {
        for size in [TextSize::Compact, TextSize::Standard, TextSize::Large] {
            for (n, (name, theme, make)) in pages.iter().enumerate() {
                let mut shell = crate::fullheight::shell(theme, size);
                shell.settings.light = light;
                shell.settings.clock24 = true;
                shell.apply_settings();
                crate::fullheight::settle(&mut shell, 30);
                shell.show(make());
                for _ in 0..6 {
                    crate::fullheight::settle(&mut shell, 20);
                    std::thread::sleep(Duration::from_millis(10));
                }
                crate::fullheight::settle(&mut shell, 90);
                shell.draw();
                let file = format!("{name}-{}-{}.png", if light { "light" } else { "dark" }, size.name());
                crate::platform::sim::save_png(&shell.gfx.canvas, &dir.join(file), 2);
                sheets[n].push(shell.gfx.canvas.clone());
            }
        }
    }
    for ((name, ..), shots) in pages.iter().zip(&sheets) {
        crate::platform::sim::save_png(&crate::editor::shots::sheet(shots), &dir.join(format!("sheet-{name}.png")), 2);
    }
    println!("Catalyst Code's pairing page in {}", dir.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostpair_reads_the_link_and_its_addresses() {
        let out = "Pair an iPad: open this link on it, or scan the code with its camera.\nAnyone with this link controls Claude Code here. Don't share it.\n\ncatalystcode://pair?v=1&name=catalyst&port=7333&addr=192.168.7.1,100.80.1.2,catalyst.local&token=abc&fp=00ff\n\n█▀▀▀▀▀█\n";
        let link = link_in(out).unwrap();
        assert!(link.ends_with("fp=00ff"));
        assert_eq!(addresses_of(&link), ["192.168.7.1", "100.80.1.2", "catalyst.local"]);
        assert_eq!(link_in("no link"), None);
        assert!(qrcodegen::QrCode::encode_text(&format!("{link}{}", "x".repeat(120)), qrcodegen::QrCodeEcc::Low).is_ok(), "a real link (token, fingerprint, addresses) fits a code");
    }

    #[test]
    fn hostpair_counts_ipads_but_not_this_handheld() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000:1CA5 00000000:0000 0A 00000000:00000000 00:00000000 00000000  2000        0 1 1\n\
   1: 0107A8C0:1CA5 0207A8C0:D431 01 00000000:00000000 00:00000000 00000000  2000        0 2 1\n\
   2: 0100007F:1CA5 0100007F:9A10 01 00000000:00000000 00:00000000 00000000  2000        0 3 1\n\
   3: 0107A8C0:0016 0207A8C0:D432 01 00000000:00000000 00:00000000 00000000     0        0 4 1\n";
        assert_eq!(connections(table, PORT), 1, "the iPad over USB, not the loopback or SSH");
    }
}
