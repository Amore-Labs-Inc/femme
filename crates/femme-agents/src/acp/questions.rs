//! Questions: agy's `ask_question` tool (answered with a prompt) and `session/request_permission`.

use femme_proto::rpc::{Answer, PromptHow};
use femme_proto::state::Question;
use serde_json::{json, Value};

use super::wire::{perm_reply, str_of, unanswered};
use super::{AcpDriver, Ask, AskKind, Flavor};
use crate::{AgentEvent, Driver, Error, Out};

impl<F: Flavor> AcpDriver<F> {
    pub(super) fn on_ask(
        &mut self,
        offset: u64,
        call: &str,
        input: &Value,
        status: &str,
        first: bool,
        ev: &mut Vec<AgentEvent>,
    ) {
        if matches!(status, "completed" | "failed") {
            // the agent closed the call itself: what nobody answered is withdrawn
            for id in self.call_questions(call) {
                let why = format!("withdrawn by {}", F::NAME);
                self.drop_question(&id, &why, ev);
            }
            return self.update_status(ev);
        }
        if !first {
            return;
        }
        let qs: Vec<&Value> = input["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        let n = qs.len();
        for (i, q) in qs.into_iter().enumerate() {
            let rid = if n == 1 {
                call.to_owned()
            } else {
                format!("{call}#{i}")
            };
            let options: Vec<String> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| match o {
                    Value::String(s) => Some(s.clone()),
                    o => o["label"].as_str().map(str::to_owned),
                })
                .collect();
            let question = Question {
                request_id: rid.clone(),
                prompt: str_of(q, "question").to_owned(),
                free_text: true,
                multi: q["is_multi_select"].as_bool().unwrap_or(false),
                options,
            };
            self.ask(
                offset,
                question,
                AskKind::Tool {
                    call: call.to_owned(),
                    answer: None,
                },
                ev,
            );
        }
    }

    pub(super) fn on_permission(&mut self, offset: u64, v: &Value, ev: &mut Vec<AgentEvent>) {
        // it works: a stop it may not have heard is said again now, and takes this question back
        self.said |= !self.loading;
        let p = &v["params"];
        let tc = &p["toolCall"];
        let call = str_of(tc, "toolCallId");
        let rid = if call.is_empty() {
            format!("o{offset}:perm")
        } else {
            format!("{call}:perm")
        };
        let opts: Vec<&Value> = p["options"].as_array().into_iter().flatten().collect();
        // Qwen Code's ask_user_question: the questions ride in the request, the answers go back in it
        let qs = tc["rawInput"]["questions"]
            .as_array()
            .filter(|q| !q.is_empty());
        if let Some(qs) = qs {
            let allow = opts
                .iter()
                .find(|o| str_of(o, "kind") == "allow_once")
                .or(opts.first())
                .map(|o| str_of(o, "optionId").to_owned())
                .unwrap_or_default();
            for (i, q) in qs.iter().enumerate() {
                let question = Question {
                    request_id: format!("{rid}#{i}"),
                    prompt: str_of(q, "question").to_owned(),
                    options: q["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|o| o["label"].as_str().map(str::to_owned))
                        .collect(),
                    multi: q["multiSelect"].as_bool().unwrap_or(false),
                    free_text: true,
                };
                let kind = AskKind::PermAsk {
                    rpc_id: v["id"].clone(),
                    allow: allow.clone(),
                    call: rid.clone(),
                    index: i,
                    answer: None,
                };
                self.ask(offset, question, kind, ev);
            }
            return;
        }
        let title = match str_of(tc, "title") {
            "" => str_of(tc, "name"),
            t => t,
        };
        let q = Question {
            request_id: rid,
            prompt: format!("Allow {title}?"),
            options: opts.iter().map(|o| str_of(o, "name").to_owned()).collect(),
            multi: false,
            free_text: false,
        };
        let kind = AskKind::Perm {
            rpc_id: v["id"].clone(),
            ids: opts
                .iter()
                .map(|o| str_of(o, "optionId").to_owned())
                .collect(),
        };
        self.ask(offset, q, kind, ev);
    }

    pub(super) fn ask(
        &mut self,
        offset: u64,
        q: Question,
        kind: AskKind,
        ev: &mut Vec<AgentEvent>,
    ) {
        let rid = q.request_id.clone();
        if self.questions.contains_key(&rid) {
            return;
        }
        if let Some(g) = self.given.get_mut(&rid) {
            // answered already (before a restart, or earlier in this replay)
            g.0 = offset;
            return;
        }
        self.questions.insert(
            rid.clone(),
            Ask {
                q: q.clone(),
                offset,
                kind,
            },
        );
        self.off.item_open(&rid, offset);
        ev.push(AgentEvent::QuestionAsked { item_id: rid, q });
        self.update_status(ev);
    }

    /// A question that ends unanswered.
    pub(super) fn drop_question(&mut self, id: &str, reason: &str, ev: &mut Vec<AgentEvent>) {
        if let Some(a) = self.questions.remove(id) {
            self.off.item_close(id);
            ev.push(unanswered(&a.q, reason));
            ev.push(AgentEvent::QuestionResolved {
                request_id: id.to_owned(),
            });
        }
    }

    /// The prompt that answers the `ask_question` call `call`, once every question of it has an
    /// answer; `None` while one is open or when all were cancelled.
    pub(super) fn tool_answer(&self, call: &str) -> Option<Option<String>> {
        let mut parts = Vec::new();
        let mut n = 0;
        for a in self.questions.values() {
            if let AskKind::Tool { call: c, answer } = &a.kind {
                if c == call {
                    n += 1;
                    match answer {
                        None => return None,
                        Some(Some(t)) => parts.push(format!("{}: {t}", a.q.prompt)),
                        Some(None) => {}
                    }
                }
            }
        }
        Some(match (n, parts.is_empty()) {
            (_, true) => None,
            // one question: the answer alone, as a user typing it would
            (1, false) => self.questions.values().find_map(|a| match &a.kind {
                AskKind::Tool {
                    call: c,
                    answer: Some(Some(t)),
                } if c == call => Some(t.clone()),
                _ => None,
            }),
            _ => Some(parts.join("\n")),
        })
    }

    /// The question ids of the `ask_question` call `call`.
    pub(super) fn call_questions(&self, call: &str) -> Vec<String> {
        self.questions
            .iter()
            .filter(|(_, a)| matches!(&a.kind, AskKind::Tool { call: c, .. } if c == call))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// `ask_question`: the answer goes out as a prompt (see the module docs). A permission
    /// request: an option by index (`Option`, one-element `Options`) or label (`Text`); `Cancel`
    /// is the `cancelled` outcome.
    pub(super) fn answer_question(
        &mut self,
        request_id: &str,
        answer: &Answer,
        out: &mut Out,
    ) -> Result<(), Error> {
        if self.exited {
            return Err(Error::State(F::EXITED));
        }
        let a = self
            .questions
            .get(request_id)
            .ok_or_else(|| Error::UnknownRequest(request_id.to_owned()))?;
        let opts = &a.q.options;
        let pick = |i: u16| {
            opts.get(usize::from(i))
                .cloned()
                .ok_or_else(|| Error::Bad(format!("no option {i}")))
        };
        let offset = a.offset;
        match &a.kind {
            AskKind::Perm { rpc_id, ids } => {
                let idx = match answer {
                    Answer::Cancel => None,
                    Answer::Option(i) => Some(usize::from(*i)),
                    Answer::Options(v) if v.len() == 1 => Some(usize::from(v[0])),
                    Answer::Text(t) => Some(
                        opts.iter()
                            .position(|o| o == t)
                            .ok_or_else(|| Error::Bad(format!("no option {t:?}")))?,
                    ),
                    other => {
                        return Err(Error::Bad(format!(
                            "a permission takes one option, not {other:?}"
                        )))
                    }
                };
                let outcome = match idx {
                    None => json!({"outcome": "cancelled"}),
                    Some(i) => {
                        let id = ids
                            .get(i)
                            .ok_or_else(|| Error::Bad(format!("no option {i}")))?;
                        json!({"outcome": "selected", "optionId": id})
                    }
                };
                out.line(&perm_reply(rpc_id, outcome));
                self.questions.remove(request_id);
                self.off.item_close(request_id);
            }
            AskKind::Tool {
                answer: Some(_), ..
            }
            | AskKind::PermAsk {
                answer: Some(_), ..
            } => return Err(Error::UnknownRequest(request_id.to_owned())),
            AskKind::PermAsk {
                rpc_id,
                allow,
                call,
                ..
            } => {
                let (rpc_id, allow, call) = (rpc_id.clone(), allow.clone(), call.clone());
                let text = match answer {
                    Answer::Cancel => None,
                    Answer::Option(i) => Some(pick(*i)?),
                    Answer::Options(v) => Some(
                        v.iter()
                            .map(|i| pick(*i))
                            .collect::<Result<Vec<_>, _>>()?
                            .join(", "),
                    ),
                    Answer::Text(t) => Some(t.clone()),
                };
                if let Some(Ask {
                    kind: AskKind::PermAsk { answer, .. },
                    ..
                }) = self.questions.get_mut(request_id)
                {
                    *answer = Some(text);
                }
                let mine: Vec<(String, usize, Option<Option<String>>)> = self
                    .questions
                    .iter()
                    .filter_map(|(id, a)| match &a.kind {
                        AskKind::PermAsk {
                            call: c,
                            index,
                            answer,
                            ..
                        } if *c == call => Some((id.clone(), *index, answer.clone())),
                        _ => None,
                    })
                    .collect();
                if mine.iter().all(|(_, _, a)| a.is_some()) {
                    let answers: serde_json::Map<String, Value> = mine
                        .iter()
                        .filter_map(|(_, i, a)| Some((i.to_string(), json!(a.clone()??))))
                        .collect();
                    let reply = if answers.is_empty() {
                        perm_reply(&rpc_id, json!({"outcome": "cancelled"}))
                    } else {
                        json!({"jsonrpc": "2.0", "id": rpc_id, "result": {
                            "outcome": {"outcome": "selected", "optionId": allow},
                            "answers": answers,
                        }})
                    };
                    out.line(&reply);
                    for (id, ..) in mine {
                        self.questions.remove(&id);
                        self.off.item_close(&id);
                    }
                }
            }
            AskKind::Tool { call, .. } => {
                let call = call.clone();
                let text = match answer {
                    Answer::Cancel => None,
                    Answer::Option(i) => Some(pick(*i)?),
                    Answer::Options(v) => Some(
                        v.iter()
                            .map(|i| pick(*i))
                            .collect::<Result<Vec<_>, _>>()?
                            .join(", "),
                    ),
                    Answer::Text(t) => Some(t.clone()),
                };
                if let Some(Ask {
                    kind: AskKind::Tool { answer, .. },
                    ..
                }) = self.questions.get_mut(request_id)
                {
                    *answer = Some(text);
                }
                if let Some(reply) = self.tool_answer(&call) {
                    for id in self.call_questions(&call) {
                        self.questions.remove(&id);
                        self.off.item_close(&id);
                    }
                    if let Some(reply) = reply {
                        self.prompt(&reply, PromptHow::Queue, out)?;
                    }
                }
            }
        }
        self.later.push(AgentEvent::QuestionResolved {
            request_id: request_id.to_owned(),
        });
        self.given
            .insert(request_id.to_owned(), (offset, answer.clone()));
        Ok(())
    }
}
