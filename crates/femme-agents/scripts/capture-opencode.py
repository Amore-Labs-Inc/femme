#!/usr/bin/env python3
"""Capture golden fixtures for the opencode ACP driver (`crates/femme-agents/src/opencode.rs`, on
the shared `acp.rs`).

Usage: capture-opencode.py [--scratch DIR] [--out DIR] [--model M] [CASE ...]   (no CASE = all)

Every case spawns the installed `opencode acp` under `timeout 180` in a throwaway folder
`<scratch>/<case>` (default `/tmp/claude-1000/oc/capture`), speaks ACP over pipes *the way
`OpencodeDriver` does* (same requests, same `f<n>` ids, the same turn markers, the model and
effort as `session/set_config_option`, written at the same point of the stream) and writes, per
case, into `fixtures/opencode/`:

  <case>.jsonl        every raw stdout line of opencode (scrubbed, see below)
  <case>.stdin.jsonl  every line written to opencode's stdin
  <case>.calls.json   the driver calls and stream positions, so tests/golden_opencode.rs can replay
                      the same conversation through `OpencodeDriver` and compare what it writes
                      (same layout as capture-agy.py's)
Then the case ends: stdin closed, killed after 5 s if still running.

The model is real: the cases use the free `opencode/subq-savant-1.4-free` and tiny prompts (9
model turns for a full run). Scrubbing: the scratch folder becomes `/work/repo`, the home folder
`/home/user`, `available_commands_update` keeps only opencode's built-in commands (the rest are
the capturing user's own skills), and the `model` config option lists only the models the cases
name (opencode lists every model of every provider it has a key for, ~350).

Stdlib only. opencode's stderr goes to <scratch>/logs/.
"""
import argparse
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
FIXTURES = os.path.normpath(os.path.join(HERE, "..", "fixtures", "opencode"))
CWD_PLACEHOLDER = "/work/repo"
ARGV = ["opencode", "acp"]
BUILTIN_COMMANDS = {"init", "review", "goal", "automation", "compact"}
HOME = os.path.expanduser("~")
FREE = "opencode/subq-savant-1.4-free"
OTHER = "opencode/deepseek-v4.1-flash-free"
KEPT_MODELS = {FREE, OTHER, "subq/subq-savant-1.4", "opencode/muse-ember-1.1-free"}
MARK = "_femme/mark"
BOGUS_SID = "ses_00000000000000000000000000"


class Case:
    """One opencode process, and a Python copy of `OpencodeDriver`'s wire behaviour."""

    def __init__(self, name, scratch, cwd, launch):
        self.name = name
        self.cwd = cwd
        self.launch = launch  # {"model", "resume", "effort"}; cwd is scrubbed in calls.json
        os.makedirs(os.path.join(scratch, "logs"), exist_ok=True)
        self.err = open(os.path.join(scratch, "logs", name + ".stderr"), "w")
        self.p = subprocess.Popen(
            ["timeout", "180"] + ARGV,
            cwd=cwd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.err,
            start_new_session=True,
        )
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.lines = []  # raw stdout lines (bytes, no newline)
        self.stdin = []  # (at, line str)
        self.calls = []
        # driver state
        self.n = 0
        self.pending = {}  # id -> kind
        self.ready = False
        self.sid = None
        self.queue = []  # held prompts: (text, how)
        self.want_model = launch.get("model")
        self.want_effort = launch.get("effort")
        self.prompts = []  # prompt ids in order
        self.responses = {}  # id -> response
        self.asks = {}  # ask_question call id -> options
        self.exit = None

    def _read(self):
        for raw in self.p.stdout:
            self.q.put(raw.rstrip(b"\n"))
        self.q.put(None)

    # -- writing --------------------------------------------------------------------------------

    def write(self, obj):
        s = json.dumps(obj, separators=(",", ":"), ensure_ascii=False)
        self.stdin.append((len(self.lines), s))
        try:
            self.p.stdin.write(s.encode() + b"\n")
            self.p.stdin.flush()
        except BrokenPipeError:
            pass

    def send(self, method, params, kind):
        self.n += 1
        rid = "f%d" % self.n
        self.write({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        self.pending[rid] = kind
        return rid

    def busy(self):
        return any(k[0] == "prompt" for k in self.pending.values())

    def switching(self):
        # a prompt behind an unanswered switch could start first
        return any(k[0] in ("model", "effort") for k in self.pending.values())

    def send_config(self, cid, value, kind):
        self.send("session/set_config_option", {"sessionId": self.sid, "configId": cid, "value": value}, kind)

    def send_session(self, how):
        p = {"cwd": self.cwd, "mcpServers": []}
        if how != "new":
            p["sessionId"] = self.sid
        self.send({"new": "session/new", "resume": "session/resume", "load": "session/load"}[how], p, ("session", how))

    def send_prompt(self, text):
        rid = self.send(
            "session/prompt", {"sessionId": self.sid, "prompt": [{"type": "text", "text": text}]}, ("prompt", text)
        )
        self.prompts.append(rid)
        self.write({"jsonrpc": "2.0", "id": "%s:turn:%s" % (rid, text), "method": MARK})

    def flush(self):
        if self.ready and not self.busy() and not self.switching() and self.queue:
            text, _ = self.queue.pop(0)
            self.send_prompt(text)

    # -- driver calls ---------------------------------------------------------------------------

    def call(self, name, **kw):
        c = {"at": len(self.lines), "call": name}
        c.update(kw)
        self.calls.append(c)

    def on_start(self):
        self.call("on_start")
        self.sid = self.launch.get("resume")
        self.send(
            "initialize",
            {
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
                "clientInfo": {"name": "femme", "version": "1"},
            },
            ("init",),
        )
        self.send_session("resume" if self.sid else "new")

    def prompt(self, text, how="Queue"):
        self.call("prompt", text=text, how=how)
        if not self.ready or (not self.busy() and self.switching()):
            self.hold(text, how)
        elif not self.busy():
            self.send_prompt(text)
        elif how == "InterruptThenSend":
            self.hold(text, how)
            self.cancel()
        else:
            self.hold(text, how)

    def hold(self, text, how):
        if how == "InterruptThenSend":
            at = len([1 for _, h in self.queue if h == "InterruptThenSend"])
            self.queue.insert(at, (text, how))
        else:
            self.queue.append((text, how))

    def cancel(self):
        self.write({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.sid}})

    def interrupt(self):
        self.call("interrupt")
        if self.ready and self.busy():
            self.cancel()

    def set_model(self, model):
        self.call("set_model", model=model)
        if self.ready:
            self.send_config("model", model, ("model", model))
        else:
            self.want_model = model

    def answer(self, request_id, option):
        """Answer an `ask_question` question with option `option` (it goes out as a prompt)."""
        self.call("answer", request_id=request_id, answer={"Option": option})
        text = self.asks[request_id][option]
        if self.busy() or self.switching():
            self.hold(text, "Queue")
        else:
            self.send_prompt(text)

    # -- reading --------------------------------------------------------------------------------

    def on_line(self, raw):
        self.lines.append(raw)
        try:
            v = json.loads(raw)
        except Exception:
            return
        if "method" not in v and v.get("id") is not None:
            rid = v["id"]
            kind = self.pending.pop(rid, None)
            self.responses[rid] = v
            if kind is None:
                return
            if kind[0] == "session":
                if "error" in v:
                    if kind[1] == "resume":
                        self.send_session("load")
                    elif kind[1] == "load":
                        self.sid = None
                        self.send_session("new")
                    return
                r = v["result"]
                self.sid = r.get("sessionId") or self.sid
                self.ready = True
                opts = {o["id"]: o for o in r.get("configOptions") or []}
                cur = (opts.get("model") or {}).get("currentValue")
                if self.want_model and self.want_model != cur:
                    m = self.want_model
                    self.want_model = None
                    self.send_config("model", m, ("model", m))
                e, eo = self.want_effort, opts.get("effort")
                self.want_effort = None
                if e and eo and eo.get("currentValue") != e and any(x.get("value") == e for x in eo.get("options") or []):
                    self.send_config("effort", e, ("effort", e))
                self.flush()
            elif kind[0] in ("prompt", "model", "effort"):
                self.flush()
        elif v.get("method") == "session/update":
            u = v["params"]["update"]
            if u.get("sessionUpdate") == "tool_call" and u.get("name") == "ask_question":
                qs = (u.get("rawInput") or {}).get("questions") or []
                if len(qs) == 1:
                    self.asks[u["toolCallId"]] = qs[0].get("options") or []
        elif v.get("method") and v.get("id") is not None:
            print("  !! agent request %s (not expected)" % v["method"])

    def wait(self, pred, timeout=150, quiet=False):
        """Read lines until `pred(v)` holds for one; returns it (None on EOF or timeout)."""
        end = time.time() + timeout
        while time.time() < end:
            try:
                raw = self.q.get(timeout=0.5)
            except queue.Empty:
                continue
            if raw is None:
                return None
            self.on_line(raw)
            try:
                v = json.loads(raw)
            except Exception:
                continue
            if pred(v):
                return v
        if not quiet:
            print("  !! timeout in %s" % self.name)
        return None

    def wait_response(self, rid, timeout=150):
        return self.wait(lambda v: v.get("id") == rid and "method" not in v, timeout)

    def wait_prompt_done(self, k, timeout=150):
        """Until the k-th prompt (1-based) is answered."""

        def pred(v):
            return len(self.prompts) >= k and self.prompts[k - 1] in self.responses

        return self.wait(pred, timeout)

    def drain(self, secs):
        self.wait(lambda v: False, secs, quiet=True)

    def finish(self):
        try:
            self.p.stdin.close()
        except Exception:
            pass
        end = time.time() + 5
        while time.time() < end and self.p.poll() is None:
            self.drain(0.5)
        if self.p.poll() is None:
            os.killpg(self.p.pid, signal.SIGKILL)
        self.p.wait()
        while True:  # whatever is left in the pipe
            try:
                raw = self.q.get(timeout=1)
            except queue.Empty:
                break
            if raw is None:
                break
            self.on_line(raw)
        if self.exit is None:
            rc = self.p.returncode
            self.exit = None if rc is None or rc < 0 or rc in (124, 137) else rc

    def kill9(self):
        os.killpg(self.p.pid, signal.SIGKILL)
        self.p.wait()
        self.exit = None
        while True:  # what opencode printed before it died
            try:
                raw = self.q.get(timeout=1)
            except queue.Empty:
                break
            if raw is None:
                break
            self.on_line(raw)


# --------------------------------------------------------------------------------------------
# Scrubbing and output
# --------------------------------------------------------------------------------------------


def trim_models(opts):
    for o in opts or []:
        if o.get("id") == "model":
            o["options"] = [x for x in o.get("options") or [] if x.get("value") in KEPT_MODELS]


def scrub(line, cwd):
    s = line.decode("utf-8", "replace").replace(cwd, CWD_PLACEHOLDER).replace(HOME, "/home/user")
    try:
        v = json.loads(s)
    except Exception:
        return s
    u = (v.get("params") or {}).get("update") or {}
    if u.get("sessionUpdate") == "available_commands_update":
        u["availableCommands"] = [c for c in u["availableCommands"] if c.get("name") in BUILTIN_COMMANDS]
    trim_models(u.get("configOptions"))
    trim_models((v.get("result") or {}).get("configOptions") if isinstance(v.get("result"), dict) else None)
    return json.dumps(v, separators=(",", ":"), ensure_ascii=False)


def save(c, out):
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, c.name + ".jsonl"), "w") as f:
        for l in c.lines:
            f.write(scrub(l, c.cwd) + "\n")
    with open(os.path.join(out, c.name + ".stdin.jsonl"), "w") as f:
        for _, l in c.stdin:
            f.write(l.replace(c.cwd, CWD_PLACEHOLDER) + "\n")
    calls = {
        "argv": ARGV,
        "launch": {
            "cwd": CWD_PLACEHOLDER,
            "model": c.launch.get("model"),
            "resume": c.launch.get("resume"),
            "effort": c.launch.get("effort"),
        },
        "exit": c.exit,
        "calls": c.calls,
        "stdin_at": [a for a, _ in c.stdin],
    }
    with open(os.path.join(out, c.name + ".calls.json"), "w") as f:
        json.dump(calls, f, indent=1)
        f.write("\n")
    print("  %s: %d stdout lines, %d stdin lines, exit %s" % (c.name, len(c.lines), len(c.stdin), c.exit))


# --------------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------------

OK = "Reply with the single word ok."
SLEEP = "Run the shell command `sleep 30` and then reply with the single word done."


def is_tool_call(v):
    return ((v.get("params") or {}).get("update") or {}).get("sessionUpdate") == "tool_call"


def case_ok(c):
    c.on_start()
    c.prompt(OK)
    c.wait_prompt_done(1)


def case_tool(c):
    with open(os.path.join(c.cwd, "note.txt"), "w") as f:
        f.write("hello from note\n")
    c.on_start()
    c.prompt(
        "Run the shell command `echo hi`, then read the file note.txt, then create the file hello.txt "
        "containing the single word hi, then reply with the single word done."
    )
    c.wait_prompt_done(1)


def case_interrupt(c):
    c.on_start()
    c.prompt(SLEEP)
    c.wait(is_tool_call)
    c.drain(2)
    c.interrupt()
    c.wait_prompt_done(1)


def case_queue(c):
    c.on_start()
    c.prompt("Reply with the single word one.")
    c.wait(lambda v: len(c.prompts) >= 1)
    c.prompt("Reply with the single word two.")
    c.wait_prompt_done(2)


def case_set_model(c):
    c.on_start()
    c.wait(lambda v: c.ready and not c.switching())
    c.set_model(OTHER)
    c.wait(lambda v: not c.switching())
    c.prompt(OK)
    c.wait_prompt_done(1)


SETUP = {}


def case_resume_setup(c):
    c.on_start()
    c.prompt("Remember the word banana. Reply with the single word ok.")
    c.wait_prompt_done(1)
    SETUP["sid"] = c.sid


def case_resume(c):
    c.on_start()
    c.prompt("What word did I ask you to remember? Reply with that word only.")
    c.wait_prompt_done(1)


def case_error(c):
    c.on_start()
    c.wait(lambda v: c.ready)
    c.drain(1)
    c.set_model("no-such/model")
    c.wait(lambda v: not c.switching(), 30)


CASES = [
    ("ok", case_ok, {}),
    ("tool", case_tool, {"effort": "high"}),
    ("interrupt", case_interrupt, {}),
    ("queue", case_queue, {}),
    ("set_model", case_set_model, {}),
    ("resume_setup", case_resume_setup, {"dir": "resume"}),
    ("resume", case_resume, {"dir": "resume", "resume": lambda: SETUP.get("sid")}),
    ("error", case_error, {"resume": lambda: BOGUS_SID}),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--scratch", default="/tmp/claude-1000/oc/capture")
    ap.add_argument("--out", default=FIXTURES)
    ap.add_argument("--model", default=FREE)
    ap.add_argument("cases", nargs="*")
    a = ap.parse_args()
    if not shutil.which("opencode"):
        sys.exit("opencode is not on PATH")
    want = a.cases or [n for n, _, _ in CASES]
    if "resume" in want and "resume_setup" not in want:
        sys.exit("resume needs resume_setup in the same run")
    for name, fn, opts in CASES:
        if name not in want:
            continue
        cwd = os.path.join(a.scratch, opts.get("dir", name))
        if opts.get("dir") is None or name == "resume_setup":
            shutil.rmtree(cwd, ignore_errors=True)
        os.makedirs(cwd, exist_ok=True)
        launch = {
            "model": a.model,
            "resume": opts["resume"]() if "resume" in opts else None,
            "effort": opts.get("effort"),
        }
        print("case %s" % name)
        c = Case(name, a.scratch, cwd, launch)
        try:
            fn(c)
        finally:
            if c.exit is None and c.p.poll() is None:
                c.finish()
            save(c, a.out)


if __name__ == "__main__":
    main()
