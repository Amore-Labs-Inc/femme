#!/usr/bin/python3 -I
"""A fake `opencode acp` (opencode's Agent Client Protocol server) for FEMME's tests.

Put it on PATH as `opencode`; it ignores its arguments (FEMME runs `opencode acp`). It speaks
newline-delimited JSON-RPC 2.0 on stdio in the shapes the real opencode 2.5.1 printed in
`fixtures/opencode/*.jsonl` (see the "Opencode" section of NOTES.md), without a model and without
network. Stdlib only.

Requests it serves:
  initialize                 -> protocolVersion 1, capabilities, agentInfo {name "OpenCode",
                                version "fake"}
  session/new                -> a fresh `ses_...` id and configOptions (model, effort, mode; the
                                model is opencode/muse-ember-1.1-free), then an
                                available_commands_update
  session/resume             -> a known session: {configOptions} (no sessionId, as opencode),
                                nothing replayed. Unknown: error -32602 "Invalid params: session
                                not found: <id>"
  session/load               -> a known session: its history as user_message_chunk /
                                agent_message_chunk notifications, then {configOptions}. Unknown:
                                the same error as resume
  session/set_config_option  -> {configOptions} with the new value, and a config_option_update;
                                a model or value not listed: error -32602 "Invalid params: model
                                not found: <id>" / "... invalid value"
  session/prompt             -> see the prompts below; ends with {stopReason, usage}. A second
                                prompt while one runs: error -32603 "Internal error: Session
                                already has an active ACP prompt: <id>" (as opencode)
  anything else              -> error -32601 "\"Method not found\": <method>" (this answers FEMME's
                                turn marker `_femme/mark`, as the real opencode does)
Notifications: session/cancel ends the running prompt with stopReason "cancelled".

Known sessions: the ones this process made, the ids in FAKE_OPENCODE_SESSIONS (comma separated)
and ses_fake0000000000000000000000. Each keeps its own model, effort and mode in this process.

Prompts (the whole text, trimmed, lowercase, decides):
  tool    a shell tool call (`echo hi`: tool_call pending, tool_call_update in_progress, then
          completed with the output), then the reply "done"
  slow    a shell tool call (`sleep 30`) that runs until session/cancel arrives (or 30 s): the
          call fails and the prompt ends "cancelled"
  think   an agent_thought_chunk, then the reply "echo: think"
  model   the reply "model: <the session's model> effort: <its effort>"
  fail    the prompt fails: JSON-RPC error -32603 "fake opencode: the model call failed"
  else    the reply "echo: <prompt text>" in two agent_message_chunks
"""
import json
import os
import sys
import threading
import time
import uuid

DEFAULT_SID = "ses_fake0000000000000000000000"
MODELS = [
    ("opencode/muse-ember-1.1-free", "OpenCode / Muse Ember 1.1 Free"),
    ("opencode/subq-savant-1.4-free", "OpenCode / SubQ Savant 1.4 Free"),
    ("subq/subq-savant-1.4", "SubQ / SubQ Savant 1.4"),
    ("opencode/deepseek-v4.1-flash-free", "OpenCode / DeepSeek V4.1 Flash Free"),
]
EFFORTS = ["minimal", "low", "medium", "high", "xhigh", "max", "default"]
MODES = ["build", "plan"]
COMMANDS = [
    {"name": "init", "description": "guided AGENTS.md setup"},
    {"name": "compact", "description": "Compact the session"},
]

OUT = threading.Lock()
sessions = {}  # id -> {"model", "effort", "mode"}
cancel = threading.Event()
running = [None]  # the prompt thread


def fresh():
    return {"model": MODELS[0][0], "effort": "default", "mode": "build"}


for s in [DEFAULT_SID] + [s.strip() for s in os.environ.get("FAKE_OPENCODE_SESSIONS", "").split(",")]:
    if s:
        sessions[s] = fresh()


def write(obj):
    with OUT:
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()


def result(rid, res):
    write({"jsonrpc": "2.0", "id": rid, "result": res})


def error(rid, code, msg, data=None):
    e = {"code": code, "message": msg}
    if data is not None:
        e["data"] = data
    write({"jsonrpc": "2.0", "id": rid, "error": e})


def update(sid, u):
    write({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})


def options(sid):
    s = sessions[sid]
    return [
        {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": s["model"],
         "options": [{"value": v, "name": n} for v, n in MODELS]},
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
         "currentValue": s["effort"], "options": [{"value": v, "name": v} for v in EFFORTS]},
        {"id": "mode", "name": "Session Mode", "category": "mode", "type": "select", "currentValue": s["mode"],
         "options": [{"value": v, "name": v} for v in MODES]},
    ]


def chunk(sid, kind, text):
    update(sid, {"sessionUpdate": kind, "messageId": "msg_fake", "content": {"type": "text", "text": text}})


def shell(sid, call, command, status, output=None, first=False):
    u = {
        "sessionUpdate": "tool_call" if first else "tool_call_update",
        "toolCallId": call,
        "status": status,
        "kind": "execute",
        "title": "shell" if first else command,
        "locations": [],
        "rawInput": {} if first else {"command": command},
    }
    if first:
        u["name"] = "shell"
    if output is not None:
        u["content"] = [{"type": "content", "content": {"type": "text", "text": output}}]
        u["rawOutput"] = {"metadata": {"status": status, "truncated": False}}
    update(sid, u)


def end(rid, sid, stop):
    update(sid, {"sessionUpdate": "usage_update", "used": 12970, "size": 4194304,
                 "cost": {"amount": 0, "currency": "USD"}})
    running[0] = None  # before the answer: a client may send its next prompt at once
    result(rid, {"stopReason": stop, "usage": {"inputTokens": 11815, "outputTokens": 3, "totalTokens": 12970,
                                               "cachedReadTokens": 1152}, "_meta": {}})


def run_prompt(rid, sid, text):
    # the real opencode answers FEMME's turn marker before the model's first word: keep that order
    time.sleep(0.05)
    t = text.strip().lower()
    update(sid, {"sessionUpdate": "config_option_update", "configOptions": options(sid)})
    if t == "fail":
        running[0] = None
        return error(rid, -32603, "fake opencode: the model call failed")
    call = "call_%s" % uuid.uuid4().hex[:24]
    if t == "tool":
        shell(sid, call, "echo hi", "pending", first=True)
        shell(sid, call, "echo hi", "in_progress")
        shell(sid, call, "echo hi", "completed", output="hi\n")
        chunk(sid, "agent_message_chunk", "done")
    elif t == "slow":
        shell(sid, call, "sleep 30", "pending", first=True)
        shell(sid, call, "sleep 30", "in_progress")
        cancel.wait(30)
        if cancel.is_set():
            shell(sid, call, "sleep 30", "failed", output="Command interrupted by the user.")
            return end(rid, sid, "cancelled")
        shell(sid, call, "sleep 30", "completed", output="")
        chunk(sid, "agent_message_chunk", "done")
    elif t == "think":
        chunk(sid, "agent_thought_chunk", "Thinking about it.")
        chunk(sid, "agent_message_chunk", "echo: think")
    elif t == "model":
        s = sessions[sid]
        chunk(sid, "agent_message_chunk", "model: %s effort: %s" % (s["model"], s["effort"]))
    else:
        chunk(sid, "agent_message_chunk", "echo: ")
        chunk(sid, "agent_message_chunk", text)
    end(rid, sid, "cancelled" if cancel.is_set() else "end_turn")


def prompt_thread(rid, sid, text):
    try:
        run_prompt(rid, sid, text)
    except Exception as e:  # never leave the client waiting
        running[0] = None
        error(rid, -32603, "fake opencode crashed: %s" % e)


def not_found(rid, sid):
    error(rid, -32602, "Invalid params: session not found: %s" % sid, {"sessionId": sid})


def handle(v):
    method = v.get("method")
    rid = v.get("id")
    p = v.get("params") or {}
    if method is None:
        return  # a response: this fake asks the client nothing
    if rid is None:  # notification
        if method == "session/cancel":
            cancel.set()
        return
    sid = p.get("sessionId")
    if method == "initialize":
        result(rid, {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": True,
                "promptCapabilities": {"embeddedContext": True, "image": True},
                "sessionCapabilities": {"close": {}, "fork": {}, "list": {}, "resume": {}},
            },
            "authMethods": [],
            "_meta": {"steering": {"supported": True}},
            "agentInfo": {"name": "OpenCode", "version": "fake"},
        })
    elif method == "session/new":
        sid = "ses_" + uuid.uuid4().hex[:26]
        sessions[sid] = fresh()
        result(rid, {"sessionId": sid, "configOptions": options(sid)})
        update(sid, {"sessionUpdate": "available_commands_update", "availableCommands": COMMANDS})
    elif method in ("session/resume", "session/load"):
        if sid not in sessions:
            return not_found(rid, sid)
        if method == "session/load":
            chunk(sid, "user_message_chunk", "Remember the word banana.")
            chunk(sid, "agent_message_chunk", "ok")
        result(rid, {"configOptions": options(sid)})
        update(sid, {"sessionUpdate": "available_commands_update", "availableCommands": COMMANDS})
    elif method == "session/set_config_option":
        if sid not in sessions:
            return not_found(rid, sid)
        cid, value = p.get("configId"), p.get("value")
        allowed = {"model": [m for m, _ in MODELS], "effort": EFFORTS, "mode": MODES}.get(cid)
        if allowed is None:
            return error(rid, -32602, "Invalid params: unknown config option: %s" % cid)
        if value not in allowed:
            if cid == "model":
                return error(rid, -32602, "Invalid params: model not found: %s" % value, {"modelId": value})
            return error(rid, -32602, "Invalid params: invalid value %s for %s" % (value, cid))
        sessions[sid][cid] = value
        result(rid, {"configOptions": options(sid)})
        update(sid, {"sessionUpdate": "config_option_update", "configOptions": options(sid)})
    elif method == "session/prompt":
        if sid not in sessions:
            return not_found(rid, sid)
        if running[0] is not None:
            return error(rid, -32603, "Internal error: Session already has an active ACP prompt: %s" % sid,
                         {"service": "session"})
        text = "".join(b.get("text", "") for b in p.get("prompt") or [] if b.get("type") == "text")
        cancel.clear()
        th = threading.Thread(target=prompt_thread, args=(rid, sid, text), daemon=True)
        running[0] = th
        th.start()
    else:
        error(rid, -32601, "\"Method not found\": %s" % method, {"method": method})


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            v = json.loads(line)
        except Exception:
            write({"jsonrpc": "2.0", "error": {"code": -32700, "message": "Parse error"}, "id": None})
            continue
        handle(v)
    # stdin closed: let a running prompt finish its line, then exit like opencode
    th = running[0]
    if th is not None:
        cancel.set()
        th.join(2)
    time.sleep(0.05)


if __name__ == "__main__":
    main()
