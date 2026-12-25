//! Who speaks when, from outside FEMME. The one source today is the add-on for Meet and Teams (`browser/meet`),
//! which posts what it knows once a second to [`PORT`] on this computer while a meeting is
//! recorded; at any time it says whether a call is on ([`Door`]). Each post is kept as a line of `names.jsonl`. [`read`] turns the file into spans and
//! names. Another source only has to give those two; with none, every line says "unknown".

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use super::cut::Span;

pub const PORT: u16 = 8178;
const FILE: &str = "names.jsonl";
/// Longest post taken.
const POST_MAX: usize = 4 << 20;

/// How long a taken port is waited for before the next try.
const TAKEN: Duration = Duration::from_secs(10);

/// Where the add-on finds FEMME, on this computer only. While a meeting is recorded it takes who
/// speaks; at any time it takes whether a call is on: a random id and yes or no.
pub struct Door(Arc<Shared>);

struct Shared {
    port: AtomicU16,
    stop: AtomicBool,
    recording: Mutex<Option<(PathBuf, Arc<Heard>)>>,
    calls: UnboundedSender<Call>,
}

/// Takes the names of one recorded meeting until dropped.
pub struct Listener(Arc<Shared>, Arc<Heard>);

#[derive(Default)]
struct Heard {
    /// A message came, and one that says who speaks.
    message: AtomicBool,
    speaker: AtomicBool,
    /// The last message said that no name can come: the page is not as the add-on knows it.
    blind: AtomicBool,
}

impl Listener {
    /// Whether the add-on has said anything, whether it has said who speaks, and whether it now says
    /// that it cannot.
    pub fn heard(&self) -> (bool, bool, bool) {
        let is = |b: &AtomicBool| b.load(Ordering::Relaxed);
        (is(&self.1.message), is(&self.1.speaker), is(&self.1.blind))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let mut now = self.0.recording.lock().unwrap();
        if now.as_ref().is_some_and(|(_, h)| Arc::ptr_eq(h, &self.1)) {
            *now = None;
        }
    }
}

impl Door {
    /// Opens on `port` (0: any), as soon as it is free. Calls that begin and end go to `calls`.
    pub fn open(port: u16, calls: UnboundedSender<Call>) -> Door {
        let shared = Arc::new(Shared {
            port: AtomicU16::new(0),
            stop: AtomicBool::new(false),
            recording: Mutex::new(None),
            calls,
        });
        let s = shared.clone();
        std::thread::spawn(move || {
            let server = loop {
                match TcpListener::bind(("127.0.0.1", port)) {
                    Ok(l) => break l,
                    // another FEMME has it
                    Err(_) => std::thread::sleep(TAKEN),
                }
                if s.stop.load(Ordering::Relaxed) {
                    return;
                }
            };
            let port = server.local_addr().map_or(port, |a| a.port());
            s.port.store(port, Ordering::Relaxed);
            for conn in server.incoming() {
                if s.stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(c) = conn {
                    serve(c, &s).ok();
                }
            }
        });
        Door(shared)
    }

    /// Takes the names of the meeting in `dir` from now on.
    pub fn listen(&self, dir: &Path) -> Listener {
        let heard = Arc::new(Heard::default());
        *self.0.recording.lock().unwrap() = Some((dir.join(FILE), heard.clone()));
        Listener(self.0.clone(), heard)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
        // wakes the accept
        TcpStream::connect(("127.0.0.1", self.0.port.load(Ordering::Relaxed))).ok();
    }
}

/// What the add-on says of a call, and all it says: a random id, whether the call is on, and
/// whether the user shares the screen in it.
#[derive(Debug, PartialEq)]
pub struct Call {
    pub id: String,
    pub on: bool,
    pub shares: bool,
}

/// The [`Call`], when that is what `body` says and nothing else.
fn call(body: &[u8]) -> Option<Call> {
    let Value::Object(m) = serde_json::from_slice(body).ok()? else {
        return None;
    };
    let (id, on) = (m.get("id")?.as_str()?, m.get("in")?.as_bool()?);
    let shares = m.get("share")?.as_bool()?;
    let plain = id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    (m.len() == 3 && plain).then(|| Call {
        id: id.to_owned(),
        on,
        shares,
    })
}

fn serve(conn: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let port = shared.port.load(Ordering::Relaxed);
    let recording = shared.recording.lock().unwrap().clone();
    conn.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut r = BufReader::new(conn).take(POST_MAX as u64 + 16_384);
    let (mut head, mut len, mut ours, mut local) = (String::new(), 0, false, false);
    r.read_line(&mut head)?;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        match k.to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().unwrap_or(0),
            // a web page cannot send either of these with another value of its choosing
            "origin" => ours = v.trim().starts_with("chrome-extension://"),
            "host" => local = v.trim() == format!("127.0.0.1:{port}"),
            _ => {}
        }
    }
    let answer = if !local {
        ("403 Forbidden", "{}")
    } else if head.starts_with("GET /meet ") {
        let on = recording.is_some();
        (
            "200 OK",
            if on {
                r#"{"recording":true}"#
            } else {
                r#"{"recording":false}"#
            },
        )
    } else if head.starts_with("POST /call ") && ours && len <= 200 {
        let mut body = vec![0; len];
        r.read_exact(&mut body)?;
        match call(&body) {
            Some(c) => {
                shared.calls.send(c).ok();
                ("200 OK", "{}")
            }
            None => ("400 Bad Request", "{}"),
        }
    } else if let (true, Some((file, heard))) = (
        head.starts_with("POST /meet ") && ours && len <= POST_MAX,
        &recording,
    ) {
        let mut body = vec![0; len];
        r.read_exact(&mut body)?;
        // only what parses is kept, on one line
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) => {
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(file)?;
                f.write_all(format!("{v}\n").as_bytes())?;
                heard.message.store(true, Ordering::Relaxed);
                let blind = v["health"]["blind"].is_string();
                heard.blind.store(blind, Ordering::Relaxed);
                if v["spans"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|s| s["id"].is_string()))
                {
                    heard.speaker.store(true, Ordering::Relaxed);
                }
                ("200 OK", "{}")
            }
            Err(_) => ("400 Bad Request", "{}"),
        }
    } else {
        ("403 Forbidden", "{}")
    };
    let (status, body) = answer;
    let mut conn = r.into_inner().into_inner();
    write!(
        conn,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// What the names source said so far.
#[derive(Debug, Default, PartialEq)]
pub struct Names {
    /// Who speaks when; `who` is the number of a voice, which is another person's later on.
    pub spans: Vec<Span>,
    /// The person behind each span, where the source was sure.
    ids: Vec<Option<String>>,
    names: BTreeMap<String, String>,
    /// Everyone in the call but the user, by name.
    pub people: Vec<String>,
}

impl Names {
    /// The name of voice `who` between `start` and `end`: only when all that was heard of it then
    /// is one and the same person's.
    pub fn name(&self, who: &str, start: i64, end: i64) -> Option<&str> {
        let mut ids = self
            .spans
            .iter()
            .zip(&self.ids)
            .filter(|(s, _)| s.who == who && s.start < end && s.end > start)
            .map(|(_, id)| id.as_deref());
        let id = ids.next()??;
        ids.all(|i| i == Some(id)).then_some(())?;
        self.names.get(id).map(String::as_str)
    }

    /// The people of the call, those who spoke first.
    pub fn speakers_first(&self) -> Vec<&str> {
        let spoke: HashSet<&str> = self
            .ids
            .iter()
            .flatten()
            .filter_map(|id| self.names.get(id).map(String::as_str))
            .collect();
        let mut all: Vec<&str> = self.people.iter().map(String::as_str).collect();
        all.sort_by_key(|p| !spoke.contains(p));
        all
    }
}

pub fn read(dir: &Path) -> Names {
    std::fs::read_to_string(dir.join(FILE)).map_or_else(|_| Names::default(), |t| parse(&t))
}

fn parse(text: &str) -> Names {
    // a span is told again every second while it grows: the last word on it holds
    let mut spans: BTreeMap<(i64, String), (i64, Option<String>)> = BTreeMap::new();
    let mut people = BTreeMap::new();
    for v in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let call = v["call"].as_str().unwrap_or("");
        let key = |csrc: &Value| format!("{call}#{csrc}");
        for p in v["people"].as_array().into_iter().flatten() {
            if let (Some(id), Some(name)) = (p["id"].as_str(), p["name"].as_str()) {
                // one line, not too long: it goes into a hint and a transcript
                let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
                let name = name.chars().take(80).collect::<String>();
                people.insert(id.to_owned(), (name, p["self"] == true));
            }
        }
        for s in v["spans"].as_array().into_iter().flatten() {
            if let (Some(a), Some(b)) = (s["start"].as_f64(), s["end"].as_f64()) {
                let id = s["id"].as_str().map(str::to_owned);
                spans.insert((a as i64, key(&s["csrc"])), (b as i64, id));
            }
        }
    }
    let mut others: Vec<String> = people
        .values()
        .filter(|p| !p.1)
        .map(|p| p.0.clone())
        .collect();
    others.sort();
    others.dedup();
    let (spans, ids) = spans
        .into_iter()
        .map(|((start, who), (end, id))| (Span { who, start, end }, id))
        .unzip();
    Names {
        spans,
        ids,
        names: people.into_iter().map(|(id, p)| (id, p.0)).collect(),
        people: others,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_word_on_a_span_holds_and_a_late_name_names_it() {
        let n = parse(
            r#"{"call":"x","people":[{"id":"d1","name":"Me Demo","self":true}],"spans":[{"csrc":7,"id":null,"start":1000.4,"end":1500}]}
broken
{"call":"x","people":[{"id":"d2","name":"Ayse\n Demo","self":false}],"spans":[{"csrc":7,"id":"d2","start":1000.4,"end":2500},{"csrc":9,"id":null,"start":3000,"end":4000}]}"#,
        );
        let span = |who: &str, start, end| Span {
            who: who.into(),
            start,
            end,
        };
        assert_eq!(n.spans, [span("x#7", 1000, 2500), span("x#9", 3000, 4000)]);
        assert_eq!(n.name("x#7", 900, 2600), Some("Ayse Demo"));
        assert_eq!(n.name("x#9", 3000, 4000), None);
        assert_eq!(n.name("x#7", 5000, 6000), None, "not heard then");
        assert_eq!(n.people, ["Ayse Demo"]);
    }

    #[test]
    fn a_number_given_to_someone_else_never_carries_the_old_name() {
        let n = parse(
            r#"{"call":"x","people":[{"id":"a","name":"Ayse"},{"id":"b","name":"Bora"},{"id":"c","name":"Can"}],"spans":[{"csrc":7,"id":"a","start":1000,"end":3000},{"csrc":7,"id":null,"start":8000,"end":9000},{"csrc":7,"id":"b","start":20000,"end":22000},{"csrc":7,"id":"a","start":22300,"end":24000}]}"#,
        );
        assert_eq!(n.name("x#7", 1000, 3000), Some("Ayse"));
        assert_eq!(n.name("x#7", 8000, 9000), None);
        assert_eq!(n.name("x#7", 20_000, 22_000), Some("Bora"));
        assert_eq!(
            n.name("x#7", 20_000, 24_000),
            None,
            "two people in one piece"
        );
        assert_eq!(n.speakers_first(), ["Ayse", "Bora", "Can"]);
    }

    #[test]
    fn only_the_add_on_is_listened_to() {
        let dir = std::env::temp_dir().join(format!("femme-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
        let door = Door::open(0, tx);
        let port = loop {
            match door.0.port.load(Ordering::Relaxed) {
                0 => std::thread::sleep(Duration::from_millis(5)),
                p => break p,
            }
        };
        let ask = |text: String| {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(text.as_bytes()).unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        };
        let post = |origin: &str, host: &str| {
            ask(format!("POST /meet HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Length: 13\r\n\r\n{{\"spans\": []}}"))
        };
        let host = format!("127.0.0.1:{port}");
        let asked = || ask(format!("GET /meet HTTP/1.1\r\nHost: {host}\r\n\r\n"));
        // nothing is recorded: who speaks is neither asked for nor taken, whether a call is on is
        assert!(asked().contains(r#""recording":false"#));
        assert!(post("chrome-extension://abc", &host).starts_with("HTTP/1.1 403"));
        let call = |origin: &str, body: &str| {
            ask(format!("POST /call HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n{body}", body.len()))
        };
        let id = "0b9d2c1e-1111-4222-8333-444455556666";
        let on = format!(r#"{{"id":"{id}","in":true,"share":false}}"#);
        assert!(call("https://evil.example", &on).starts_with("HTTP/1.1 403"));
        let more = format!(r#"{{"id":"{id}","in":true,"share":false,"title":"x"}}"#);
        assert!(call("chrome-extension://abc", &more).starts_with("HTTP/1.1 400"));
        let named = r#"{"id":"Weekly with Ayse","in":true,"share":false}"#;
        assert!(call("chrome-extension://abc", named).starts_with("HTTP/1.1 400"));
        assert!(calls.try_recv().is_err());
        assert!(call("chrome-extension://abc", &on).starts_with("HTTP/1.1 200"));
        assert_eq!(
            calls.try_recv().unwrap(),
            Call {
                id: id.to_owned(),
                on: true,
                shares: false
            }
        );
        let l = door.listen(&dir);
        assert!(asked().contains(r#""recording":true"#));
        assert!(post("https://evil.example", &host).starts_with("HTTP/1.1 403"));
        assert!(post("chrome-extension://abc", "evil.example").starts_with("HTTP/1.1 403"));
        assert!(!dir.join(FILE).exists());
        assert!(post("chrome-extension://abc", &host).starts_with("HTTP/1.1 200"));
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            "{\"spans\":[]}\n"
        );
        assert_eq!(l.heard(), (true, false, false));
        let said = r#"{"health":{"blind":"no call object"},"spans":[{"id":null}]}"#;
        ask(format!("POST /meet HTTP/1.1\r\nHost: {host}\r\nOrigin: chrome-extension://abc\r\nContent-Length: {}\r\n\r\n{said}", said.len()));
        assert_eq!(l.heard(), (true, false, true));
        drop(l);
        assert!(asked().contains(r#""recording":false"#));
        std::fs::remove_dir_all(dir).ok();
    }
}
