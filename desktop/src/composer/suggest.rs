//! The suggestion line under the input: after a pause in typing, the daemon's router names the
//! fastest setting it expects to be good enough for the draft ("medium should do: about 20 s, high
//! takes about 50 s"). Tab takes it for that one message; nothing applies by itself, except in a
//! chat switched to `auto`, where it arrives taken (Tab still gives it back). Pure, so the
//! view in `composer.rs` only times, draws and sends.
//!
//! The daemon's side, through `Req::BoardApi`: `POST /api/router/hint` with `{"sid","text"}`
//! answers `{"id","effort","model","line"}` (or 204: nothing to say), and `POST /api/router/took`
//! with `{"id"}` says a message went out with it. A daemon too old for them answers with an error,
//! which is no suggestion.

use std::time::Duration;

use femme_proto::Sid;

use super::slash::EFFORTS;

/// How long typing has to rest before the daemon is asked.
pub const PAUSE: Duration = Duration::from_millis(600);

/// The shortest draft (trimmed, in characters) worth asking about.
pub const MIN_CHARS: usize = 12;

/// The models a suggestion may name, as `/model` takes them.
const MODELS: &[&str] = &["haiku", "sonnet", "opus", "fable"];

/// What the router suggests for a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// The daemon's name for this suggestion, sent back with `took`.
    pub id: String,
    /// The effort to run the message at; `None`: leave it as it is.
    pub effort: Option<String>,
    /// The model to run it on; `None`: leave it as it is. Ignored for a chat that exists (a
    /// switch mid-chat reads the whole conversation again).
    pub model: Option<String>,
    /// The line to show, as the daemon wrote it.
    pub line: String,
}

/// Whether `text` is worth asking about: a message of at least [`MIN_CHARS`], not a `/` command.
pub fn worth_asking(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() >= MIN_CHARS && !t.starts_with('/')
}

/// The body of `POST /api/router/hint`.
pub fn hint_body(sid: Sid, text: &str) -> String {
    serde_json::json!({ "sid": sid.to_string(), "text": text }).to_string()
}

/// The body of `POST /api/router/took`.
pub fn took_body(id: &str) -> String {
    serde_json::json!({ "id": id }).to_string()
}

/// The suggestion in the daemon's answer (`status`, `body`): none for anything but a 2xx with a
/// JSON body that has an `id` and a `line`. An effort or model the composer does not know is
/// read as "leave it as it is".
pub fn parse(status: u16, body: &str) -> Option<Hint> {
    if !(200..300).contains(&status) || status == 204 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let text = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_owned);
    let known = |key: &str, list: &[&str]| text(key).filter(|x| list.contains(&x.as_str()));
    let id = text("id").filter(|s| !s.is_empty())?;
    let line = text("line")
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())?;
    Some(Hint {
        id,
        effort: known("effort", EFFORTS),
        model: known("model", MODELS),
        line,
    })
}

/// The `/effort` commands around a message sent with an accepted suggestion, in a chat at
/// `current` effort: one before to switch, one after to switch back, so the choice holds for that
/// message only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Sent (queued) before the message.
    pub before: Option<String>,
    /// Sent (queued) after it.
    pub after: Option<String>,
}

/// The [`Plan`] for a suggested `effort` in a chat at `current`. Nothing when the suggestion names
/// no effort or the chat is at it already; no switch back when the chat's effort is not known.
pub fn plan(effort: Option<&str>, current: Option<&str>) -> Plan {
    match effort {
        Some(e) if current != Some(e) => Plan {
            before: Some(format!("/effort {e}")),
            after: current.map(|c| format!("/effort {c}")),
        },
        _ => Plan::default(),
    }
}

/// Whether a suggestion that just arrived shows already taken: in a chat that follows the router
/// without asking (`auto`), yes; Tab still gives it back for that one message.
pub fn arrives_taken(auto: bool) -> bool {
    auto
}

/// The line once the suggestion is taken: what the next message runs at, then the daemon's line.
pub fn accepted_line(hint: &Hint) -> String {
    match &hint.effort {
        Some(e) => format!("this message runs at {e} · {}", hint.line),
        None => hint.line.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

    #[test]
    fn which_drafts_are_asked_about() {
        assert!(!worth_asking(""));
        assert!(!worth_asking("   fix it    "));
        assert!(worth_asking("fix the login"));
        assert!(worth_asking("  çğüşöı çğüşöı "));
        assert!(!worth_asking("/effort medium please"));
        assert!(!worth_asking("   /compact the whole thing"));
    }

    #[test]
    fn hint_bodies() {
        let v: serde_json::Value = serde_json::from_str(&hint_body(Id(3), "a \"b\"")).unwrap();
        assert_eq!(v["sid"], Id(3).to_string());
        assert_eq!(v["text"], "a \"b\"");
        let v: serde_json::Value = serde_json::from_str(&took_body("h1")).unwrap();
        assert_eq!(v["id"], "h1");
    }

    #[test]
    fn reads_the_answer() {
        let full = r#"{"id":"h1","effort":"medium","model":"sonnet","line":"medium should do: about 20 s"}"#;
        assert_eq!(
            parse(200, full),
            Some(Hint {
                id: "h1".into(),
                effort: Some("medium".into()),
                model: Some("sonnet".into()),
                line: "medium should do: about 20 s".into(),
            })
        );
        let nulls = r#"{"id":"h2","effort":null,"model":null,"line":"as it is"}"#;
        let h = parse(200, nulls).unwrap();
        assert_eq!((h.effort, h.model), (None, None));
        // unknown names leave things as they are
        let odd = r#"{"id":"h3","effort":"ultra","model":"gpt","line":"x"}"#;
        let h = parse(200, odd).unwrap();
        assert_eq!((h.effort, h.model), (None, None));
    }

    #[test]
    fn nothing_to_suggest() {
        assert_eq!(parse(204, ""), None);
        assert_eq!(parse(200, ""), None);
        assert_eq!(parse(404, r#"{"id":"h","line":"x"}"#), None);
        assert_eq!(parse(500, "oops"), None);
        assert_eq!(parse(200, "<html>"), None);
        assert_eq!(parse(200, r#"{"id":"h"}"#), None);
        assert_eq!(parse(200, r#"{"id":"h","line":"  "}"#), None);
        assert_eq!(parse(200, r#"{"line":"x"}"#), None);
        assert_eq!(parse(200, r#"[1,2]"#), None);
    }

    #[test]
    fn effort_for_one_message() {
        assert_eq!(
            plan(Some("medium"), Some("high")),
            Plan {
                before: Some("/effort medium".into()),
                after: Some("/effort high".into()),
            }
        );
        // the chat's effort is not known: nothing to switch back to
        assert_eq!(
            plan(Some("medium"), None),
            Plan {
                before: Some("/effort medium".into()),
                after: None,
            }
        );
        assert_eq!(plan(Some("high"), Some("high")), Plan::default());
        assert_eq!(plan(None, Some("high")), Plan::default());
    }

    #[test]
    fn auto_chats_get_it_taken() {
        assert!(arrives_taken(true));
        assert!(!arrives_taken(false));
    }

    #[test]
    fn accepted_says_the_effort() {
        let mut h = parse(200, r#"{"id":"h","effort":"low","line":"low should do"}"#).unwrap();
        assert_eq!(
            accepted_line(&h),
            "this message runs at low · low should do"
        );
        h.effort = None;
        assert_eq!(accepted_line(&h), "low should do");
    }
}
