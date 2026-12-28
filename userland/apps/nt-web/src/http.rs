//! Request heads and responses for both ports. Port 5806 answers `GET /`
//! with the page and `GET /ws` (upgrading) with the page's feed; port 5810
//! takes only NT4 WebSocket upgrades on `/nt/<client name>`. Everything else
//! is refused. The socket work is in [`crate::net`].

/// The page, embedded at build time.
pub const PAGE_HTML: &str = include_str!("../page/index.html");

/// The longest request head accepted, bytes.
pub const MAX_HEAD: usize = 8 * 1024;

/// NT4.1's subprotocol, and 4.0's.
pub const NT41: &str = "v4.1.networktables.first.wpi.edu";
pub const NT40: &str = "networktables.first.wpi.edu";

/// Where a request goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `GET /` or `GET /index.html` on the web port.
    Page,
    /// `GET /ws` upgrading, on the web port.
    Feed,
    /// `GET /nt/<name>` upgrading, on the NT port.
    Nt(String),
    NotFound,
    MethodNotAllowed,
    BadRequest,
}

/// The length of the request head once `buf` holds all of it.
pub fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// A request head's method, path (without query), whether it asks for a
/// WebSocket, and its Host header.
struct Head<'a> {
    method: &'a str,
    path: &'a str,
    upgrade: bool,
    host: Option<&'a str>,
}

fn parse(head: &[u8]) -> Result<Head<'_>, Route> {
    let text = std::str::from_utf8(head).map_err(|_| Route::BadRequest)?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next().ok_or(Route::BadRequest)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Route::BadRequest);
    };
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err(Route::BadRequest);
    }
    let path = target.split(['?', '#']).next().unwrap_or("");
    let mut upgrade = false;
    let mut host = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let k = k.trim();
        if k.eq_ignore_ascii_case("upgrade") {
            upgrade |= v.split(',').any(|t| t.trim().eq_ignore_ascii_case("websocket"));
        } else if k.eq_ignore_ascii_case("host") {
            host = Some(v.trim());
        }
    }
    Ok(Head { method, path, upgrade, host })
}

/// Classifies a request on the web port.
pub fn web_route(head: &[u8]) -> Route {
    let h = match parse(head) {
        Ok(h) => h,
        Err(r) => return r,
    };
    if h.method != "GET" {
        return Route::MethodNotAllowed;
    }
    match (h.path, h.upgrade) {
        ("/ws", true) => Route::Feed,
        ("/" | "/index.html", false) => Route::Page,
        _ => Route::NotFound,
    }
}

/// Classifies a request on the NT port.
pub fn nt_route(head: &[u8]) -> Route {
    let h = match parse(head) {
        Ok(h) => h,
        Err(r) => return r,
    };
    if h.method != "GET" {
        return Route::MethodNotAllowed;
    }
    match h.path.strip_prefix("/nt/") {
        Some(name) if h.upgrade && !name.is_empty() && name.len() <= 128 => {
            // Only for log lines: keep it printable.
            Route::Nt(name.chars().map(|c| if c.is_ascii_graphic() { c } else { '_' }).collect())
        }
        _ => Route::NotFound,
    }
}

/// The subprotocol to answer an NT client's offer with: 4.1 when it offers
/// it, else 4.0. `None`: not an NT4 client.
pub fn pick_subprotocol(offered: Option<&str>) -> Option<&'static str> {
    let offered: Vec<&str> = offered?.split(',').map(str::trim).collect();
    [NT41, NT40].into_iter().find(|p| offered.contains(p))
}

/// The Host header, if it is a plain host[:port] (a name, an IPv4 address or
/// a bracketed IPv6 one), safe to repeat in a header.
pub fn safe_host(head: &[u8]) -> Option<String> {
    let h = parse(head).ok()?.host?;
    let ok = !h.is_empty()
        && h.len() <= 255
        && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
    ok.then(|| h.to_string())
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

/// The content security policy: nothing from anywhere, inline script and
/// style only, and connections only back to the board the page came from
/// (its own feed, on the host the browser asked for).
pub fn csp(host: Option<&str>) -> String {
    let connect = match host {
        Some(h) => format!("'self' ws://{h} wss://{h}"),
        None => "'self'".to_string(),
    };
    format!(
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src {connect}; \
         img-src 'none'; font-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

/// The page.
pub fn page_response(host: Option<&str>) -> Vec<u8> {
    let headers = format!("Content-Security-Policy: {}\r\nReferrer-Policy: no-referrer\r\n", csp(host));
    response(200, "OK", "text/html; charset=utf-8", &headers, PAGE_HTML.as_bytes())
}

/// A plain-text error response for `route`.
pub fn error_response(r: &Route) -> Vec<u8> {
    let (code, reason) = match r {
        Route::NotFound => (404, "Not Found"),
        Route::MethodNotAllowed => (405, "Method Not Allowed"),
        _ => (400, "Bad Request"),
    };
    let allow = if *r == Route::MethodNotAllowed { "Allow: GET\r\n" } else { "" };
    response(code, reason, "text/plain; charset=utf-8", allow, format!("{code} {reason}\n").as_bytes())
}

/// The response when every connection slot is taken.
pub fn busy_response() -> Vec<u8> {
    response(503, "Service Unavailable", "text/plain; charset=utf-8", "Retry-After: 5\r\n", b"nt-web: too many clients\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = "GET /ws HTTP/1.1\r\nHost: 10.58.5.11:5806\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                        Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";

    #[test]
    fn web_routes() {
        assert_eq!(web_route(FEED.as_bytes()), Route::Feed);
        assert_eq!(web_route(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"), Route::Page);
        assert_eq!(web_route(b"GET /index.html?x=1 HTTP/1.1\r\n\r\n"), Route::Page);
        assert_eq!(web_route(b"GET /ws HTTP/1.1\r\n\r\n"), Route::NotFound, "no upgrade header");
        assert_eq!(web_route(b"GET /../../etc/passwd HTTP/1.1\r\n\r\n"), Route::NotFound);
        assert_eq!(web_route(b"POST / HTTP/1.1\r\n\r\n"), Route::MethodNotAllowed);
        assert_eq!(web_route(b"garbage\r\n\r\n"), Route::BadRequest);
        assert_eq!(web_route(&[0xff, 0xfe, b'\r', b'\n', b'\r', b'\n']), Route::BadRequest);
    }

    #[test]
    fn nt_routes() {
        let up = |path: &str| format!("GET {path} HTTP/1.1\r\nUpgrade: websocket\r\n\r\n");
        assert_eq!(nt_route(up("/nt/catalyst-demo").as_bytes()), Route::Nt("catalyst-demo".into()));
        assert_eq!(nt_route(up("/nt/AdvantageScope").as_bytes()), Route::Nt("AdvantageScope".into()));
        assert_eq!(nt_route(up("/nt/").as_bytes()), Route::NotFound);
        assert_eq!(nt_route(up("/ws").as_bytes()), Route::NotFound);
        assert_eq!(nt_route(b"GET /nt/x HTTP/1.1\r\n\r\n"), Route::NotFound, "no upgrade header");
        assert_eq!(nt_route(b"GET / HTTP/1.1\r\n\r\n"), Route::NotFound, "no page on the NT port");
    }

    #[test]
    fn subprotocols() {
        assert_eq!(pick_subprotocol(Some("v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu")), Some(NT41));
        assert_eq!(pick_subprotocol(Some("networktables.first.wpi.edu")), Some(NT40));
        assert_eq!(pick_subprotocol(Some("rtt.networktables.first.wpi.edu")), None);
        assert_eq!(pick_subprotocol(None), None);
    }

    #[test]
    fn the_csp_only_connects_back_to_the_board() {
        assert_eq!(safe_host(FEED.as_bytes()).as_deref(), Some("10.58.5.11:5806"));
        assert_eq!(safe_host(b"GET / HTTP/1.1\r\nHost: [fe80::1]:5806\r\n\r\n").as_deref(), Some("[fe80::1]:5806"));
        assert_eq!(safe_host(b"GET / HTTP/1.1\r\nHost: evil; connect-src *\r\n\r\n"), None);
        assert_eq!(safe_host(b"GET / HTTP/1.1\r\n\r\n"), None);
        for c in [csp(Some("10.58.5.11:5806")), csp(None)] {
            assert!(c.starts_with("default-src 'none';"));
            let connect = c.split(';').find(|d| d.trim().starts_with("connect-src")).unwrap();
            assert!(!connect.contains('*'), "{connect}");
            for scheme_only in [" ws:", " wss:", " http:", " https:", " data:"] {
                assert!(!format!("{connect} ").contains(&format!("{scheme_only} ")), "{connect}");
            }
        }
        assert!(csp(Some("10.58.5.11:5806")).contains("connect-src 'self' ws://10.58.5.11:5806 wss://10.58.5.11:5806;"));
    }

    #[test]
    fn responses_are_well_formed() {
        let r = page_response(Some("arc.local:5806"));
        let end = head_end(&r).unwrap();
        let head = std::str::from_utf8(&r[..end]).unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(head.contains(&format!("Content-Length: {}\r\n", PAGE_HTML.len())));
        assert!(head.contains("Content-Security-Policy: default-src 'none'"));
        assert_eq!(r.len() - end, PAGE_HTML.len());
        assert!(std::str::from_utf8(&error_response(&Route::MethodNotAllowed)).unwrap().contains("Allow: GET"));
        assert!(std::str::from_utf8(&busy_response()).unwrap().starts_with("HTTP/1.1 503"));
    }

    /// The page must work with no internet: nothing loaded from elsewhere.
    #[test]
    fn page_has_no_external_dependencies() {
        let h = PAGE_HTML.to_ascii_lowercase();
        for bad in ["<script src", "<link", "@import", "url(", "http://", "https://", "cdn", "fonts.googleapis", "<iframe", "<img"] {
            assert!(!h.contains(bad), "page references {bad:?}");
        }
    }

    /// Data from the board goes into the page as text, never as markup.
    #[test]
    fn page_never_assigns_html_from_data() {
        for bad in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "setTimeout('", "setTimeout(\""] {
            assert!(!PAGE_HTML.contains(bad), "page uses {bad}");
        }
        assert!(PAGE_HTML.contains("textContent"));
    }

    /// The page reads every topic catalyst-demo publishes and every message
    /// of its feed.
    #[test]
    fn page_reads_the_demo_topics_and_the_feed() {
        for t in ["Bench/", "'Pose'", "'Velocity'", "'Health'", "IMU/", "'Summary'", "AccelX", "AccelY", "AccelZ", "GyroX", "GyroY", "GyroZ"] {
            assert!(PAGE_HTML.contains(t), "page does not read {t}");
        }
        for t in ["'hello'", "'value'", "'gone'", "'ping'"] {
            assert!(PAGE_HTML.contains(&format!("case {t}")), "page ignores {t}");
        }
        assert!(PAGE_HTML.contains("prefers-reduced-motion"), "reduced motion is respected");
        assert!(PAGE_HTML.contains("5000"), "reconnects after 5 s without a frame");
    }
}
