//! The little HTTP telemetryd speaks on its one port: `GET /` returns the
//! dashboard (compiled into the binary, so it works on a robot network with
//! no internet and nothing else to install), and `GET /ws` with an
//! `Upgrade: websocket` header becomes the live feed. Everything else is
//! refused. This module only classifies request heads and builds responses;
//! the socket work is in `main.rs`.

/// The dashboard page, embedded at build time.
pub const DASHBOARD_HTML: &str = include_str!("../dashboard/index.html");

/// The longest request head accepted, bytes.
pub const MAX_HEAD: usize = 8 * 1024;

/// Where a request goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `GET /` or `GET /index.html`.
    Dashboard,
    /// `GET /ws` (or `/`) asking to upgrade to a WebSocket.
    WebSocket,
    NotFound,
    MethodNotAllowed,
    BadRequest,
}

/// The length of the request head (through the blank line) once `buf`
/// holds all of it.
pub fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Classifies a complete request head.
pub fn route(head: &[u8]) -> Route {
    let Ok(text) = std::str::from_utf8(head) else { return Route::BadRequest };
    let mut lines = text.split("\r\n");
    let Some(request_line) = lines.next() else { return Route::BadRequest };
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Route::BadRequest;
    };
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Route::BadRequest;
    }
    if method != "GET" {
        return Route::MethodNotAllowed;
    }
    let path = target.split(['?', '#']).next().unwrap_or("");
    let upgrade = lines.any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("upgrade") && v.split(',').any(|t| t.trim().eq_ignore_ascii_case("websocket"))
        })
    });
    match (path, upgrade) {
        ("/ws" | "/", true) => Route::WebSocket,
        ("/" | "/index.html", false) => Route::Dashboard,
        _ => Route::NotFound,
    }
}

/// A complete `Connection: close` response.
pub fn response(status: u16, reason: &str, content_type: &str, extra_headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra_headers}\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// The dashboard, with a content security policy that allows nothing from
/// outside the board: inline script and style, and WebSocket connections.
pub fn dashboard_response() -> Vec<u8> {
    response(
        200,
        "OK",
        "text/html; charset=utf-8",
        "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
         connect-src 'self' ws: wss:; img-src 'self' data:; base-uri 'none'; form-action 'none'\r\n\
         Referrer-Policy: no-referrer\r\n",
        DASHBOARD_HTML.as_bytes(),
    )
}

/// A plain-text error response for `route`.
pub fn error_response(r: Route) -> Vec<u8> {
    let (code, reason) = match r {
        Route::NotFound => (404, "Not Found"),
        Route::MethodNotAllowed => (405, "Method Not Allowed"),
        _ => (400, "Bad Request"),
    };
    let allow = if r == Route::MethodNotAllowed { "Allow: GET\r\n" } else { "" };
    response(code, reason, "text/plain; charset=utf-8", allow, format!("{code} {reason}\n").as_bytes())
}

/// The response when every client slot is taken.
pub fn busy_response() -> Vec<u8> {
    response(503, "Service Unavailable", "text/plain; charset=utf-8", "Retry-After: 5\r\n", b"telemetryd: too many clients\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS_HEAD: &str = "GET /ws HTTP/1.1\r\nHost: 10.58.5.11:5805\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                           Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";

    #[test]
    fn head_end_finds_the_blank_line() {
        assert_eq!(head_end(WS_HEAD.as_bytes()), Some(WS_HEAD.len()));
        assert_eq!(head_end(b"GET / HTTP/1.1\r\nHost: x\r\n"), None);
        assert_eq!(head_end(b""), None);
    }

    #[test]
    fn routes() {
        assert_eq!(route(WS_HEAD.as_bytes()), Route::WebSocket);
        assert_eq!(route(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"), Route::Dashboard);
        assert_eq!(route(b"GET /index.html?x=1 HTTP/1.1\r\n\r\n"), Route::Dashboard);
        assert_eq!(route(b"GET /?ws=10.58.5.11:5805 HTTP/1.1\r\n\r\n"), Route::Dashboard);
        assert_eq!(route(b"GET /ws HTTP/1.1\r\nupgrade: WebSocket\r\n\r\n"), Route::WebSocket);
        assert_eq!(route(b"GET /ws HTTP/1.1\r\n\r\n"), Route::NotFound, "no upgrade header");
        assert_eq!(route(b"GET /../../etc/passwd HTTP/1.1\r\n\r\n"), Route::NotFound);
        assert_eq!(route(b"POST / HTTP/1.1\r\n\r\n"), Route::MethodNotAllowed);
        assert_eq!(route(b"garbage\r\n\r\n"), Route::BadRequest);
        assert_eq!(route(b"GET / HTTP/1.1 extra\r\n\r\n"), Route::BadRequest);
        assert_eq!(route(&[0xff, 0xfe, b'\r', b'\n', b'\r', b'\n']), Route::BadRequest);
    }

    #[test]
    fn responses_are_well_formed() {
        let r = dashboard_response();
        let end = head_end(&r).unwrap();
        let head = std::str::from_utf8(&r[..end]).unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(head.contains(&format!("Content-Length: {}\r\n", DASHBOARD_HTML.len())));
        assert!(head.contains("Content-Security-Policy: default-src 'none'"));
        assert_eq!(r.len() - end, DASHBOARD_HTML.len());
        assert!(std::str::from_utf8(&error_response(Route::MethodNotAllowed)).unwrap().contains("Allow: GET"));
        assert!(std::str::from_utf8(&busy_response()).unwrap().starts_with("HTTP/1.1 503"));
    }

    /// The page must work with no internet: nothing loaded from elsewhere.
    #[test]
    fn dashboard_has_no_external_dependencies() {
        let h = DASHBOARD_HTML;
        for bad in ["<script src", "<link", "@import", "http://", "https://", "cdn", "fonts.googleapis"] {
            assert!(!h.to_ascii_lowercase().contains(bad), "dashboard references {bad:?}");
        }
    }

    /// Data from the board goes into the page as text, never as markup.
    #[test]
    fn dashboard_never_assigns_html_from_data() {
        assert!(!DASHBOARD_HTML.contains("innerHTML"), "use textContent / DOM nodes");
        assert!(!DASHBOARD_HTML.contains("outerHTML"));
        assert!(!DASHBOARD_HTML.contains("insertAdjacentHTML"));
        assert!(!DASHBOARD_HTML.contains("document.write"));
        assert!(!DASHBOARD_HTML.contains("eval("));
    }

    /// Every field the dashboard reads exists in the contract (see
    /// `message::tests::key_sets_match_the_contract_exactly`).
    #[test]
    fn dashboard_reads_the_contract_fields() {
        for field in [
            "m.imu.accel", "m.imu.gyro", "m.imu.temp_c", "m.imu.whoami", "m.imu.present", "m.imu.rate_hz",
            "p.theta_deg", "p.pos_sigma", "p.heading_sigma_deg", "p.ok", "p.vx", "p.vy", "p.omega",
            "m.flow.present", "m.flow.squal", "m.can.present", "m.can.load", "m.can.rate_hz", "m.can.devices",
            "m.sys.cpu_pct", "m.sys.mem_pct", "m.sys.temp_c", "m.sys.load1",
            "d.manufacturer", "d.type", "d.rate_hz", "d.silent", "d.duplicate", "d.api_class", "d.api_index",
            "a.severity", "a.msg", "a.source", "r.name", "r.value", "r.unit", "r.note",
            "h.bench_enabled", "h.m0_present", "h.os", "h.hostname", "h.ip",
        ] {
            assert!(DASHBOARD_HTML.contains(field), "dashboard no longer reads {field}");
        }
        for t in ["'hello'", "'snapshot'", "'can'", "'alert'", "'bench'", "'ping'"] {
            assert!(DASHBOARD_HTML.contains(&format!("case {t}")), "dashboard ignores {t}");
        }
    }
}
