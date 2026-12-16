//! The browser half of a Google sign-in: a one-shot HTTP listener on `127.0.0.1:<port>` of the
//! machine the app runs on. The daemon's sign-in page sends the browser back to it with
//! `?code=..&state=..`; the listener answers with a small "signed in" page and hands both on.
//! Standard library only: a blocking accept on its own thread, given up after a deadline.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

/// How long a sign-in waits for the browser.
pub const WAIT: Duration = Duration::from_secs(300);

/// What the browser came back with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// The authorisation code.
    pub code: String,
    /// The state the sign-in page was opened with.
    pub state: String,
}

/// The listener, bound and not yet answered.
pub struct Loopback {
    listener: TcpListener,
    port: u16,
}

impl Loopback {
    /// Binds a free port on the loopback address.
    pub fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    /// The address to give `GoogleOp::SignInUrl` as `redirect`.
    pub fn redirect(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Waits on a thread of its own for the browser, up to `limit`; the receiver gets the code, or
    /// why there is none.
    pub fn spawn_wait(self, limit: Duration) -> oneshot::Receiver<Result<Code, String>> {
        let (tx, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("google-sign-in".into())
            .spawn(move || {
                tx.send(self.wait(limit)).ok();
            })
            .ok();
        rx
    }

    /// Accepts connections until one carries the code (or Google's refusal) or `limit` passes.
    /// Anything else the browser asks for (a favicon) gets a 404 and the wait goes on.
    pub fn wait(self, limit: Duration) -> Result<Code, String> {
        let deadline = Instant::now() + limit;
        self.listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(answer) = serve(stream) {
                        return answer;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("the browser did not come back in 5 minutes".into());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

/// Reads one request and answers it; `None` when it was not the sign-in's.
fn serve(mut stream: TcpStream) -> Option<Result<Code, String>> {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let answer = parse_request(head.lines().next().unwrap_or(""));
    let (status, words) = match &answer {
        None => ("404 Not Found", "Nothing here."),
        Some(Ok(_)) => ("200 OK", "Signed in to FEMME. You can close this tab."),
        Some(Err(_)) => (
            "400 Bad Request",
            "The sign-in did not finish. Try again in FEMME.",
        ),
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>FEMME</title>\
         <body style=\"font:16px sans-serif;margin:3em\"><p>{words}</p></body>"
    );
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).ok();
    stream.flush().ok();
    answer
}

/// The request line `GET /?code=..&state=.. HTTP/1.1`: the code, Google's refusal
/// (`?error=access_denied`), or `None` for a request that is neither.
pub fn parse_request(line: &str) -> Option<Result<Code, String>> {
    let mut parts = line.split_whitespace();
    if parts.next() != Some("GET") {
        return None;
    }
    let target = parts.next()?;
    let query = target.split_once('?').map_or("", |(_, q)| q);
    parse_query(query)
}

/// `code=..&state=..` (either order, percent-encoded), or `error=..`.
pub fn parse_query(query: &str) -> Option<Result<Code, String>> {
    let (mut code, mut state, mut error) = (None, None, None);
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = decode(v);
        match k {
            "code" => code = Some(v),
            "state" => state = Some(v),
            "error" => error = Some(v),
            _ => {}
        }
    }
    if let Some(error) = error {
        return Some(Err(match error.as_str() {
            "access_denied" => "the sign-in was cancelled in the browser".into(),
            _ => format!("Google said: {error}"),
        }));
    }
    match (code, state) {
        (Some(code), Some(state)) if !code.is_empty() => Some(Ok(Code { code, state })),
        (Some(_), _) => Some(Err("the browser came back without a whole code".into())),
        _ => None,
    }
}

/// Percent-decoding of a query value, `+` as a space; a broken escape is kept as it is.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(code: &str, state: &str) -> Option<Result<Code, String>> {
        Some(Ok(Code {
            code: code.into(),
            state: state.into(),
        }))
    }

    #[test]
    fn the_code_and_state_come_out_of_the_query_decoded() {
        assert_eq!(
            parse_query("state=s1&code=4%2F0AbC&scope=email+openid"),
            ok("4/0AbC", "s1")
        );
        assert_eq!(
            parse_request("GET /?code=a+b&state=x HTTP/1.1"),
            ok("a b", "x")
        );
        assert_eq!(parse_query("code=%zz&state=%4"), ok("%zz", "%4"));
    }

    #[test]
    fn a_refusal_or_half_a_code_is_an_error_and_other_requests_are_not_the_sign_in() {
        assert!(
            matches!(parse_query("error=access_denied&state=s"), Some(Err(e)) if e.contains("cancelled"))
        );
        assert!(matches!(parse_query("code=&state=s"), Some(Err(_))));
        assert!(matches!(parse_query("code=c"), Some(Err(_))));
        assert_eq!(parse_request("GET /favicon.ico HTTP/1.1"), None);
        assert_eq!(parse_request("POST /?code=a&state=b HTTP/1.1"), None);
        assert_eq!(parse_request(""), None);
    }

    #[test]
    fn the_listener_answers_the_browser_and_hands_the_code_on() {
        let lb = Loopback::bind().unwrap();
        let addr = lb.redirect().trim_start_matches("http://").to_owned();
        let rx = lb.spawn_wait(Duration::from_secs(10));
        let get = |path: &str| {
            let mut s = TcpStream::connect(&addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            page
        };
        assert!(get("/favicon.ico").starts_with("HTTP/1.1 404"));
        let page = get("/?code=c1&state=s1");
        assert!(page.starts_with("HTTP/1.1 200"));
        assert!(page.contains("close this tab"));
        assert_eq!(
            rx.blocking_recv().unwrap(),
            Ok(Code {
                code: "c1".into(),
                state: "s1".into()
            })
        );
    }

    #[test]
    fn nobody_coming_back_ends_the_wait() {
        let lb = Loopback::bind().unwrap();
        assert!(lb.wait(Duration::from_millis(150)).is_err());
    }
}
