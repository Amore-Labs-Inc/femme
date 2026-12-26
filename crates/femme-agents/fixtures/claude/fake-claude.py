#!/usr/bin/python3 -I
# A `claude` for femmed's tests. Headless (`-p`): speaks the stream-json protocol the real CLI
# speaks (shapes copied from crates/femme-agents/fixtures/claude). TUI (no `-p`): the bash fake
# from tests/session.rs, reporting through the hooks. Prompts it understands, in either mode:
#   ask    asks a question (options a / b) and waits for the answer
#   ask2   headless only: asks two in one request ("Which?" a / b, "Second?" x / y), waits for both
#   slow   50 lines 200 ms apart (an interrupt or a restart can land inside); a user message
#          written while it runs is folded in like the CLI does at a tool boundary: echoed at once
#          with isReplay, "echo: <it>" appended to the stream, both uuids in the one result
#   compact  headless only: a big call (150002 tokens read), the compaction, then 50 lines 200 ms apart
#   bgtask headless only: a Bash call run as a foreground task (`task_started`) for 5 s; a
#          `background_tasks` control request moves it to the background (claude 2.1.319): the
#          result says so, the turn ends, and 1 s later the task's notification starts a turn
#   bgagent  headless only: an Agent call launched in the background (a `local_agent` task that
#          runs `$HOME/claude.agent-secs` seconds, 30 without the file), then "started". As in
#          claude 2.1.358: while an agent runs no `session_state_changed idle` comes; when it ends
#          (by itself: `completed`; by a `stop_task` control request: `stopped`) the list is sent
#          again and a turn nobody asked for reports it. An `interrupt` leaves the agents running
#          when `initialize` said `perTaskStopAffordance`; without it every agent is stopped
#   (a `rewind_conversation` control request answers `rewound` with the named message's text)
#   quit   exits 0 mid-turn        crash   exits 1 with text on stderr
#   refuse  headless only: after 1 s our PreCompact hook refuses the CLI's own compaction, then
#          50 lines 200 ms apart (the daemon interrupts them)
#   stray  headless only: the CLI is on Haiku from here on without saying so; replies "echo: stray"
#   stranded  headless only: as `stray`, and the transcript on disk says a compaction did it
#   /...   a command takes `$HOME/claude.slash-secs` seconds, when that file is there
#   <any>  replies "echo: <any>", with a 100 ms pause mid-turn
#          With `$HOME/claude.notify` there, a turn nobody asked for (a tool call, then 50 lines)
#          starts once after `/effort xhigh`, as when a background task ends
# Every prompt that runs is a line `<model>\t<text>` of `$HOME/claude.ran`.
# Other owner (claude 2.1.341): with `1` in env FAKE_CLAUDE_OTHER_OWNER or in the file
# `$HOME/claude.other-owner` (femmed's holder passes the agent only an allowlist of the daemon's
# environment, so there the file is the switch), every resumed conversation began under another
# account: headless, a `--resume` without `--fork-session` answers the next message with the
# "Nothing was sent" error result and exits, unless CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG=1 or
# `--allow-account-switch` is given. With `strict` it refuses even then (a CLI that ignores both).
import json
import os
import select
import subprocess
import sys
import time
import uuid

FEMMED = "__FEMMED__"
ARGV = sys.argv[1:]


def arg(prefix, default):
    return next((a.split("=", 1)[1] for a in ARGV if a.startswith(prefix)), default)


# a fork (`--resume=<parent> --fork-session --session-id=<copy>`) is the copy, as in the real CLI
FORK = "--fork-session" in ARGV
SID = (None if FORK else arg("--resume=", None)) or arg("--session-id=", "fake-1")
MODEL = arg("--model=", "claude-haiku-5-5")
HOME = os.environ.get("HOME", "/tmp")



def version():
    """The version this `claude` is: `$HOME/claude.version` when a test "installed" one."""
    try:
        with open(os.path.join(HOME, "claude.version")) as f:
            return f.read().strip()
    except OSError:
        return "2.1.302"


VERSION = version()


def slash_secs():
    try:
        with open(os.path.join(HOME, "claude.slash-secs")) as f:
            return float(f.read())
    except OSError:
        return 0


def other_owner():
    """Whether this launch continues a conversation it must refuse (see the header)."""
    mode = os.environ.get("FAKE_CLAUDE_OTHER_OWNER", "")
    try:
        with open(os.path.join(HOME, "claude.other-owner")) as f:
            mode = f.read().strip() or mode
    except OSError:
        pass
    if mode not in ("1", "strict") or FORK or arg("--resume=", None) is None:
        return False
    allowed = os.environ.get("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG") == "1" or "--allow-account-switch" in ARGV
    return mode == "strict" or not allowed


OTHER_OWNER = other_owner()
REFUSAL = ("Nothing was sent: this session can't continue on your current sign-in. To continue it here, sign in again with "
           "the account or API key it began with. To keep your current sign-in, start a new session, or resume with "
           "--fork-session to continue in a copy.")
if "--version" in ARGV:
    print(f"{VERSION} (Claude Code)")
    sys.exit(0)

with open(os.path.join(HOME, "claude.pid"), "w") as f:
    f.write(f"{os.getpid()}\n")


# ---- TUI --------------------------------------------------------------------------------------


def hook(event, body):
    subprocess.run([FEMMED, "hook", "claude", event], input=body.encode(), check=False)


def say(s):
    sys.stdout.write(s + "\n")
    sys.stdout.flush()


def tui():
    hook("SessionStart", json.dumps({"session_id": SID, "transcript_path": "/nowhere"}))
    say("fake claude ready")
    for line in sys.stdin:
        line = line.rstrip("\r\n")
        hook("UserPromptSubmit", "{}")
        if line == "ask":
            hook("PermissionRequest", json.dumps({"tool_name": "AskUserQuestion", "tool_input": {
                "questions": [{"question": "Which?", "options": [{"label": "a"}, {"label": "b"}]}]}}))
            answer = sys.stdin.readline().rstrip("\r\n")
            say(f"answered: {answer}")
            hook("PostToolUse", json.dumps({"tool_name": "AskUserQuestion"}))
        elif line in ("quit", "/exit"):
            hook("SessionEnd", json.dumps({"reason": "exit"}))
            sys.exit(0)
        elif line == "crash":
            sys.stderr.write("fake claude: crash\n")
            sys.exit(1)
        elif line == "slow":
            for i in range(1, 51):
                say(f"tick {i}")
                time.sleep(0.2)
        else:
            say(f"echo: {line}")
        hook("Stop", "{}")
    hook("SessionEnd", json.dumps({"reason": "exit"}))


# ---- headless ---------------------------------------------------------------------------------


def out(obj):
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def uid():
    return str(uuid.uuid4())


inbox = []  # stdin lines read while a turn runs, in order


BUF = b""  # stdin read ahead: `select` sees nothing of what Python's own buffer holds


def read_line(timeout, queued=True):
    """One stdin line within `timeout` s (None: wait), parsed; None on timeout. `queued`: the
    messages set aside come first; a turn that runs passes False, or it would read them for ever
    and never see an interrupt."""
    global BUF
    if queued and inbox:
        return inbox.pop(0)
    end = None if timeout is None else time.monotonic() + timeout
    while b"\n" not in BUF:
        left = None if end is None else max(0, end - time.monotonic())
        if not select.select([0], [], [], left)[0]:
            return None
        data = os.read(0, 65536)
        if not data:
            sys.exit(0)  # stdin closed: the daemon wants us gone
        BUF += data
    line, BUF = BUF.split(b"\n", 1)
    line = line.strip()
    return json.loads(line) if line else {}


def control_ok(rid, response=None):
    out({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": response or {}}})


def system(subtype, **kw):
    out({"type": "system", "subtype": subtype, "session_id": SID, "uuid": uid(), **kw})


def init():
    system("init", cwd=os.getcwd(), model=MODEL, permissionMode="bypassPermissions", tools=["AskUserQuestion", "Bash"],
           claude_code_version=VERSION)


def lifecycle(u, state):
    out({"type": "command_lifecycle", "command_uuid": u, "state": state, "uuid": uid(), "session_id": SID})


def user_text(text, u=None, replay=False):
    line = {"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]},
            "parent_tool_use_id": None, "session_id": SID, "uuid": u or uid()}
    if replay:
        line["isReplay"] = True  # `--replay-user-messages`: the echo of a message the host wrote
    out(line)


def usage(n):
    return {"input_tokens": 2, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": n}


FOLDED = []  # uuids of the messages folded into the running turn (`stream(fold=True)`)


def result(u, ok=True, n=4):
    us = [u] + FOLDED
    FOLDED.clear()
    r = {"type": "result", "subtype": "success", "is_error": False, "duration_ms": 100, "duration_api_ms": 90,
         "num_turns": 1, "session_id": SID, "total_cost_usd": 0.001, "usage": usage(n), "uuid": uid(),
         "user_message_uuids": us}
    if ok:
        r.update(stop_reason="end_turn", terminal_reason="completed", result="")
        # one entry per model the turn used; the window is what the composer's bar is measured against
        r["modelUsage"] = {MODEL: {"inputTokens": 2, "outputTokens": n, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0,
                                   "contextWindow": 200000, "maxOutputTokens": 64000}}
        out(r)
        for x in us:
            lifecycle(x, "completed")
    else:
        r.update(stop_reason=None, terminal_reason="aborted_streaming", duration_ms=0, duration_api_ms=0, result="")
        out(r)
        for x in us:
            lifecycle(x, "cancelled")
    if not AGENTS:  # the CLI stays `running` while a background agent works
        system("session_state_changed", state="idle", sdk_host_only=True)


def stream(mid, texts, gap, interruptible, u, fold=False):
    """Streams `texts` as one text block, `gap` s apart. Returns False when interrupted.
    With `fold`, a user message that arrives meanwhile joins this turn (see `slow`)."""
    out({"type": "stream_event", "event": {"type": "message_start", "message": {
        "model": MODEL, "id": mid, "type": "message", "role": "assistant", "content": [], "stop_reason": None,
        "usage": usage(0)}}, "session_id": SID, "parent_tool_use_id": None, "uuid": uid(), "api_message_id": mid,
        "user_message_uuid": u, "user_message_uuids": [u]})
    out({"type": "stream_event", "event": {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
         "session_id": SID, "parent_tool_use_id": None, "uuid": uid()})
    got = []
    texts = list(texts)
    i = 0
    while i < len(texts):
        t = texts[i]
        if i and not pause(gap, interruptible):
            out({"type": "stream_event", "event": {"type": "content_block_stop", "index": 0},
                 "session_id": SID, "parent_tool_use_id": None, "uuid": uid()})
            user_text("[Request interrupted by user]")
            return False
        if fold:
            while inbox and inbox[0].get("type") == "user":
                v = inbox.pop(0)
                u2 = v.get("uuid") or uid()
                text2 = "".join(b.get("text", "") for b in v["message"]["content"] if b.get("type") == "text")
                lifecycle(u2, "queued")
                user_text(text2, u2, replay=True)
                lifecycle(u2, "started")
                FOLDED.append(u2)
                texts.append(f"echo: {text2}\n")
        out({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}},
             "session_id": SID, "parent_tool_use_id": None, "uuid": uid()})
        got.append(t)
        i += 1
    out({"type": "assistant", "message": {"model": MODEL, "id": mid, "type": "message", "role": "assistant",
         "content": [{"type": "text", "text": "".join(got)}], "stop_reason": None, "usage": usage(len(got))},
         "parent_tool_use_id": None, "session_id": SID, "uuid": uid(), "user_message_uuid": u, "user_message_uuids": [u]})
    out({"type": "stream_event", "event": {"type": "content_block_stop", "index": 0}, "session_id": SID,
         "parent_tool_use_id": None, "uuid": uid()})
    out({"type": "stream_event", "event": {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None},
         "usage": usage(len(got))}, "session_id": SID, "parent_tool_use_id": None, "uuid": uid(), "api_message_id": mid})
    out({"type": "stream_event", "event": {"type": "message_stop"}, "session_id": SID, "parent_tool_use_id": None, "uuid": uid()})
    return True


def pause(secs, interruptible):
    """Sleeps `secs`, serving control requests meanwhile. False when the turn was interrupted."""
    end = time.monotonic() + secs
    while True:
        left = end - time.monotonic()
        if left <= 0:
            return True
        v = read_line(left, queued=False)
        if v is None:
            return True
        if control(v) == "interrupt" and interruptible:
            return False


PROMPTS = {}  # the user messages taken, by uuid: what `rewind_conversation` gives back
PER_TASK_STOP = False  # `initialize` said the app can stop single tasks
AGENTS = {}  # the background agents at work, by task id: {"tid": its call, "end": monotonic}
ENDED = []  # agents that ended and are not reported yet: a turn of the CLI's own says each


def agent_secs():
    try:
        with open(os.path.join(HOME, "claude.agent-secs")) as f:
            return float(f.read())
    except OSError:
        return 30


def agent_list():
    system("background_tasks_changed", tasks=[{"task_id": t, "run_id": f"run-{t}", "task_type": "local_agent",
                                               "subagent_type": "general-purpose", "description": "Sleep then write"}
                                              for t in AGENTS])


def agent_end(task, status):
    """The agent `task` ends: `completed` by itself, `stopped` when killed."""
    a = AGENTS.pop(task)
    system("task_updated", task_id=task, run_id=f"run-{task}",
           patch={"status": "killed" if status == "stopped" else status})
    system("task_notification", task_id=task, run_id=f"run-{task}", tool_use_id=a["tid"], status=status,
           output_file=f"/tmp/{task}.output", summary="Sleep then write")
    agent_list()
    ENDED.append(status)


def bgagent(u):
    tid, task = f"toolu_{uid()[:8]}", f"a{uuid.uuid4().hex[:16]}"
    out({"type": "assistant", "message": {"model": MODEL, "id": f"msg_{uid()[:8]}", "type": "message", "role": "assistant",
         "content": [{"type": "tool_use", "id": tid, "name": "Agent", "input": {
             "description": "Sleep then write", "subagent_type": "general-purpose", "run_in_background": True,
             "prompt": "sleep, then write done to a.txt"}}],
         "stop_reason": None, "usage": usage(7)}, "parent_tool_use_id": None, "session_id": SID, "uuid": uid(),
         "user_message_uuid": u, "user_message_uuids": [u]})
    AGENTS[task] = {"tid": tid, "end": time.monotonic() + agent_secs()}
    agent_list()
    system("task_started", task_id=task, run_id=f"run-{task}", tool_use_id=tid, description="Sleep then write",
           subagent_type="general-purpose", is_backgrounded=True, task_type="local_agent")
    tool_result(tid, "Async agent launched successfully. (This tool result is internal metadata.)\n"
                     f"agentId: {task} (internal ID - do not mention to user.)\n"
                     "The agent is working in the background.")
    return stream(f"msg_{uid()[:8]}", ["started"], 0.0, True, u)


def reports():
    """Between turns: the agents whose time is up end, and each ended agent gets its turn."""
    for task in [t for t, a in AGENTS.items() if a["end"] <= time.monotonic()]:
        agent_end(task, "completed")
    while ENDED:
        status = ENDED.pop(0)
        with open(os.path.join(HOME, "claude.ran"), "a") as ran:
            ran.write(f"{MODEL}\tagent {status}\n")
        system("session_state_changed", state="running", sdk_host_only=True)
        u = uid()
        result(u, stream(f"msg_{uid()[:8]}", [f"the agent {status}"], 0.0, True, u))


def control(v):
    """Serves a control request between turns or mid-turn; queues anything else. Returns the subtype served."""
    if v.get("type") == "control_request":
        rid, req = v.get("request_id", ""), v.get("request", {})
        sub = req.get("subtype")
        if sub == "initialize":
            global PER_TASK_STOP
            PER_TASK_STOP = req.get("perTaskStopAffordance") is True
            control_ok(rid, {"session_state": "idle", "claude_code_version": "2.1.302", "current_permission_mode": "bypassPermissions"})
            init()
        elif sub == "interrupt":
            control_ok(rid, {"still_queued": []})
            if not PER_TASK_STOP:  # fails closed: an app that cannot stop one task loses them all
                for task in list(AGENTS):
                    agent_end(task, "stopped")
                ENDED.clear()
        elif sub == "stop_task":
            task = req.get("task_id")
            if task in AGENTS:
                agent_end(task, "stopped")
                control_ok(rid)
            else:
                out({"type": "control_response", "response": {"subtype": "error", "request_id": rid,
                                                              "error": f"No task found with ID: {task}"}})
        elif sub == "set_model":
            global MODEL
            MODEL = req.get("model", MODEL)
            control_ok(rid)
            user_text(f"<local-command-stdout>Set model to `{MODEL}`</local-command-stdout>")
        elif sub == "rewind_conversation":
            # claude 2.1.321: the conversation goes back to before that message, whose text returns
            target = req.get("target_message_uuid")
            if target in PROMPTS:
                control_ok(rid, {"rewound": True, "targetMessageUuid": target, "prefillText": PROMPTS[target],
                                 "precedingAssistantUuid": None})
            else:
                control_ok(rid, {"rewound": False, "reason": "target_not_found"})
        else:
            out({"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": f"unknown subtype {sub}"}})
        return sub
    if v:
        inbox.append(v)
    return None


def ask(u, two=False):
    tid, rid = f"toolu_{uid()[:8]}", uid()
    questions = [{"question": "Which?", "header": "Which", "options": [{"label": "a", "description": "Option a"},
                                                                       {"label": "b", "description": "Option b"}], "multiSelect": False}]
    if two:
        questions.append({"question": "Second?", "header": "Second", "options": [{"label": "x"}, {"label": "y"}],
                          "multiSelect": False})
    mid = f"msg_{uid()[:8]}"
    out({"type": "assistant", "message": {"model": MODEL, "id": mid, "type": "message", "role": "assistant",
         "content": [{"type": "tool_use", "id": tid, "name": "AskUserQuestion", "input": {"questions": questions}}],
         "stop_reason": None, "usage": usage(7)}, "parent_tool_use_id": None, "session_id": SID, "uuid": uid(),
         "user_message_uuid": u, "user_message_uuids": [u]})
    out({"type": "control_request", "request_id": rid, "request": {
        "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "display_name": "AskUserQuestion",
        "input": {"questions": questions}, "tool_use_id": tid, "requires_user_interaction": True}})
    while True:
        v = read_line(None, queued=False)
        if v.get("type") == "control_response" and v.get("response", {}).get("request_id") == rid:
            r = v["response"].get("response", {})
            break
        if control(v) == "interrupt":
            out({"type": "control_cancel_request", "request_id": rid})
            user_text("[Request interrupted by user]")
            return False
    if r.get("behavior") == "allow":
        answers = r.get("updatedInput", {}).get("answers", {})
        given = [(q["question"], answers[q["question"]]) for q in questions if q["question"] in answers]  # in the order asked
        chosen = ", ".join(a for _, a in given) or "nothing"
        said = ", ".join(f'"{q}"="{a}"' for q, a in given)
        out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": tid,
             "content": f"Your questions have been answered: {said}. You can now continue with these answers in mind."}]},
             "parent_tool_use_id": None, "session_id": SID, "uuid": uid(),
             "tool_use_result": {"questions": questions, "answers": answers}})
    else:
        chosen = "nothing"
        out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": tid,
             "content": "The user declined to answer.", "is_error": True}]},
             "parent_tool_use_id": None, "session_id": SID, "uuid": uid()})
    return stream(f"msg_{uid()[:8]}", ["you chose: ", chosen], 0.0, True, u)


def tool_result(tid, text):
    out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": tid,
         "content": text, "is_error": False}]}, "parent_tool_use_id": None, "session_id": SID, "uuid": uid()})


def bgtask(u):
    """A foreground task for 5 s, or until a `background_tasks` request. Returns None when the
    turn was ended here (backgrounded), else whether the stream went through."""
    tid, task = f"toolu_{uid()[:8]}", f"task_{uid()[:6]}"
    out({"type": "assistant", "message": {"model": MODEL, "id": f"msg_{uid()[:8]}", "type": "message", "role": "assistant",
         "content": [{"type": "tool_use", "id": tid, "name": "Bash", "input": {"command": "sleep 5", "description": "Sleep"}}],
         "stop_reason": None, "usage": usage(7)}, "parent_tool_use_id": None, "session_id": SID, "uuid": uid(),
         "user_message_uuid": u, "user_message_uuids": [u]})
    system("task_started", task_id=task, run_id="run-1", tool_use_id=tid, description="Sleep", is_backgrounded=False,
           task_type="local_bash")
    end, bg = time.monotonic() + 5, False
    while time.monotonic() < end:
        v = read_line(end - time.monotonic(), queued=False)
        if v is None:
            break
        if v.get("type") == "control_request" and v.get("request", {}).get("subtype") == "background_tasks":
            control_ok(v.get("request_id", ""))
            bg = True
            break
        if control(v) == "interrupt":
            user_text("[Request interrupted by user]")
            return False
    if not bg:
        tool_result(tid, "")
        return stream(f"msg_{uid()[:8]}", ["slept"], 0.0, True, u)
    system("background_tasks_changed", tasks=[{"task_id": task, "run_id": "run-1", "task_type": "local_bash", "description": "Sleep"}])
    system("task_updated", task_id=task, run_id="run-1", patch={"is_backgrounded": True})
    tool_result(tid, f"Command was manually backgrounded by user with ID: {task}. Output is being written to: /tmp/{task}.output.")
    result(u, stream(f"msg_{uid()[:8]}", ["in the background"], 0.0, True, u))
    pause(1.0, False)
    system("task_notification", task_id=task, run_id="run-1", tool_use_id=tid, status="completed", output_file=f"/tmp/{task}.output",
           summary="Sleep")
    u2 = uid()
    result(u2, stream(f"msg_{uid()[:8]}", ["the task printed 42"], 0.0, True, u2))
    return None


def turn(v):
    u = v.get("uuid") or uid()
    text = "".join(b.get("text", "") for b in v.get("message", {}).get("content", []) if b.get("type") == "text")
    PROMPTS[u] = text
    if OTHER_OWNER:
        # nothing is sent, so no turn begins: the one result, and the process ends
        out({"type": "result", "subtype": "success", "is_error": True, "duration_ms": 0, "duration_api_ms": 0, "num_turns": 0,
             "result": REFUSAL, "stop_reason": None, "session_id": SID, "total_cost_usd": 0, "usage": usage(0), "uuid": uid()})
        sys.exit(1)
    word = text.split("\n", 1)[0].strip()  # the daemon appends standing orders: the first line is the cue
    lifecycle(u, "queued")
    system("session_state_changed", state="running", sdk_host_only=True)
    lifecycle(u, "started")
    init()
    user_text(text, u, replay=True)
    if word == "quit":
        sys.exit(0)
    if word == "crash":
        sys.stderr.write("fake claude: crash\n")
        sys.stderr.flush()
        sys.exit(1)
    global MODEL
    with open(os.path.join(HOME, "claude.ran"), "a") as ran:
        ran.write(f"{MODEL}\t{word}\n")
    if word == "stranded":
        d = os.path.join(HOME, ".claude", "projects", "-w")
        os.makedirs(d, exist_ok=True)
        said = "<local-command-stdout>Set model to `haiku (claude-haiku-5-5)`</local-command-stdout>"
        with open(os.path.join(d, f"{SID}.jsonl"), "a") as t:
            for line in ({"type": "assistant", "effort": "high", "message": {"model": MODEL, "content": []}},
                         {"type": "user", "message": {"role": "user", "content": said}},
                         {"type": "user", "message": {"role": "user", "content": "<command-name>/effort</command-name><command-args>xhigh</command-args>"}},
                         {"type": "user", "message": {"role": "user", "content": "<command-name>/compact</command-name><command-args></command-args>"}}):
                t.write(json.dumps(line, separators=(",", ":")) + "\n")
    if word == "stray":
        MODEL = "claude-haiku-5-5"
    if word in ("ask", "ask2"):
        ok = ask(u, word == "ask2")
    elif word == "refuse":
        ok = pause(1, True)
        if ok:
            system("status", status="compacting")
            system("status", status="requesting")
            ok = stream(f"msg_{uid()[:8]}", [f"tick {i}\n" for i in range(1, 51)], 0.2, True, u)
    elif text.startswith("/") and slash_secs():
        ok = stream(f"msg_{uid()[:8]}", ["echo: ", text], slash_secs(), True, u)
    elif word == "slow":
        ok = stream(f"msg_{uid()[:8]}", [f"tick {i}\n" for i in range(1, 51)], 0.2, True, u, fold=True)
    elif word == "bgagent":
        ok = bgagent(u)
    elif word == "bgtask":
        ok = bgtask(u)
        if ok is None:
            return
    elif word == "compact":
        big = {"input_tokens": 2, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 150000, "output_tokens": 1}
        out({"type": "assistant", "message": {"model": MODEL, "id": f"msg_{uid()[:8]}", "type": "message", "role": "assistant",
             "content": [], "stop_reason": None, "usage": big}, "parent_tool_use_id": None, "session_id": SID,
             "uuid": uid(), "user_message_uuid": u, "user_message_uuids": [u]})
        system("compact_boundary", compact_metadata={"trigger": "manual", "pre_tokens": 150002})
        ok = stream(f"msg_{uid()[:8]}", [f"tick {i}\n" for i in range(1, 51)], 0.2, True, u)
    else:
        ok = stream(f"msg_{uid()[:8]}", ["echo: ", text], 0.1, True, u)
    if ok:
        out({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "resetsAt": 1793617200, "rateLimitType": "five_hour",
             "unifiedWindows": {"five_hour": {"utilization": 0.31, "resetsAt": 1793617200}}}, "uuid": uid(), "session_id": SID})
    result(u, ok)
    if word == "stranded":
        # after its last line: the daemon that watches now sees nothing of it
        MODEL = "claude-haiku-5-5"
    notify = os.path.join(HOME, "claude.notify")
    if word == "/effort xhigh" and os.path.exists(notify):
        os.remove(notify)
        unprompted()


def unprompted():
    with open(os.path.join(HOME, "claude.ran"), "a") as ran:
        ran.write(f"{MODEL}\tunprompted\n")
    u = uid()
    out({"type": "assistant", "message": {"model": MODEL, "id": f"msg_{uid()[:8]}", "type": "message", "role": "assistant",
         "content": [{"type": "tool_use", "id": f"toolu_{uid()[:8]}", "name": "Bash", "input": {"command": "true"}}],
         "stop_reason": None, "usage": usage(7)}, "parent_tool_use_id": None, "session_id": SID, "uuid": uid()})
    ok = stream(f"msg_{uid()[:8]}", [f"tick {i}\n" for i in range(1, 51)], 0.2, True, u)
    result(u, ok)


def headless():
    while True:
        reports()
        ends = [a["end"] for a in AGENTS.values()]
        v = read_line(max(0, min(ends) - time.monotonic()) if ends else None)
        if v is None:
            continue
        if v.get("type") == "user":
            turn(v)
        else:
            control(v)
            while inbox and inbox[0].get("type") == "user":
                turn(inbox.pop(0))


if "-p" in ARGV:
    headless()
else:
    tui()
