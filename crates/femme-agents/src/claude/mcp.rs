//! Claude's MCP servers: which ones it has (`system/init.mcp_servers`, the `mcp_status` control
//! request), connecting to one again (`mcp_reconnect`), and noticing that one the chat wanted needs
//! sign-in. `claude -p` has no `/mcp` panel and cannot run a sign-in, so a lapsed connector only
//! shows as failed tool calls, or as Claude saying it cannot use it; the notice row made here is
//! where a client offers the sign-in.
//!
//! Checked on 2.1.337: `mcp_status` answers `{mcpServers: [{name, status, source, config, ..}]}`
//! (also before the first turn), `mcp_reconnect` answers `success`, or the error
//! `Server status: needs-auth` / `Server not found: <name>`.

use femme_proto::state::{ItemKind, ItemStatus, McpServer};
use serde_json::{json, Value};

use super::{done, ClaudeDriver};
use crate::items::{body, Event};
use crate::{AgentEvent, Error, Out};

/// The status of a server that waits for a sign-in.
const NEEDS_AUTH: &str = "needs-auth";

/// One of our MCP control requests the CLI has not answered.
#[derive(Debug)]
pub(super) enum Ask {
    /// `mcp_status`, and whose question it is ([`AgentEvent::McpServers::asked`]).
    Status(Option<String>),
    /// `mcp_reconnect` of this server: the status is asked once it is answered.
    Reconnect(String),
}

/// What a tool result says when its server's sign-in lapsed, after `MCP server "<name>" `.
const LAPSED: [&str; 3] = [
    "needs you to sign in again",
    "requires re-authorization",
    "needs additional permissions",
];

/// Words of a reply that says a server needs sign-in, lower case.
const SIGN_IN_WORDS: [&str; 8] = [
    "sign in",
    "sign-in",
    "signed in",
    "authenticat",
    "authoriz",
    "re-auth",
    "log in",
    "login",
];

/// The server a tool result says needs sign-in:
/// `MCP server "claude.ai Google Drive" needs you to sign in again (run /mcp to re-authenticate)`.
pub(super) fn lapsed(output: &str) -> Option<&str> {
    let (name, rest) = output.split_once("MCP server \"")?.1.split_once('"')?;
    let rest = rest.trim_start();
    LAPSED.iter().any(|p| rest.starts_with(p)).then_some(name)
}

/// Whether `line` holds `name` as a word of its own.
fn names(line: &str, name: &str) -> bool {
    let b = line.as_bytes();
    let edge = |c: Option<&u8>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
    line.match_indices(name)
        .any(|(i, _)| edge(i.checked_sub(1).and_then(|j| b.get(j))) && edge(b.get(i + name.len())))
}

/// The rows of `init.mcp_servers` or `mcp_status`'s `mcpServers`: name and status only (a row's
/// `config` can hold keys).
fn rows(list: &Value) -> Vec<McpServer> {
    let rows = list.as_array().into_iter().flatten();
    rows.filter_map(|s| {
        Some(McpServer {
            name: s["name"].as_str()?.to_owned(),
            status: s["status"].as_str().unwrap_or("").to_owned(),
            wanted: false,
        })
    })
    .collect()
}

/// The row that says `server` needs sign-in.
fn notice(id: String, server: &str) -> AgentEvent {
    done(
        id,
        ItemKind::Event,
        ItemStatus::Completed,
        body(&Event {
            text: format!("{server} needs sign-in"),
            sign_in: Some(server.to_owned()),
            ..Event::default()
        }),
    )
}

impl ClaudeDriver {
    /// [`crate::Driver::mcp`].
    pub(super) fn mcp_ask(&mut self, reconnect: Option<&str>, out: &mut Out) -> Result<(), Error> {
        self.can_ask()?;
        match reconnect {
            Some(server) => {
                let rid = self.control(
                    "mcp",
                    json!({"subtype":"mcp_reconnect","serverName":server}),
                    out,
                );
                self.mcp_asks.insert(rid, Ask::Reconnect(server.to_owned()));
            }
            None => self.mcp_status(Some(String::new()), out),
        }
        Ok(())
    }

    /// Writes `mcp_status`; `asked` as in [`AgentEvent::McpServers`].
    fn mcp_status(&mut self, asked: Option<String>, out: &mut Out) {
        let rid = self.control("mcp", json!({"subtype":"mcp_status"}), out);
        self.mcp_asks.insert(rid, Ask::Status(asked));
    }

    /// The `mcp_status` a line asked for (a reconnect was answered, a reply named a server), once
    /// the line is done. Called after every stdout line.
    pub(super) fn mcp_step(&mut self, out: &mut Out) {
        if let Some(asked) = self.mcp_next.take() {
            self.mcp_status(asked, out);
        }
    }

    /// The list as the CLI just gave it: kept, a server that connected may be noticed again, and
    /// each row says whether the chat wanted it.
    fn mcp_set(&mut self, servers: &mut [McpServer]) {
        self.mcp = servers
            .iter()
            .map(|s| (s.name.clone(), s.status.clone()))
            .collect();
        self.mcp_noticed
            .retain(|n| self.mcp.get(n).is_some_and(|s| s != "connected"));
        for s in servers {
            s.wanted = self.mcp_noticed.contains(&s.name);
        }
    }

    /// `init` lists the servers (`mcp_servers`), when there are any.
    pub(super) fn mcp_init(&mut self, v: &Value, ev: &mut Vec<AgentEvent>) {
        let mut servers = rows(&v["mcp_servers"]);
        if !servers.is_empty() {
            self.mcp_set(&mut servers);
            ev.push(AgentEvent::McpServers {
                servers,
                asked: None,
            });
        }
    }

    /// The answer to one of our MCP requests, if `rid` is one; whether it was.
    pub(super) fn mcp_answer(
        &mut self,
        rid: &str,
        offset: u64,
        r: &Value,
        ev: &mut Vec<AgentEvent>,
    ) -> bool {
        match self.mcp_asks.remove(rid) {
            None => return false,
            // done or refused (`Server status: needs-auth`): the list says which
            Some(Ask::Reconnect(server)) => self.mcp_next = Some(Some(server)),
            Some(Ask::Status(asked)) => {
                // an error is a CLI older than the request: whoever asked hears of no servers
                let mut servers = rows(&r["response"]["mcpServers"]);
                let said = std::mem::take(&mut self.mcp_said);
                self.mcp_set(&mut servers);
                for s in servers.iter_mut().filter(|s| s.status == NEEDS_AUTH) {
                    if said.contains(&s.name) && self.mcp_noticed.insert(s.name.clone()) {
                        ev.push(notice(format!("mcp:{offset}:{}", s.name), &s.name));
                    }
                    s.wanted = self.mcp_noticed.contains(&s.name);
                }
                if r["subtype"] == "success" || asked.is_some() {
                    ev.push(AgentEvent::McpServers { servers, asked });
                }
            }
        }
        true
    }

    /// A tool result came: when it says its server needs sign-in, the row under it says so, once
    /// per server until it connects again.
    pub(super) fn mcp_result(&mut self, call: &str, output: &str, ev: &mut Vec<AgentEvent>) {
        let Some(server) = lapsed(output) else {
            return;
        };
        self.mcp.insert(server.to_owned(), NEEDS_AUTH.to_owned());
        if self.mcp_noticed.insert(server.to_owned()) {
            ev.push(notice(format!("{call}:mcp"), server));
        }
    }

    /// The main thread's finished replies among `ev`: one that names a server that is not connected
    /// next to a sign-in word has the list asked for, and the answer makes the notice if the server
    /// does need sign-in. With tool search on Claude is only told the server's tools are
    /// unavailable, so no tool result says it.
    // ponytail: a guess from words ("Notion" + "authorize" on one line, the short name as a word,
    // case kept); a reply about something else that reads so gets a notice for a connector that
    // really needs sign-in. Read the CLI's own "requires authentication" reminder if it ever
    // reaches the stream.
    pub(super) fn mcp_hear(&mut self, ev: &[AgentEvent]) {
        if self.mcp.is_empty() || !self.live {
            return;
        }
        for e in ev {
            let AgentEvent::ItemCompleted {
                kind: ItemKind::AssistantMessage,
                body,
                parent: None,
                ..
            } = e
            else {
                continue;
            };
            let text = body["text"].as_str().unwrap_or("");
            for line in text.lines() {
                let low = line.to_lowercase();
                if !SIGN_IN_WORDS.iter().any(|w| low.contains(w)) {
                    continue;
                }
                for (name, _) in self.mcp.iter().filter(|(_, s)| *s != "connected") {
                    let short = name.strip_prefix("claude.ai ").unwrap_or(name);
                    if !self.mcp_noticed.contains(name)
                        && names(line, short)
                        && self.mcp_said.insert(name.clone())
                    {
                        self.mcp_next = Some(None);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Driver, Launch};

    const DRIVE: &str = "claude.ai Google Drive";
    const NOTION: &str = "claude.ai Notion";

    /// A started driver, and what it wrote.
    fn started() -> (ClaudeDriver, Out) {
        let mut d = ClaudeDriver::new();
        let mut out = Out::default();
        d.on_start(&Launch::default(), &mut out);
        line(
            &mut d,
            &mut out,
            json!({"type":"control_response","response":{"subtype":"success","request_id":super::super::INIT_ID,"response":{}}}),
        );
        (d, out)
    }

    fn line(d: &mut ClaudeDriver, out: &mut Out, v: Value) -> Vec<AgentEvent> {
        d.on_line(7, v.to_string().as_bytes(), out)
    }

    /// The last line written to the CLI.
    fn wrote(out: &Out) -> Value {
        let text = String::from_utf8_lossy(&out.stdin);
        serde_json::from_str(text.lines().last().unwrap()).unwrap()
    }

    fn init(servers: Value) -> Value {
        json!({"type":"system","subtype":"init","session_id":"s","model":"claude-fable-5-2","mcp_servers":servers})
    }

    fn server(name: &str, status: &str, wanted: bool) -> McpServer {
        McpServer {
            name: name.into(),
            status: status.into(),
            wanted,
        }
    }

    /// The notice rows among `ev`: `(item id, server)`.
    fn notices(ev: &[AgentEvent]) -> Vec<(String, String)> {
        ev.iter()
            .filter_map(|e| match e {
                AgentEvent::ItemCompleted {
                    id,
                    kind: ItemKind::Event,
                    body,
                    ..
                } => Some((id.clone(), body["sign_in"].as_str()?.to_owned())),
                _ => None,
            })
            .collect()
    }

    fn says(text: &str) -> Value {
        json!({"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":text}]},
            "session_id":"s","parent_tool_use_id":null,"uuid":"a1"})
    }

    fn status_reply(rid: &Value, servers: Value) -> Value {
        json!({"type":"control_response","response":{"subtype":"success","request_id":rid,
            "response":{"mcpServers":servers}}})
    }

    #[test]
    fn init_lists_the_servers_with_their_statuses() {
        let (mut d, mut out) = started();
        let ev = line(
            &mut d,
            &mut out,
            init(json!([
                {"name":DRIVE,"status":"connected","source":"claudeai"},
                {"name":NOTION,"status":"needs-auth","source":"claudeai"},
                {"name":"context7","status":"failed","source":"user","config":{"headers":{"KEY":"secret"}}},
            ])),
        );
        let listed = ev.iter().find_map(|e| match e {
            AgentEvent::McpServers { servers, asked } => Some((servers.clone(), asked.clone())),
            _ => None,
        });
        let want = vec![
            server(DRIVE, "connected", false),
            server(NOTION, "needs-auth", false),
            server("context7", "failed", false),
        ];
        assert_eq!(listed, Some((want, None)));
    }

    #[test]
    fn the_requests_are_as_the_cli_takes_them() {
        let (mut d, mut out) = started();
        d.mcp(None, &mut out).unwrap();
        assert_eq!(wrote(&out)["request"], json!({"subtype":"mcp_status"}));
        d.mcp(Some(DRIVE), &mut out).unwrap();
        assert_eq!(
            wrote(&out)["request"],
            json!({"subtype":"mcp_reconnect","serverName":DRIVE})
        );
        // before the CLI has started nothing is written
        let mut cold = ClaudeDriver::new();
        cold.on_start(&Launch::default(), &mut out);
        assert!(matches!(cold.mcp(None, &mut out), Err(Error::State(_))));
    }

    /// A reconnect is followed by the status, whatever the CLI said to it, and the list answers
    /// the reconnect.
    #[test]
    fn a_reconnect_answers_with_the_list_after_it() {
        let (mut d, mut out) = started();
        d.mcp(Some(NOTION), &mut out).unwrap();
        let rid = wrote(&out)["request_id"].clone();
        let refused = json!({"type":"control_response","response":{"subtype":"error","request_id":rid,
            "error":"Server status: needs-auth"}});
        assert!(line(&mut d, &mut out, refused).is_empty());
        let ask = wrote(&out);
        assert_eq!(ask["request"], json!({"subtype":"mcp_status"}));
        let ev = line(
            &mut d,
            &mut out,
            status_reply(
                &ask["request_id"],
                json!([{"name":NOTION,"status":"needs-auth"}]),
            ),
        );
        assert_eq!(
            ev,
            [AgentEvent::McpServers {
                servers: vec![server(NOTION, "needs-auth", false)],
                asked: Some(NOTION.into()),
            }]
        );
    }

    #[test]
    fn a_tool_result_that_says_sign_in_again_marks_its_server() {
        let (mut d, mut out) = started();
        let call = json!({"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[
            {"type":"tool_use","id":"toolu_1","name":"mcp__claude_ai_Google_Drive__search_files","input":{}}]},
            "session_id":"s","parent_tool_use_id":null,"uuid":"a1"});
        line(&mut d, &mut out, call);
        let failed = |id: &str| {
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"is_error":true,
            "content":"MCP server \"claude.ai Google Drive\" needs you to sign in again (run /mcp to re-authenticate)"}]},
            "session_id":"s","parent_tool_use_id":null,"uuid":"u1"})
        };
        let ev = line(&mut d, &mut out, failed("toolu_1"));
        assert_eq!(notices(&ev), [("toolu_1:mcp".to_owned(), DRIVE.to_owned())]);
        // the row comes after the result it explains
        assert!(
            matches!(&ev[ev.len() - 2], AgentEvent::ItemCompleted { id, .. } if id == "toolu_1:result")
        );
        // the next failed call of the same server says nothing new
        assert!(notices(&line(&mut d, &mut out, failed("toolu_2"))).is_empty());
        // and the list says the chat wanted it
        d.mcp(None, &mut out).unwrap();
        let rid = wrote(&out)["request_id"].clone();
        let ev = line(
            &mut d,
            &mut out,
            status_reply(&rid, json!([{"name":DRIVE,"status":"needs-auth"}])),
        );
        assert_eq!(
            ev,
            [AgentEvent::McpServers {
                servers: vec![server(DRIVE, "needs-auth", true)],
                asked: Some(String::new()),
            }]
        );
    }

    #[test]
    fn the_other_lapsed_wordings_name_the_server_too() {
        assert_eq!(
            lapsed("MCP server \"x\" requires re-authorization (token expired)"),
            Some("x")
        );
        assert_eq!(
            lapsed("Error: MCP server \"a b\" needs additional permissions"),
            Some("a b")
        );
        assert_eq!(lapsed("MCP server \"x\" is not connected"), None);
        assert_eq!(lapsed("no such file"), None);
    }

    /// With tool search on there is no tool result: Claude's own words have the list read, and
    /// only a server that does need sign-in gets the row.
    #[test]
    fn a_reply_that_says_a_server_needs_sign_in_is_checked_against_the_list() {
        let (mut d, mut out) = started();
        line(
            &mut d,
            &mut out,
            init(json!([
                {"name":DRIVE,"status":"connected"},
                {"name":NOTION,"status":"needs-auth"},
                {"name":"claude.ai Box","status":"needs-auth"},
                {"name":"claude.ai Slack","status":"pending"},
            ])),
        );
        let before = out.stdin.len();
        line(
            &mut d,
            &mut out,
            says("Here is the checkbox for the login form.\nSlack looks fine."),
        );
        assert_eq!(out.stdin.len(), before, "no server named: nothing is asked");
        line(
            &mut d,
            &mut out,
            says("The Notion connector needs sign-in, and Slack needs you to authorize it too."),
        );
        let ask = wrote(&out);
        assert_eq!(ask["request"], json!({"subtype":"mcp_status"}));
        let ev = line(
            &mut d,
            &mut out,
            status_reply(
                &ask["request_id"],
                json!([
                    {"name":DRIVE,"status":"connected"},
                    {"name":NOTION,"status":"needs-auth"},
                    {"name":"claude.ai Box","status":"needs-auth"},
                    {"name":"claude.ai Slack","status":"connected"},
                ]),
            ),
        );
        // Slack connected meanwhile, Box was never named: only Notion
        assert_eq!(
            notices(&ev),
            [(format!("mcp:7:{NOTION}"), NOTION.to_owned())]
        );
        let listed = ev.iter().find_map(|e| match e {
            AgentEvent::McpServers { servers, asked } => Some((servers.clone(), asked.clone())),
            _ => None,
        });
        let (servers, asked) = listed.unwrap();
        assert_eq!(asked, None);
        assert_eq!(servers[1], server(NOTION, "needs-auth", true));
        assert_eq!(servers[2], server("claude.ai Box", "needs-auth", false));
        // said again: the row is there already
        let before = out.stdin.len();
        line(&mut d, &mut out, says("Notion still needs sign-in."));
        assert_eq!(out.stdin.len(), before);
    }

    /// A chat whose calls all succeed, with connectors nobody connected: no row.
    #[test]
    fn a_turn_that_wants_no_lapsed_server_makes_no_notice() {
        let (mut d, mut out) = started();
        let mut ev = line(
            &mut d,
            &mut out,
            init(
                json!([{"name":DRIVE,"status":"connected"},{"name":NOTION,"status":"needs-auth"}]),
            ),
        );
        let before = out.stdin.len();
        ev.extend(line(
            &mut d,
            &mut out,
            says("Found 3 files in Google Drive."),
        ));
        let ok = json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_9",
            "content":"3 files"}]},"session_id":"s","parent_tool_use_id":null,"uuid":"u1"});
        ev.extend(line(&mut d, &mut out, ok));
        assert!(notices(&ev).is_empty());
        assert_eq!(out.stdin.len(), before);
    }
}
