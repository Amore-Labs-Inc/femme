//! The free helpers of the ACP driver: JSON access, item bodies, ACP content as text.

use femme_proto::state::{ItemKind, ItemStatus, Question, Usage};
use serde_json::{json, Value};

use crate::items::{self, body};
use crate::{AgentEvent, StopReason};

/// `(prompt id, text)` of a marker id `<prompt id>:turn:<text>`.
pub(super) fn split_marker(id: &str) -> Option<(&str, &str)> {
    let (pid, rest) = id.split_once(':')?;
    Some((pid, rest.strip_prefix("turn:")?))
}

pub(super) fn perm_reply(rpc_id: &Value, outcome: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": rpc_id, "result": {"outcome": outcome}})
}

pub(super) fn done(id: &str, kind: ItemKind, status: ItemStatus, body: Value) -> AgentEvent {
    AgentEvent::ItemCompleted {
        id: id.to_owned(),
        kind,
        status,
        body,
        parent: None,
    }
}

/// The `Failed` completion of a question nobody answered.
pub(super) fn unanswered(q: &Question, reason: &str) -> AgentEvent {
    let item = items::QuestionItem {
        q: q.clone(),
        answered: None,
        reason: Some(reason.to_owned()),
    };
    done(
        &q.request_id,
        ItemKind::Question,
        ItemStatus::Failed,
        body(&item),
    )
}

/// An `Event` item for the line at `offset`.
pub(super) fn note(offset: u64, text: String) -> AgentEvent {
    done(
        &format!("o{offset}"),
        ItemKind::Event,
        ItemStatus::Completed,
        body(&items::Event {
            text,
            ..Default::default()
        }),
    )
}

/// The config option `id` of a session response (`configOptions`, opencode).
pub(super) fn config<'a>(r: &'a Value, id: &str) -> Option<&'a Value> {
    r["configOptions"]
        .as_array()?
        .iter()
        .find(|o| o["id"].as_str() == Some(id))
}

/// The select option `o` has the value `v`.
pub(super) fn offers(o: &Value, v: &str) -> bool {
    o["options"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x["value"].as_str() == Some(v)))
}

pub(super) fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

pub(super) fn num(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| {
            v.as_f64()
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| f as u64)
        })
        .unwrap_or(0)
}

pub(super) fn text_body(kind: ItemKind, text: String) -> Value {
    match kind {
        ItemKind::Thinking => body(&items::Thinking { text }),
        ItemKind::UserMessage => body(&items::UserMessage { text }),
        _ => body(&items::AssistantMessage { text }),
    }
}

/// One ACP content block as text; anything but text becomes a `[type]` placeholder.
pub(super) fn flatten_block(b: &Value) -> String {
    match str_of(b, "type") {
        "text" => str_of(b, "text").to_owned(),
        "" => String::new(),
        "resource_link" => format!("[{}]", str_of(b, "name")),
        t => format!("[{t}]"),
    }
}

/// A tool call's output: its `content` (text blocks, diffs as `Edited <path>` plus the new text),
/// else `rawOutput` (its `output` member, a string, or the JSON).
pub(super) fn tool_output(u: &Value) -> String {
    let parts: Vec<String> = u["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| match str_of(c, "type") {
            "content" => Some(flatten_block(&c["content"])),
            "diff" => Some(format!(
                "Edited {}\n{}",
                str_of(c, "path"),
                str_of(c, "newText")
            )),
            "terminal" => Some(format!("[terminal {}]", str_of(c, "terminalId"))),
            _ => None,
        })
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.is_empty() {
        return parts.join("\n");
    }
    match &u["rawOutput"] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        o => match o["output"].as_str() {
            Some(s) => s.to_owned(),
            None => o.to_string(),
        },
    }
}

/// A plan's entries as a markdown checklist.
pub(super) fn plan_text(entries: &Value) -> String {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let mark = match str_of(e, "status") {
                "completed" => "x",
                "in_progress" => "~",
                _ => " ",
            };
            format!("- [{mark}] {}", str_of(e, "content"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn stop_reason(s: &str) -> StopReason {
    match s {
        "end_turn" | "" => StopReason::EndTurn,
        "max_tokens" | "max_turn_requests" => StopReason::MaxTokens,
        "cancelled" => StopReason::Interrupted,
        other => StopReason::Other(other.to_owned()),
    }
}

/// `usage` of a `session/prompt` answer: `inputTokens` is the uncached input. Antigravity's
/// `outputTokens` have the thinking in them; opencode counts it beside them, which the total tells.
pub(super) fn usage(u: &Value) -> Option<Usage> {
    let n = |k: &str| num(&u[k]);
    let listed: u64 = [
        "inputTokens",
        "outputTokens",
        "cachedReadTokens",
        "cachedWriteTokens",
    ]
    .into_iter()
    .map(n)
    .sum();
    let thought = n("thoughtTokens");
    let beside = thought > 0 && n("totalTokens") == listed + thought;
    u.is_object().then(|| Usage {
        input: n("inputTokens"),
        output: n("outputTokens") + if beside { thought } else { 0 },
        cache_read: n("cachedReadTokens"),
        cache_write: n("cachedWriteTokens"),
    })
}

/// `_meta.usage` of a chunk (Qwen Code, at the end of every request): its `inputTokens` are the whole
/// prompt, what came from the cache included.
pub(super) fn request_usage(u: &Value) -> Option<Usage> {
    let cached = num(&u["cachedReadTokens"]);
    u.is_object().then(|| Usage {
        input: num(&u["inputTokens"]).saturating_sub(cached),
        output: num(&u["outputTokens"]),
        cache_read: cached,
        cache_write: num(&u["cachedWriteTokens"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers() {
        assert_eq!(split_marker("f4:turn:hi: there"), Some(("f4", "hi: there")));
        assert_eq!(split_marker("f2-7:turn:"), Some(("f2-7", "")));
        assert_eq!(split_marker("f4"), None);
        assert_eq!(split_marker("f4:answer:x"), None);
    }

    #[test]
    fn helpers() {
        assert_eq!(stop_reason("cancelled"), StopReason::Interrupted);
        assert_eq!(stop_reason(""), StopReason::EndTurn);
        assert_eq!(
            usage(
                &json!({"inputTokens": 9312, "outputTokens": 1, "cachedReadTokens": 7, "thoughtTokens": 5})
            ),
            Some(Usage {
                input: 9312,
                output: 1,
                cache_read: 7,
                cache_write: 0
            })
        );
        // opencode: 12030 + 126 + 27136 + 78 thoughts = 39370
        let beside = json!({"inputTokens": 12030, "outputTokens": 126, "totalTokens": 39370,
            "thoughtTokens": 78, "cachedReadTokens": 27136});
        assert_eq!(usage(&beside).unwrap().output, 204);
        // Antigravity: 9324 + 27 = 9351, the 26 thoughts among the 27
        let within = json!({"inputTokens": 9324, "outputTokens": 27, "totalTokens": 9351,
            "thoughtTokens": 26, "cachedReadTokens": 0, "cachedWriteTokens": 0});
        assert_eq!(usage(&within).unwrap().output, 27);
        assert_eq!(usage(&Value::Null), None);
        assert_eq!(
            flatten_block(&json!({"type": "image", "data": "x"})),
            "[image]"
        );
        assert_eq!(
            flatten_block(&json!({"type": "resource_link", "name": "a.rs", "uri": "file:///a.rs"})),
            "[a.rs]"
        );
        assert_eq!(
            tool_output(&json!({"rawOutput": {"output": "hi\n", "exit_code": 0}})),
            "hi\n"
        );
        assert_eq!(tool_output(&json!({"rawOutput": "1: x"})), "1: x");
        assert_eq!(tool_output(&json!({"rawOutput": {}})), "{}");
        assert_eq!(
            tool_output(
                &json!({"content": [{"type": "content", "content": {"type": "text", "text": ""}}], "rawOutput": {"output": ""}})
            ),
            ""
        );
        assert_eq!(
            plan_text(
                &json!([{"content": "a", "status": "pending"}, {"content": "b", "status": "in_progress"}])
            ),
            "- [ ] a\n- [~] b"
        );
    }
}
