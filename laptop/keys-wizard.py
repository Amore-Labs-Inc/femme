#!/usr/bin/env python3
"""Finds the API keys on this laptop and moves the ones you approve into FEMME's key vault.

    python3 laptop/keys-wizard.py scan      # finds, names and describes them: ~/keys-review.md
    python3 laptop/keys-wizard.py import    # sends the ticked rows of ~/keys-review.md to the box

`scan` looks through .env files and shell startup files under your home folder, and Stripe's
config (other app config folders are browser profiles and app logins, left alone). A small local model (ollama, KEYS_MODEL, default qwen3:4b-instruct-2507-q4_K_M) proposes
a name and a one-line description for each find. It sees the variable's name, the file and a
masked value (the first characters and the length), never the value itself. The review file has
no values either, so it can be shown to anyone, Claude included.

`import` reads each ticked value again from its file (checking it is still the one scanned) and
pipes it to `ssh agentbox .local/bin/femmed keys add NAME --about ...` (KEYS_HOST to change the
host). The value goes over ssh on stdin, never in a command line or on screen.

This script never prints a value.
"""

import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import urllib.request
from pathlib import Path

HOME = Path.home()
REVIEW = HOME / "keys-review.md"
STATE = HOME / ".cache" / "femme-keys-wizard" / "finds.json"
MODEL = os.environ.get("KEYS_MODEL", "qwen3:4b-instruct-2507-q4_K_M")
HOST = os.environ.get("KEYS_HOST", "agentbox")
OLLAMA = "http://127.0.0.1:11434/api/chat"

SKIP_DIRS = {
    "node_modules", ".git", ".cache", "target", "build", "dist", ".next", ".venv", "venv",
    "__pycache__", ".npm", ".cargo", ".rustup", ".mozilla", "snap", ".steam", "go", ".gradle",
    ".m2", ".pub-cache", "Trash", ".vscode-server", "site-packages",
}
# Logins of apps that manage their own (Claude, Codex, gh, opencode): not API keys to move.
SKIP_PATHS = [".claude", ".codex", ".config/gh", ".local/share/opencode", ".pi", ".ssh",
              ".gnupg", ".local/share/keyrings", ".config/chromium", ".config/google-chrome",
              ".local/share/Steam", "odesa", "inkling", "models", "config-pre-quattro"]
# App config folders are mostly browser profiles and app logins: only these hold API keys.
CONFIG_DIRS = [".config/stripe"]
CONFIG_EXT = {".json", ".toml", ".yaml", ".yml", ".ini", ".conf", ".cfg"}
RC_FILES = [".bashrc", ".zshrc", ".profile", ".bash_profile", ".zprofile", ".config/fish/config.fish",
            ".aws/credentials", ".npmrc", ".netrc", ".pypirc"]
MAX_SIZE = 256 * 1024

KEYISH = re.compile(r"(KEY|TOKEN|SECRET|PASSWORD|PASSWD|PASS|AUTH|CREDENTIAL|BEARER|DSN|PAT)$|^(API|AUTH)|_KEY_|_TOKEN_", re.I)
ASSIGN = re.compile(r"""^\s*(?:export\s+|set\s+-gx\s+)?([A-Za-z_][A-Za-z0-9_.-]*)\s*[=:]\s*["']?([^\s"'#,]+)""")
JSONKV = re.compile(r""""([A-Za-z_][A-Za-z0-9_.-]*)"\s*:\s*"([^"]{12,})\"""")
URL_CRED = re.compile(r"^[a-z][a-z0-9+.-]*://[^:/@\s]+:[^@\s]{6,}@")
PREFIXES = re.compile(
    r"\b(sk-ant-[A-Za-z0-9_-]{20,}|sk-(?:proj-)?[A-Za-z0-9_-]{20,}|gsk_[A-Za-z0-9]{20,}|ghp_[A-Za-z0-9]{30,}"
    r"|github_pat_[A-Za-z0-9_]{30,}|glpat-[A-Za-z0-9_-]{20,}|AIza[0-9A-Za-z_-]{30,}|xox[abpr]-[A-Za-z0-9-]{20,}"
    r"|hf_[A-Za-z0-9]{30,}|r8_[A-Za-z0-9]{30,}|AKIA[0-9A-Z]{16}|sk_live_[A-Za-z0-9]{20,}|rk_live_[A-Za-z0-9]{20,}"
    r"|re_[A-Za-z0-9_]{20,}|SG\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}|npm_[A-Za-z0-9]{30,}|exp_admin_[A-Za-z0-9]{8,})")
PLACEHOLDER = re.compile(r"^(x+|your[_-].*|<.*>|\$\{?.*|changeme|example.*|test|dummy|null|none|true|false|\*+|\.\.\.)$", re.I)


def masked(v: str) -> str:
    return f"{v[:6]}… ({len(v)} chars)"


def digest(v: str) -> str:
    return hashlib.sha256(v.encode()).hexdigest()


def files():
    """The files to look in: rc files, then .env files and small config files under home."""
    for rc in RC_FILES:
        p = HOME / rc
        if p.is_file():
            yield p
    skip = [HOME / s for s in SKIP_PATHS]
    for root, dirs, names in os.walk(HOME):
        r = Path(root)
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS and r / d not in skip]
        for n in names:
            p = r / n
            envish = n == ".env" or n.startswith(".env.") or n.endswith(".env")
            config = p.suffix in CONFIG_EXT and any(str(p).startswith(str(HOME / c)) for c in CONFIG_DIRS)
            if (envish or config) and not n.endswith((".example", ".sample", ".template")):
                try:
                    if p.is_file() and p.stat().st_size <= MAX_SIZE:
                        yield p
                except OSError:
                    pass


def finds_in(path: Path):
    """(line number, variable name or None, value) of each key-like value in the file."""
    try:
        text = path.read_text(errors="ignore")
    except OSError:
        return
    for i, line in enumerate(text.splitlines(), 1):
        seen = set()
        for rx in (ASSIGN, JSONKV):
            for m in rx.finditer(line):
                name, value = m.group(1), m.group(2).strip()
                if len(value) < 12 or PLACEHOLDER.match(value):
                    continue
                if KEYISH.search(name) or URL_CRED.match(value) or PREFIXES.fullmatch(value):
                    seen.add(value)
                    yield i, name, value
        for m in PREFIXES.finditer(line):
            if m.group(1) not in seen:
                yield i, None, m.group(1)


def value_at(path: str, line: int, name, want: str):
    """The value scanned at `path:line`, if it is still there and still the same."""
    for i, n, v in finds_in(Path(path)):
        if i == line and n == name and digest(v) == want:
            return v
    return None


def ask_model(find: dict) -> dict:
    prompt = (
        "You label API keys found on a developer's laptop so they can be stored in a key vault.\n"
        f"File: {find['path']}\nVariable: {find['var'] or '(none, found by its prefix)'}\n"
        f"Value (masked): {find['masked']}\nOther variables in that file: {', '.join(find['neighbours'][:25])}\n\n"
        "Answer JSON only: {\"name\": an UPPER_SNAKE_CASE env name for the vault, naming the service "
        "(e.g. GROQ_API_KEY, SUPABASE_SERVICE_ROLE_KEY, STRIPE_SECRET_KEY; add the project when the same "
        "service could have several keys, e.g. EXPOSURE_SUPABASE_SERVICE_KEY), \"about\": one short line "
        "saying what service and project it is for, \"keep\": false only for test/placeholder/public "
        "values (publishable keys, anon keys are fine to keep), \"why\": a few words}."
    )
    body = json.dumps({
        "model": MODEL, "stream": False, "format": "json",
        "options": {"temperature": 0},
        "messages": [{"role": "user", "content": prompt}],
    }).encode()
    req = urllib.request.Request(OLLAMA, body, {"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=180) as r:
        out = json.loads(json.loads(r.read())["message"]["content"])
    name = re.sub(r"[^A-Z0-9_]", "_", str(out.get("name") or find["var"] or "KEY").upper()).strip("_")
    if not name or name[0].isdigit():
        name = "KEY_" + name
    return {"name": name[:64], "about": str(out.get("about", "")).strip()[:200],
            "keep": bool(out.get("keep", True)), "why": str(out.get("why", "")).strip()[:120]}


def scan():
    finds, by_value = [], {}
    paths = list(files())
    print(f"looking in {len(paths)} files", flush=True)
    for p in paths:
        hits = list(finds_in(p))
        names = sorted({n for _, n, _ in hits if n})
        for line, name, value in hits:
            d = digest(value)
            rel = str(p).replace(str(HOME), "~", 1)
            if d in by_value:  # the same key in another file: one row, every place listed
                by_value[d]["also"].append(f"{rel}:{line}")
                continue
            f = {"path": str(p), "rel": rel, "line": line, "var": name, "digest": d,
                 "masked": masked(value), "neighbours": names, "also": []}
            by_value[d] = f
            finds.append(f)
    print(f"{len(finds)} distinct keys; asking {MODEL} to name them", flush=True)
    taken = {}
    for k, f in enumerate(finds, 1):
        try:
            f.update(ask_model(f))
        except Exception as e:  # noqa: BLE001 - one bad answer should not stop the rest
            f.update({"name": re.sub(r"[^A-Z0-9_]", "_", (f["var"] or "KEY").upper()), "about": "",
                      "keep": True, "why": f"model failed: {type(e).__name__}"})
        n = taken.get(f["name"], 0)
        taken[f["name"]] = n + 1
        if n:
            f["name"] = f"{f['name']}_{n + 1}"
        print(f"  {k}/{len(finds)} {f['name']}", flush=True)
    STATE.parent.mkdir(parents=True, exist_ok=True)
    STATE.write_text(json.dumps(finds, indent=1))
    os.chmod(STATE, 0o600)
    rows = ["# API keys found on this laptop", "",
            "Ticked rows go to FEMME's key vault when you run `python3 laptop/keys-wizard.py import`.",
            "Untick a row to leave it out; you may change a NAME or a description (keep `|` out of them).",
            "No value is in this file.", ""]
    for f in sorted(finds, key=lambda f: (not f["keep"], f["name"])):
        where = f["rel"] + f":{f['line']}" + (f" (+{len(f['also'])} more)" if f["also"] else "")
        tick = "x" if f["keep"] else " "
        note = "" if f["keep"] else f" — skipped: {f['why']}"
        rows.append(f"- [{tick}] {f['name']} | {f['about']} | {where} | {f['masked']} | #{f['digest'][:12]}{note}")
    REVIEW.write_text("\n".join(rows) + "\n")
    print(f"wrote {REVIEW}")


def imports():
    finds = {f["digest"][:12]: f for f in json.loads(STATE.read_text())}
    row = re.compile(r"^- \[([ xX])\] ([A-Z_][A-Z0-9_]*) \| (.*?) \| .*#([0-9a-f]{12})")
    done = failed = 0
    for line in REVIEW.read_text().splitlines():
        m = row.match(line)
        if not m or m.group(1) == " ":
            continue
        name, about, f = m.group(2), m.group(3).strip(), finds.get(m.group(4))
        value = f and value_at(f["path"], f["line"], f["var"], f["digest"])
        if not value:
            print(f"  {name}: no longer in {f['rel'] if f else '?'} as scanned; skipped")
            failed += 1
            continue
        remote = f".local/bin/femmed keys add {shlex.quote(name)} --about {shlex.quote(about)}"
        r = subprocess.run(["ssh", "-T", "-o", "BatchMode=yes", HOST, remote],
                           input=value, text=True, capture_output=True)
        if r.returncode == 0:
            done += 1
            print(f"  {name}: stored")
        else:
            failed += 1
            print(f"  {name}: the box said: {r.stderr.strip()[:200]}")
    print(f"{done} stored, {failed} not")


if __name__ == "__main__":
    {"scan": scan, "import": imports}.get(sys.argv[1] if len(sys.argv) > 1 else "", lambda: print(__doc__))()
