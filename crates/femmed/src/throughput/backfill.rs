//! `femmed speed --backfill`: the model calls of the last days, from the transcripts Claude Code, Codex
//! and pi keep themselves, for the chats FEMME knows (docs/throughput.md).
//!
//! It runs in the CLI's own process, never in the daemon: hours of transcripts are gigabytes. The
//! store is written in short transactions with a rest between them, so the daemon's own writes wait a
//! few milliseconds at most. A call has the same id here and on the live stream: running it again adds
//! nothing, and what was measured live stays.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use femme_agents::calls::{codex, pi};
use femme_proto::Sid;
use femme_store::calls::ModelCall;
use femme_store::Store;
use serde_json::Value;

/// Rows a transaction.
const BATCH: usize = 200;
/// The rest between two.
const REST: Duration = Duration::from_millis(20);
/// A call said to be shorter or longer than this was not timed right: a copied transcript, a laptop
/// that slept.
const SANE: std::ops::RangeInclusive<u64> = 100..=1_800_000;

/// A conversation of a chat: the engine and its own id for it.
struct Talk {
    sid: Sid,
    engine: String,
    id: String,
}

/// Reads the calls since `since` (unix ms) under `home` into the store at `db`. Returns for each engine
/// how many calls it found and how many of them are new.
pub fn run(db: &Path, home: &Path, since: i64) -> Result<BTreeMap<String, (usize, usize)>, String> {
    let store = Store::open(db).map_err(|e| e.to_string())?;
    let talks = store.read(|c| Ok(talks(c)?)).map_err(|e| e.to_string())?;
    let files = Files::under(home);
    let mut found: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for t in talks {
        let Some(path) = files.of(&t) else {
            continue;
        };
        let calls = match read(&t, path, since) {
            Ok(calls) => calls,
            Err(e) => {
                eprintln!("femmed speed: {}: {e}", path.display());
                continue;
            }
        };
        let n = found.entry(t.engine.clone()).or_default();
        n.0 += calls.len();
        for some in calls.chunks(BATCH) {
            n.1 += store
                .write(|tx| tx.put_calls(some))
                .map_err(|e| e.to_string())?;
            std::thread::sleep(REST);
        }
    }
    Ok(found)
}

/// Every conversation of every chat: the one it is in, and those of engines it was moved away from.
fn talks(c: &rusqlite::Connection) -> rusqlite::Result<Vec<Talk>> {
    let mut q = c.prepare(
        "SELECT s.id, s.agent, s.agent_sid, a.json FROM sessions s \
         LEFT JOIN agent_state a ON a.session_id = s.id",
    )?;
    let mut rows = q.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let sid = femme_proto::Id(u128::from_be_bytes(r.get(0)?));
        let mut add = |engine: String, id: String| out.push(Talk { sid, engine, id });
        if let Some(id) = r.get::<_, Option<String>>(2)? {
            add(r.get(1)?, id);
        }
        let state: Option<String> = r.get(3)?;
        let state: Value = state
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        for e in state["engines"].as_array().into_iter().flatten() {
            if let (Some(agent), Some(id)) = (e["agent"].as_str(), e["agent_sid"].as_str()) {
                add(agent.to_lowercase(), id.to_owned());
            }
        }
    }
    Ok(out)
}

/// The agents' transcripts by the id in their names.
struct Files(HashMap<(&'static str, String), PathBuf>);

impl Files {
    fn under(home: &Path) -> Files {
        let mut all = HashMap::new();
        for (engine, dir, depth) in [
            // projects/<folder>/<id>.jsonl; a session's subagents are a folder further down
            ("claude", ".claude/projects", 1),
            // sessions/2026/12/30/rollout-<time>-<id>.jsonl
            ("codex", ".codex/sessions", 3),
            // sessions/<folder>/<time>_<id>.jsonl
            ("pi", ".pi/agent/sessions", 1),
        ] {
            walk(&home.join(dir), depth, &mut |path| {
                let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
                    return;
                };
                let id = match engine {
                    // a uuid is 36 long
                    "codex" => name.get(name.len().saturating_sub(36)..),
                    "pi" => name.rsplit('_').next(),
                    _ => Some(name),
                };
                if let Some(id) = id {
                    all.insert((engine, id.to_owned()), path.to_owned());
                }
            });
        }
        Files(all)
    }

    fn of(&self, t: &Talk) -> Option<&Path> {
        let engine = ["claude", "codex", "pi"]
            .into_iter()
            .find(|e| *e == t.engine)?;
        // pi's id may be the file itself
        let name = Path::new(&t.id).file_stem()?.to_str()?;
        let id = if engine == "pi" {
            name.rsplit('_').next()?
        } else {
            name
        };
        self.0.get(&(engine, id.to_owned())).map(PathBuf::as_path)
    }
}

/// The `.jsonl` files `depth` folders below `dir`.
fn walk(dir: &Path, depth: u32, f: &mut impl FnMut(&Path)) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if depth > 0 {
            walk(&path, depth - 1, f);
        } else if path.extension().is_some_and(|x| x == "jsonl") {
            f(&path);
        }
    }
}

fn read(t: &Talk, path: &Path, since: i64) -> std::io::Result<Vec<ModelCall>> {
    let file = File::open(path)?;
    let written: chrono::DateTime<chrono::Utc> = file.metadata()?.modified()?.into();
    if written.timestamp_millis() < since {
        return Ok(Vec::new());
    }
    let mut lines = BufReader::with_capacity(1 << 20, file);
    let mut reader = Reader::new(t, since);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line)? > 0 {
        reader.line(&line);
        line.clear();
    }
    Ok(reader.end())
}

/// Reads one transcript's calls, line by line.
struct Reader<'a> {
    talk: &'a Talk,
    since: i64,
    out: Vec<ModelCall>,
    /// When the next request went out, as far as the transcript says.
    asked: Option<i64>,
    /// Claude: the message being read, its request's time beside it. It has a line a block.
    open: Option<(Option<i64>, ModelCall)>,
    /// Codex: when the call's last words were written, and the turn it is in.
    wrote: Option<i64>,
    turn: String,
    model: String,
    effort: Option<String>,
}

impl<'a> Reader<'a> {
    fn new(talk: &'a Talk, since: i64) -> Reader<'a> {
        Reader {
            talk,
            since,
            out: Vec::new(),
            asked: None,
            open: None,
            wrote: None,
            turn: String::new(),
            model: "?".to_owned(),
            effort: None,
        }
    }

    fn line(&mut self, line: &[u8]) {
        match self.talk.engine.as_str() {
            "claude" => self.claude(line),
            "codex" => self.codex(line),
            _ => self.pi(line),
        }
    }

    fn end(mut self) -> Vec<ModelCall> {
        self.close();
        self.out
    }

    fn call(&self, id: String, at: i64) -> ModelCall {
        ModelCall {
            id,
            sid: self.talk.sid,
            at,
            live: false,
            engine: self.talk.engine.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            calls: 1,
            api_ms: None,
            ttft_ms: None,
            decode_ms: None,
            decode_tokens: None,
            output: 0,
            thinking: None,
            input: 0,
            cache_read: 0,
            cache_write: 0,
        }
    }

    fn keep(&mut self, c: ModelCall) {
        let timed = c.api_ms.is_some_and(|ms| SANE.contains(&ms));
        if timed && c.output > 0 && c.at >= self.since {
            self.out.push(c);
        }
    }

    /// Claude: an `assistant` line a content block, stamped when the block was whole, each with the
    /// message's usage; the last one's time is the call's end. The request followed the last `user`
    /// line, a message or a tool's result.
    fn claude(&mut self, line: &[u8]) {
        let says = |what: &str| find(line, what.as_bytes()).is_some();
        let answer = says(r#""type":"assistant""#);
        if says(r#""isSidechain":true"#) || !(answer || says(r#""type":"user""#)) {
            return;
        }
        // the line's own stamp comes last; a tool's output before it can be long
        let Some(at) = stamp(line).filter(|at| *at >= self.since) else {
            return;
        };
        if !answer {
            self.asked = Some(at);
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let m = &v["message"];
        let (Some(id), Some(model)) = (m["id"].as_str(), m["model"].as_str()) else {
            return;
        };
        if self.open.as_ref().is_none_or(|(_, c)| c.id != id) {
            self.close();
            self.model = model.to_owned();
            self.open = Some((self.asked, self.call(id.to_owned(), at)));
        }
        let Some((_, c)) = &mut self.open else {
            return;
        };
        let u = &m["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        c.at = c.at.max(at);
        // the first blocks of an older CLI carry the count from before the answer
        c.output = c.output.max(n("output_tokens"));
        c.thinking = u["output_tokens_details"]["thinking_tokens"].as_u64();
        c.input = n("input_tokens");
        c.cache_read = n("cache_read_input_tokens");
        c.cache_write = n("cache_creation_input_tokens");
    }

    fn close(&mut self) {
        if let Some((asked, mut c)) = self.open.take() {
            c.api_ms = asked.and_then(|a| u64::try_from(c.at - a).ok());
            self.keep(c);
        }
    }

    /// Codex: what the model wrote is a `response_item`, stamped when it was whole; the call's
    /// `token_count` comes after the tool it asked for has run, and the next request after that.
    fn codex(&mut self, line: &[u8]) {
        let kinds = ["\"response_item\"", "\"event_msg\"", "\"turn_context\""];
        if !kinds.iter().any(|k| find(line, k.as_bytes()).is_some()) {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(at) = v["timestamp"].as_str().and_then(millis) else {
            return;
        };
        let p = &v["payload"];
        let kind = p["type"].as_str().unwrap_or_default();
        match v["type"].as_str().unwrap_or_default() {
            "turn_context" => {
                if let Some(m) = p["model"].as_str() {
                    self.model = m.to_owned();
                }
                self.effort = p["effort"].as_str().map(str::to_owned);
                self.turn = p["turn_id"].as_str().unwrap_or_default().to_owned();
                self.asked = self.asked.or(Some(at));
            }
            "event_msg" if kind == "task_started" => (self.asked, self.wrote) = (None, None),
            "event_msg" if kind == "token_count" => {
                let info = &p["info"];
                let u = &info["last_token_usage"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                let (asked, wrote) = (self.asked.replace(at), self.wrote.take());
                let (Some(asked), Some(wrote)) = (asked, wrote) else {
                    return;
                };
                if self.turn.is_empty() {
                    return;
                }
                let total = info["total_token_usage"]["total_tokens"].as_u64();
                let id = codex::call_id(&self.turn, total.unwrap_or(0));
                let mut c = self.call(id, wrote);
                c.api_ms = u64::try_from(wrote - asked).ok();
                c.output = n("output_tokens");
                c.thinking = u["reasoning_output_tokens"].as_u64();
                c.cache_read = n("cached_input_tokens");
                c.input = n("input_tokens").saturating_sub(c.cache_read);
                c.cache_write = n("cache_write_input_tokens");
                self.keep(c);
            }
            "response_item" => match (kind, p["role"].as_str()) {
                ("message", Some("assistant")) | ("reasoning", _) => self.wrote = Some(at),
                ("message", _) => self.asked = Some(at),
                (k, _) if k.ends_with("_call") => self.wrote = Some(at),
                _ => {}
            },
            _ => {}
        }
    }

    /// pi times its calls itself.
    fn pi(&mut self, line: &[u8]) {
        if find(line, br#""role":"assistant""#).is_none() {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(c) = pi::of_message(&v["message"]) else {
            return;
        };
        if let Some(m) = c.model {
            self.model = m;
        }
        let row = ModelCall {
            api_ms: c.api_ms,
            output: c.output,
            thinking: c.thinking,
            input: c.input,
            cache_read: c.cache_read,
            cache_write: c.cache_write,
            ..self.call(c.id, c.at)
        };
        self.keep(row);
    }
}

fn find(hay: &[u8], what: &[u8]) -> Option<usize> {
    memchr::memmem::find(hay, what)
}

/// The last `"timestamp"` of a line, unix ms.
fn stamp(line: &[u8]) -> Option<i64> {
    const KEY: &[u8] = br#""timestamp":""#;
    let from = memchr::memmem::rfind(line, KEY)? + KEY.len();
    let len = line[from..].iter().position(|b| *b == b'"')?;
    millis(std::str::from_utf8(&line[from..from + len]).ok()?)
}

fn millis(rfc3339: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(rfc3339).ok()?;
    Some(at.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLAUDE: &str = "11111111-1111-4111-8111-111111111111";
    const CODEX: &str = "22222222-2222-7222-8222-222222222222";

    fn put(home: &Path, path: &str, lines: &[Value]) {
        let path = home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(path, text).unwrap();
    }

    fn time(s: u32) -> String {
        format!("2026-12-30T10:00:{:02}.{:03}Z", s / 1000, s % 1000)
    }

    /// A chat that is on Claude now and was on Codex before.
    fn chat(db: &Path) {
        drop(Store::open(db).unwrap());
        let c = rusqlite::Connection::open(db).unwrap();
        c.execute(
            "INSERT INTO sessions (id, handle, rev, owner, agent, mode, cwd, agent_sid, status, attention, created) \
             VALUES (?1, 'abcdef', 1, 'board', 'claude', 'headless', '/w', ?2, 'idle', 'none', 1)",
            (7u128.to_be_bytes(), CLAUDE),
        )
        .unwrap();
        let state = json!({"engines": [{"agent": "Codex", "agent_sid": CODEX, "upto": 9}]});
        c.execute(
            "INSERT INTO agent_state (session_id, epoch, json) VALUES (?1, 0, ?2)",
            (7u128.to_be_bytes(), state.to_string()),
        )
        .unwrap();
    }

    #[test]
    fn calls_are_read_once_from_the_transcripts_of_every_engine_a_chat_was_on() {
        let dir = tempfile::tempdir().unwrap();
        let (home, db) = (dir.path(), dir.path().join("femme.db"));
        chat(&db);
        let block = |s: u32, id: &str, out: u64, side: bool| {
            json!({"type": "assistant", "isSidechain": side, "message": {"id": id, "model": "claude-opus-5-6",
                "content": [{"type": "text", "text": "\"timestamp\":\"x\""}],
                "usage": {"input_tokens": 2, "output_tokens": out, "cache_read_input_tokens": 50,
                    "output_tokens_details": {"thinking_tokens": 30}}}, "timestamp": time(s)})
        };
        let user = |s: u32| json!({"type": "user", "isSidechain": false, "message": {"role": "user"}, "timestamp": time(s)});
        put(
            home,
            &format!(".claude/projects/-w/{CLAUDE}.jsonl"),
            &[
                user(1000),
                // two blocks of one message: the first with the count from before the answer
                block(3000, "msg_1", 1, false),
                block(9000, "msg_1", 700, false),
                block(9500, "msg_sub", 900, true),
                user(12_000),
                block(16_000, "msg_2", 300, false),
            ],
        );
        let item =
            |s: u32, p: Value| json!({"timestamp": time(s), "type": "response_item", "payload": p});
        let event =
            |s: u32, p: Value| json!({"timestamp": time(s), "type": "event_msg", "payload": p});
        let used = |s: u32, out: u64, total: u64| {
            event(
                s,
                json!({"type": "token_count", "info": {
                "total_token_usage": {"total_tokens": total},
                "last_token_usage": {"input_tokens": 100, "cached_input_tokens": 60, "output_tokens": out}}}),
            )
        };
        put(
            home,
            &format!(".codex/sessions/2026/12/30/rollout-2026-12-30T10-00-00-{CODEX}.jsonl"),
            &[
                event(0, json!({"type": "task_started"})),
                json!({"timestamp": time(100), "type": "turn_context",
                    "payload": {"turn_id": "t1", "model": "gpt-6.3-astra", "effort": "high"}}),
                item(1000, json!({"type": "message", "role": "user"})),
                item(5000, json!({"type": "custom_tool_call"})),
                // the tool ran for 20 s
                item(25_000, json!({"type": "custom_tool_call_output"})),
                used(25_010, 200, 300),
                item(31_010, json!({"type": "message", "role": "assistant"})),
                used(31_020, 240, 640),
            ],
        );
        let found = run(&db, home, 0).unwrap();
        assert_eq!(found["claude"], (2, 2));
        assert_eq!(found["codex"], (2, 2));
        let store = Store::open(&db).unwrap();
        let all = || {
            store
                .read(|c| femme_store::calls::calls_since(c, 0))
                .unwrap()
        };
        let short: Vec<_> = all()
            .into_iter()
            .map(|c| (c.engine, c.id, c.api_ms.unwrap(), c.output, c.input, c.live))
            .collect();
        let row = |e: &str, id: &str, ms, out, input| {
            (e.to_owned(), id.to_owned(), ms, out, input, false)
        };
        assert_eq!(
            short,
            [
                row("codex", "codex:t1:300", 4000, 200, 40),
                row("claude", "msg_1", 8000, 700, 2),
                row("claude", "msg_2", 4000, 300, 2),
                row("codex", "codex:t1:640", 6000, 240, 40),
            ]
        );
        assert_eq!(all()[0].effort.as_deref(), Some("high"));
        assert_eq!(
            run(&db, home, 0).unwrap()["claude"],
            (2, 0),
            "nothing twice"
        );
        // only what is asked for
        let since = millis(&time(20_000)).unwrap();
        assert_eq!(run(&db, home, since).unwrap()["codex"], (1, 0));
    }

    #[test]
    fn pi_sessions_say_what_their_calls_took() {
        let talk = Talk {
            sid: femme_proto::Id(7),
            engine: "pi".into(),
            id: "x".into(),
        };
        let mut r = Reader::new(&talk, 0);
        r.line(br#"{"type":"message","message":{"role":"assistant","provider":"opengateway","model":"deepseek/v4","timestamp":1000,"durationMs":4639,"responseId":"og-1","usage":{"input":10,"output":651,"reasoning":88}}}"#);
        r.line(br#"{"type":"message","message":{"role":"user","timestamp":9000}}"#);
        let calls = r.end();
        assert_eq!(calls.len(), 1);
        let c = &calls[0];
        assert_eq!(
            (c.id.as_str(), c.at, c.api_ms),
            ("pi:og-1", 5639, Some(4639))
        );
        assert_eq!(
            (c.model.as_str(), c.output),
            ("opengateway/deepseek/v4", 651)
        );
    }
}
