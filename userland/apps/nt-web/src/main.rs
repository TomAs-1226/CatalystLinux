//! `nt-web`: the Arc's NetworkTables 4.1 server and its demo page.
//!
//!   ws://<arc>:5810/nt/<name>   NT4.1, for catalyst-demo, AdvantageScope, OutlineViewer
//!   http://<arc>:5806/          the page: everything under /Catalyst/Demo, live
//!
//! Configuration is by environment (see `--help`); the OpenRC service reads it
//! from `/data/catalyst/nt-web.conf`.

use std::net::TcpListener;
use std::sync::Arc;

use nt_web::net::{accept_loop, Ctx, Port};
use nt_web::server::{Limits, Server};

const HELP: &str = "\
nt-web: the Catalyst Arc's NetworkTables 4.1 server and demo page.
  ws://<arc>:<nt port>/nt/<name>   NT4.1 (catalyst-demo publishes here)
  http://<arc>:<web port>/         the page: everything under the prefix, live
  ws://<arc>:<web port>/ws         the page's JSON feed

Environment (all optional):
  NTWEB_BIND         address to listen on                 (0.0.0.0)
  NTWEB_NT_PORT      NT4 port                             (5810, NT4's own)
  NTWEB_WEB_PORT     the page's port                      (5806; telemetryd has 5805)
  NTWEB_PREFIX       the topics the page shows            (/Catalyst/Demo/)
  NTWEB_MAX_NT       NT clients at once                   (16)
  NTWEB_MAX_WEB      page viewers at once                 (4)
";

#[derive(Debug, Clone, PartialEq)]
struct Config {
    bind: String,
    nt_port: u16,
    web_port: u16,
    prefix: String,
    max_nt: usize,
    max_web: usize,
}

impl Config {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let get = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        fn num<T: std::str::FromStr>(k: &str, v: Option<String>, default: T) -> Result<T, String> {
            match v {
                None => Ok(default),
                Some(s) => s.parse().map_err(|_| format!("{k}={s:?} is not a valid number")),
            }
        }
        let c = Config {
            bind: get("NTWEB_BIND").unwrap_or_else(|| "0.0.0.0".into()),
            nt_port: num("NTWEB_NT_PORT", get("NTWEB_NT_PORT"), 5810)?,
            web_port: num("NTWEB_WEB_PORT", get("NTWEB_WEB_PORT"), 5806)?,
            prefix: get("NTWEB_PREFIX").unwrap_or_else(|| "/Catalyst/Demo/".into()),
            max_nt: num::<usize>("NTWEB_MAX_NT", get("NTWEB_MAX_NT"), 16)?.clamp(1, 64),
            max_web: num::<usize>("NTWEB_MAX_WEB", get("NTWEB_MAX_WEB"), 4)?.clamp(1, 32),
        };
        if c.nt_port == c.web_port {
            return Err(format!("NTWEB_NT_PORT and NTWEB_WEB_PORT are both {}", c.nt_port));
        }
        if !c.prefix.starts_with('/') {
            return Err(format!("NTWEB_PREFIX={:?}: a topic prefix starts with /", c.prefix));
        }
        Ok(c)
    }
}

fn main() {
    if std::env::args().skip(1).any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return;
    }
    if let Err(e) = run() {
        eprintln!("nt-web: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cfg = Config::from_lookup(|k| std::env::var(k).ok())?;
    let nt = TcpListener::bind((cfg.bind.as_str(), cfg.nt_port)).map_err(|e| format!("{}:{}: {e}", cfg.bind, cfg.nt_port))?;
    let web =
        TcpListener::bind((cfg.bind.as_str(), cfg.web_port)).map_err(|e| format!("{}:{}: {e}", cfg.bind, cfg.web_port))?;
    let limits = Limits { max_nt_clients: cfg.max_nt, max_web_clients: cfg.max_web, ..Limits::default() };
    // Sockets that have not yet said what they are count too: twice the
    // clients, so a burst of half-open connections cannot take every thread.
    let ctx = Arc::new(Ctx::new(Server::new(limits), &cfg.prefix, (cfg.max_nt + cfg.max_web) * 2));
    println!(
        "nt-web: NT4 on {}:{}, the page for {} on http://{}:{}/",
        cfg.bind, cfg.nt_port, cfg.prefix, cfg.bind, cfg.web_port
    );
    let c = ctx.clone();
    std::thread::Builder::new()
        .name("nt-web-page".into())
        .spawn(move || accept_loop(web, c, Port::Web))
        .map_err(|e| e.to_string())?;
    accept_loop(nt, ctx, Port::Nt);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, String> {
        let m: std::collections::HashMap<String, String> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_match_catalyst_demo_and_leave_telemetryd_alone() {
        let c = cfg(&[]).unwrap();
        assert_eq!((c.bind.as_str(), c.nt_port, c.web_port), ("0.0.0.0", 5810, 5806));
        assert_eq!(c.nt_port, catalyst_nt::PORT, "catalyst-demo publishes to NT4's port");
        assert_ne!(c.web_port, 5805, "telemetryd's port");
        assert_eq!(c.prefix, "/Catalyst/Demo/");
        assert_eq!((c.max_nt, c.max_web), (16, 4));
    }

    #[test]
    fn values_and_errors() {
        let c = cfg(&[("NTWEB_WEB_PORT", " 5808 "), ("NTWEB_PREFIX", "/Catalyst/"), ("NTWEB_MAX_WEB", "1000")]).unwrap();
        assert_eq!((c.web_port, c.prefix.as_str(), c.max_web), (5808, "/Catalyst/", 32));
        assert!(cfg(&[("NTWEB_NT_PORT", "x")]).is_err());
        assert!(cfg(&[("NTWEB_NT_PORT", "70000")]).is_err());
        assert!(cfg(&[("NTWEB_WEB_PORT", "5810")]).is_err());
        assert!(cfg(&[("NTWEB_PREFIX", "Catalyst")]).is_err());
    }
}
