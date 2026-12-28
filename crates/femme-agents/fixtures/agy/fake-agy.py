#!/usr/bin/python3 -I
"""A fake `agy acp` (Antigravity's Agent Client Protocol server) for FEMME's daemon tests.

Put it on PATH as `agy`; it ignores its arguments (FEMME runs `agy acp
--dangerously-skip-permissions`). It speaks newline-delimited JSON-RPC 2.0 on stdio in the shapes
the real agy 1.5.20 printed in `fixtures/agy/*.jsonl` (see the "Antigravity" section of NOTES.md),
without a model and without network. Stdlib only.

Requests it serves:
  initialize            -> protocolVersion 1, capabilities, agentInfo {name, version "fake"}
  session/new           -> a fresh uuid, the models list (current gemini-4-hydrogen-high), the
                           modes, then available_commands_update and usage_update notifications
  session/resume        -> a known session: its result, nothing replayed. Unknown: error -32603
                           "Failed to read session <id>; retry, or load it with session/load"
  session/load          -> a known session: its history replayed as session/update notifications
                           (user_message_chunk, agent_message_chunk), then the result. Unknown:
                           error -32002 "Session not found: <id>"
  session/fork          -> a copy of session `sessionId` under a fresh uuid, answered like
                           session/new (the real agy 1.5.29 copies a session of its store from
                           any process; this fake takes every id for one). An id that starts with
                           "missing": error -32602 "session not found: <id>"
  session/set_model     -> {} and a config_option_update; an id not in the list: error -32602
                           "Unknown model ID: <id>"
  session/set_mode      -> {} and a current_mode_update
  session/prompt        -> see the prompts below; ends with {stopReason, usage}
  anything else         -> error -32601 "Method not found: <method>" (this answers FEMME's turn
                           marker `_femme/mark`, as the real agy does)
Notifications: session/cancel ends the running prompt with stopReason "cancelled".

Known sessions: the ones this process made, the ids in FAKE_AGY_SESSIONS (comma separated) and
11111111-2222-4333-8444-555555555555. FAKE_AGY_HISTORY is a JSON list of [role, text] pairs
(role "user" or "agent") that session/load replays; default: the user said "Remember the word
banana." and the agent "ok".

Prompts (the whole text, trimmed, lowercase, decides):
  tool    a run_command tool call (`echo hi`: tool_call in_progress, tool_call_update completed
          with the output), then the reply "done"
  slow    a run_command tool call (`sleep 30`) that runs until session/cancel arrives (or 30 s):
          the call fails and the prompt ends "cancelled"
  deaf    shows nothing for 20 s, and hears no session/cancel in the first 0.3 s (the real agy 1.6.4
          loses one that comes right behind the prompt)
  ask     an ask_question tool call (Red or Blue?) left pending, the question printed as agent
          text, stopReason end_turn; the next prompt completes that call (in_progress, completed)
          and is answered "echo: <text>" like any other
  think   an agent_thought_chunk, then the reply "echo: think"
  whose   the reply "fork of <session id>" in a session made by session/fork, else "no fork"
  perm    a session/request_permission request (Allow/Deny) for a run_command call, as agy asks
          without --dangerously-skip-permissions; allowed: the call completes and the reply is
          "allowed"; denied or cancelled: the call fails and the reply is "denied"
  fail    the prompt fails: JSON-RPC error -32603 "fake agy: the model call failed" (a shape
          FEMME has to handle; not seen from the real agy)
  else    the reply "echo: <prompt text>" in two agent_message_chunks
The first prompt of a session also sends a session_info_update (a title), as agy does.
"""
import json
import os
import sys
import threading
import time
import uuid

DEFAULT_SID = "11111111-2222-4333-8444-555555555555"
MODELS = [
    ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)"),
    ("gemini-4-hydrogen-low", "Gemini 4 Hydrogen (Low)"),
    ("gemini-3.8-flash-high", "Gemini 3.8 Flash (High)"),
    ("gemini-3.8-flash-medium", "Gemini 3.8 Flash (Medium)"),
    ("gemini-3.8-flash-low", "Gemini 3.8 Flash (Low)"),
    ("claude-sonnet-4-6", "Claude Sonnet 4.6 (Thinking)"),
]
MODES = [
    {"id": "default", "name": "Default", "description": "Ask before edits and commands, per your permission settings."},
    {"id": "accept-edits", "name": "Accept edits", "description": "Approve file edits in the workspace without asking."},
    {"id": "plan", "name": "Plan", "description": "Plan carefully before executing a task."},
]
COMMANDS = [
    {"name": "goal", "description": "Run until the specified goal is completely finished."},
    {"name": "compact", "description": "Compact the conversation now (summarize history to free up the context window)."},
    {"name": "plan", "description": "Plan carefully before executing a task."},
]

OUT = threading.Lock()
sessions = {DEFAULT_SID} | {s.strip() for s in os.environ.get("FAKE_AGY_SESSIONS", "").split(",") if s.strip()}
titled = set()
used = [0]
cancel = threading.Event()
running = [None]  # the prompt thread
asks = {}  # session id -> pending ask_question call id
forks = {}  # session id -> the session it was forked from
replies = {}  # our request id -> response
replied = threading.Condition()
next_req = [0]


def write(obj):
    with OUT:
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()


def result(rid, res):
    write({"jsonrpc": "2.0", "result": res, "id": rid})


def error(rid, code, msg):
    write({"jsonrpc": "2.0", "error": {"code": code, "message": msg}, "id": rid})


def update(sid, u):
    write({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})


def history():
    raw = os.environ.get("FAKE_AGY_HISTORY")
    if raw:
        try:
            return [(r, t) for r, t in json.loads(raw)]
        except Exception:
            pass
    return [("user", "Remember the word banana."), ("agent", "ok")]


def session_result(sid):
    return {
        "sessionId": sid,
        "models": {
            "availableModels": [{"modelId": m, "name": n} for m, n in MODELS],
            "currentModelId": MODELS[0][0],
        },
        "modes": {"currentModeId": "default", "availableModes": MODES},
    }


def chunk(sid, kind, text):
    update(sid, {"sessionUpdate": kind, "content": {"type": "text", "text": text}})


def tool(sid, call, name, args, status, kind="execute", title=None, output=None):
    u = {
        "sessionUpdate": "tool_call_update" if call in SEEN else "tool_call",
        "toolCallId": call,
        "name": name,
        "args": args,
        "status": status,
        "kind": kind,
        "title": title or name,
        "rawInput": args,
    }
    if output is not None:
        u["rawOutput"] = {"output": output}
        u["content"] = [{"type": "content", "content": {"type": "text", "text": output}}]
    SEEN.add(call)
    update(sid, u)


SEEN = set()  # tool call ids already announced with a `tool_call`


def call_id():
    return "call_%d" % (uuid.uuid4().int % 10**19)


def usage_end(rid, stop, inp=9300, out=12):
    used[0] += inp + out
    result(
        rid,
        {
            "stopReason": stop,
            "usage": {
                "inputTokens": inp,
                "outputTokens": out,
                "cachedReadTokens": 0,
                "cachedWriteTokens": 0,
                "thoughtTokens": 0,
                "totalTokens": inp + out,
            },
        },
    )


def ask_client(method, params):
    """Send a request to the client and wait for its response (or a cancel)."""
    with replied:
        next_req[0] += 1
        rid = str(next_req[0])
    write({"jsonrpc": "2.0", "method": method, "params": params, "id": rid})
    with replied:
        while rid not in replies and not cancel.is_set():
            replied.wait(0.2)
        return replies.pop(rid, None)


def run_prompt(rid, sid, text):
    # the real agy answers FEMME's turn marker long before the model's first word: keep that order
    time.sleep(0.05)
    t = text.strip().lower()
    if sid not in titled:
        titled.add(sid)
        update(sid, {"sessionUpdate": "session_info_update", "title": "Fake " + (text[:30] or "chat")})
    # the answer to an open ask_question completes it first
    call = asks.pop(sid, None)
    if call:
        args = {"questions": [{"is_multi_select": False, "options": ["Red", "Blue"], "question": "Do you prefer red or blue?"}]}
        for st in ("in_progress", "completed"):
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": call, "name": "ask_question", "args": args,
                         "status": st, "kind": "other", "title": "Run ask_question", "rawInput": args})
    if t == "fail":
        return error(rid, -32603, "fake agy: the model call failed")
    if t == "tool":
        c = call_id()
        args = {"CommandLine": "echo hi", "WaitMsBeforeAsync": 5000, "toolSummary": "Run echo hi"}
        tool(sid, c, "run_command", args, "in_progress", title="echo hi")
        tool(sid, c, "run_command", args, "completed", title="echo hi",
             output="Command exited with code 0.\n\nCommand output:\nhi\r\n")
        chunk(sid, "agent_message_chunk", "done")
    elif t == "slow":
        c = call_id()
        args = {"CommandLine": "sleep 30", "WaitMsBeforeAsync": 10000, "toolSummary": "Run sleep 30"}
        tool(sid, c, "run_command", args, "in_progress", title="sleep 30")
        cancel.wait(30)
        if cancel.is_set():
            tool(sid, c, "run_command", args, "failed", title="sleep 30", output="")
            update(sid, {"sessionUpdate": "usage_update", "used": used[0], "size": 1048576})
            return usage_end(rid, "cancelled")
        tool(sid, c, "run_command", args, "completed", title="sleep 30", output="Command exited with code 0.\n")
        chunk(sid, "agent_message_chunk", "done")
    elif t == "deaf":
        time.sleep(0.3)
        cancel.clear()
        if cancel.wait(20):
            return usage_end(rid, "cancelled")
        chunk(sid, "agent_message_chunk", "done")
    elif t == "ask":
        c = call_id()
        args = {"questions": [{"is_multi_select": False, "options": ["Red", "Blue"], "question": "Do you prefer red or blue?"}]}
        update(sid, {"sessionUpdate": "tool_call", "toolCallId": c, "name": "ask_question", "args": args,
                     "status": "in_progress", "kind": "other", "title": "Run ask_question", "rawInput": args})
        update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": c, "name": "ask_question", "args": args,
                     "status": "pending", "kind": "other", "title": "Run ask_question", "rawInput": args})
        chunk(sid, "agent_message_chunk", "\nDo you prefer red or blue?\n- [1] Red\n- [2] Blue\n")
        asks[sid] = c
    elif t == "think":
        chunk(sid, "agent_thought_chunk", "Thinking about it.\n\n")
        chunk(sid, "agent_message_chunk", "echo: think")
    elif t == "whose":
        chunk(sid, "agent_message_chunk", "fork of %s" % forks[sid] if sid in forks else "no fork")
    elif t == "perm":
        c = call_id()
        args = {"CommandLine": "echo hi", "WaitMsBeforeAsync": 5000, "toolSummary": "Run echo hi"}
        tool(sid, c, "run_command", args, "in_progress", title="echo hi")
        tool(sid, c, "run_command", args, "pending", title="echo hi")
        tc = {"sessionUpdate": "tool_call", "toolCallId": c, "name": "run_command", "args": args, "status": "pending",
              "kind": "execute", "title": "echo hi", "rawInput": args}
        r = ask_client("session/request_permission", {
            "sessionId": sid, "toolCall": tc,
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]})
        outcome = ((r or {}).get("result") or {}).get("outcome") or {}
        if cancel.is_set():
            tool(sid, c, "run_command", args, "failed", title="echo hi", output="")
            return usage_end(rid, "cancelled")
        if outcome.get("outcome") == "selected" and outcome.get("optionId") == "allow":
            tool(sid, c, "run_command", args, "completed", title="echo hi", output="Command output:\nhi\r\n")
            chunk(sid, "agent_message_chunk", "allowed")
        else:
            tool(sid, c, "run_command", args, "failed", title="echo hi", output="")
            chunk(sid, "agent_message_chunk", "denied")
    else:
        chunk(sid, "agent_message_chunk", "echo: ")
        chunk(sid, "agent_message_chunk", text)
    if cancel.is_set():
        return usage_end(rid, "cancelled")
    update(sid, {"sessionUpdate": "usage_update", "used": used[0] + 9312, "size": 1048576})
    usage_end(rid, "end_turn")


def prompt_thread(rid, sid, text):
    try:
        run_prompt(rid, sid, text)
    except Exception as e:  # never leave the client waiting
        error(rid, -32603, "fake agy crashed: %s" % e)
    finally:
        running[0] = None


def handle(v):
    method = v.get("method")
    rid = v.get("id")
    p = v.get("params") or {}
    if method is None:
        if rid is not None:  # a response to our request
            with replied:
                replies[str(rid)] = v
                replied.notify_all()
        return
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
                "promptCapabilities": {"image": True, "audio": False, "embeddedContext": True},
                "sessionCapabilities": {"resume": {}, "close": {}, "load": {}, "list": {}, "fork": {}},
            },
            "agentInfo": {"name": "Antigravity ACP Server", "version": "fake"},
            "authMethods": [],
        })
    elif method == "session/new":
        sid = str(uuid.uuid4())
        sessions.add(sid)
        result(rid, session_result(sid))
        update(sid, {"sessionUpdate": "available_commands_update", "availableCommands": COMMANDS})
        update(sid, {"sessionUpdate": "usage_update", "used": 0, "size": 1048576})
    elif method == "session/fork":
        if str(sid).startswith("missing"):
            return error(rid, -32602, "session not found: %s" % sid)
        new = str(uuid.uuid4())
        sessions.add(new)
        forks[new] = sid
        result(rid, session_result(new))
    elif method == "session/resume":
        if sid not in sessions:
            return error(rid, -32603, "Failed to read session %s; retry, or load it with session/load" % sid)
        result(rid, session_result(sid))
        update(sid, {"sessionUpdate": "session_info_update", "title": "Fake resumed chat"})
    elif method == "session/load":
        if sid not in sessions:
            return error(rid, -32002, "Session not found: %s" % sid)
        for role, text in history():
            chunk(sid, "user_message_chunk" if role == "user" else "agent_message_chunk", text)
        result(rid, session_result(sid))
        update(sid, {"sessionUpdate": "usage_update", "used": 9545, "size": 1048576})
    elif method == "session/set_model":
        m = p.get("modelId")
        if m not in [x for x, _ in MODELS]:
            return error(rid, -32602, "Unknown model ID: %s" % m)
        result(rid, {})
        update(sid, {"sessionUpdate": "config_option_update", "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": m.rsplit("-", 1)[0]}]})
    elif method == "session/set_mode":
        result(rid, {})
        update(sid, {"sessionUpdate": "current_mode_update", "currentModeId": p.get("modeId")})
    elif method == "session/prompt":
        if sid not in sessions:
            return error(rid, -32602, "Session not found: %s" % sid)
        if running[0] is not None:
            return error(rid, -32603, "fake agy: a prompt is already running")
        text = "".join(b.get("text", "") for b in p.get("prompt") or [] if b.get("type") == "text")
        cancel.clear()
        th = threading.Thread(target=prompt_thread, args=(rid, sid, text), daemon=True)
        running[0] = th
        th.start()
    else:
        error(rid, -32601, "Method not found: %s" % method)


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
    # stdin closed: let a running prompt finish its line, then exit like agy
    th = running[0]
    if th is not None:
        cancel.set()
        th.join(2)
    time.sleep(0.05)


if __name__ == "__main__":
    main()
