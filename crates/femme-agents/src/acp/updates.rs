//! `session/update` notifications: text chunks, tool calls, plans and the session's notices.

use femme_proto::state::{ItemKind, ItemStatus, Usage};
use serde_json::Value;

use super::wire::{
    done, flatten_block, num, plan_text, request_usage, str_of, text_body, tool_output,
};
use super::{AcpDriver, AskKind, Flavor, Text, Tool};
use crate::common;
use crate::items::{self, body};
use crate::AgentEvent;

impl<F: Flavor> AcpDriver<F> {
    pub(super) fn on_update(&mut self, offset: u64, v: &Value, ev: &mut Vec<AgentEvent>) {
        let u = &v["params"]["update"];
        if let (Some(turn), Some(used)) = (&mut self.turn, request_usage(&u["_meta"]["usage"])) {
            let sum = turn.usage.get_or_insert_with(Usage::default);
            sum.input += used.input;
            sum.output += used.output;
            sum.cache_read += used.cache_read;
            sum.cache_write += used.cache_write;
        }
        if self.compaction_said(offset, u, &flatten_block(&u["content"]), ev) {
            return;
        }
        match str_of(u, "sessionUpdate") {
            k @ ("agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk") => {
                let kind = match k {
                    "agent_message_chunk" => ItemKind::AssistantMessage,
                    "agent_thought_chunk" => ItemKind::Thinking,
                    _ => ItemKind::UserMessage,
                };
                let text = flatten_block(&u["content"]);
                // Qwen Code marks each request's start and end with an empty chunk: no item
                if text.is_empty() {
                    return;
                }
                if kind != ItemKind::UserMessage {
                    self.compact_spoke();
                } else if !self.loading && self.is_ours(u, &text) {
                    return;
                }
                self.content(offset, ev);
                self.chunk(offset, kind, &text, ev);
            }
            "tool_call" | "tool_call_update" => {
                self.content(offset, ev);
                self.close_text(ev);
                self.on_tool(offset, u, ev);
            }
            "plan" => {
                self.content(offset, ev);
                self.close_text(ev);
                let text = plan_text(&u["entries"]);
                let id = match &self.plan {
                    Some((id, _)) => id.clone(),
                    None => {
                        let id = format!("o{offset}");
                        self.off.item_open(&id, offset);
                        ev.push(AgentEvent::ItemStarted {
                            id: id.clone(),
                            kind: ItemKind::Plan,
                            preview: String::new(),
                            parent: None,
                        });
                        id
                    }
                };
                ev.push(AgentEvent::ItemUpdated {
                    id: id.clone(),
                    body: body(&items::Plan { text: text.clone() }),
                });
                self.plan = Some((id, text));
            }
            // another conversation's size is not this one's
            "usage_update"
                if self.sid.is_some()
                    && v["params"]["sessionId"]
                        .as_str()
                        .is_some_and(|s| Some(s) != self.sid.as_deref()) => {}
            "usage_update" => {
                let used = num(&u["used"]);
                ev.push(AgentEvent::Context {
                    used,
                    window: u["size"].as_u64(),
                    compact_at: None,
                });
                self.compact_counted(offset, used, ev);
            }
            "available_commands_update" => ev.push(AgentEvent::Commands(
                u["availableCommands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["name"].as_str().map(str::to_owned))
                    .collect(),
            )),
            "current_mode_update" => {
                ev.push(AgentEvent::PermissionMode(
                    str_of(u, "currentModeId").to_owned(),
                ));
            }
            "session_info_update" | "config_option_update" => {}
            _ => ev.push(AgentEvent::Raw(v.clone())),
        }
    }

    pub(super) fn chunk(
        &mut self,
        offset: u64,
        kind: ItemKind,
        text: &str,
        ev: &mut Vec<AgentEvent>,
    ) {
        if self.text.as_ref().is_some_and(|t| t.kind != kind) {
            self.close_text(ev);
        }
        let t = self.text.get_or_insert_with(|| {
            let id = format!("o{offset}");
            self.off.item_open(&id, offset);
            if kind != ItemKind::UserMessage {
                ev.push(AgentEvent::ItemStarted {
                    id: id.clone(),
                    kind,
                    preview: String::new(),
                    parent: None,
                });
            }
            Text {
                id,
                kind,
                text: String::new(),
            }
        });
        if text.is_empty() {
            return;
        }
        t.text.push_str(text);
        if kind != ItemKind::UserMessage {
            ev.push(AgentEvent::ItemDelta {
                id: t.id.clone(),
                text: text.to_owned(),
            });
        }
    }

    pub(super) fn close_text(&mut self, ev: &mut Vec<AgentEvent>) {
        if let Some(t) = self.text.take() {
            self.off.item_close(&t.id);
            ev.push(done(
                &t.id,
                t.kind,
                ItemStatus::Completed,
                text_body(t.kind, t.text),
            ));
        }
    }

    pub(super) fn close_plan(&mut self, status: ItemStatus, ev: &mut Vec<AgentEvent>) {
        if let Some((id, text)) = self.plan.take() {
            self.off.item_close(&id);
            ev.push(done(
                &id,
                ItemKind::Plan,
                status,
                body(&items::Plan { text }),
            ));
        }
    }

    pub(super) fn on_tool(&mut self, offset: u64, u: &Value, ev: &mut Vec<AgentEvent>) {
        let id = str_of(u, "toolCallId").to_owned();
        if id.is_empty() {
            return ev.push(AgentEvent::Raw(u.clone()));
        }
        let name = match (str_of(u, "name"), str_of(u, "title")) {
            ("", "") => str_of(u, "kind"),
            ("", t) => t,
            (n, _) => n,
        }
        .to_owned();
        self.compact_tool(&name);
        let input = if u["rawInput"].is_null() {
            u["args"].clone()
        } else {
            u["rawInput"].clone()
        };
        let status = str_of(u, "status");
        if name == "ask_question" || self.is_ask(&id) {
            // asked by the `tool_call` only: the updates that follow an answer (`in_progress`,
            // `completed`) must not ask again a question this driver never saw answered
            let first = str_of(u, "sessionUpdate") == "tool_call";
            return self.on_ask(offset, &id, &input, status, first, ev);
        }
        if !self.tools.contains_key(&id) {
            self.tools.insert(
                id.clone(),
                Tool {
                    name: name.clone(),
                    input: Value::Null,
                    done: false,
                },
            );
            self.off.item_open(&id, offset);
            let title = str_of(u, "title");
            ev.push(AgentEvent::ItemStarted {
                id: id.clone(),
                kind: ItemKind::ToolCall,
                preview: common::preview(if title.is_empty() { &name } else { title }),
                parent: None,
            });
        }
        let Some(t) = self.tools.get_mut(&id) else {
            return;
        };
        if t.done {
            return;
        }
        if !input.is_null() && t.input != input {
            t.input = input;
            ev.push(AgentEvent::ItemUpdated {
                id: id.clone(),
                body: self.call_body(&id),
            });
        }
        if matches!(status, "completed" | "failed") {
            let failed = status == "failed";
            let output = tool_output(u);
            self.finish_tool(&id, output, failed, ev);
        }
    }

    pub(super) fn is_ask(&self, call: &str) -> bool {
        self.questions
            .values()
            .any(|a| matches!(&a.kind, AskKind::Tool { call: c, .. } if c == call))
    }

    pub(super) fn call_body(&self, id: &str) -> Value {
        let (name, input) = self
            .tools
            .get(id)
            .map(|t| (t.name.clone(), t.input.clone()))
            .unwrap_or_default();
        body(&items::ToolCall {
            name,
            input,
            call_id: id.to_owned(),
            task: None,
        })
    }

    pub(super) fn finish_tool(
        &mut self,
        id: &str,
        output: String,
        failed: bool,
        ev: &mut Vec<AgentEvent>,
    ) {
        if let Some(t) = self.tools.get_mut(id) {
            t.done = true;
        }
        self.off.item_close(id);
        let status = if failed {
            ItemStatus::Failed
        } else {
            ItemStatus::Completed
        };
        ev.push(done(id, ItemKind::ToolCall, status, self.call_body(id)));
        let res = items::ToolResult {
            call_id: id.to_owned(),
            output,
            is_error: failed,
            link: None,
        };
        ev.push(done(
            &format!("{id}:result"),
            ItemKind::ToolResult,
            status,
            body(&res),
        ));
    }

    pub(super) fn fail_tool(&mut self, id: &str, ev: &mut Vec<AgentEvent>) {
        match self.tools.get_mut(id) {
            Some(t) if !t.done => t.done = true,
            _ => return,
        }
        self.off.item_close(id);
        ev.push(done(
            id,
            ItemKind::ToolCall,
            ItemStatus::Failed,
            self.call_body(id),
        ));
    }
}
