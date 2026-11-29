"""Bundle past Claude chats into the manual topic headers via dense embeddings.

Run with the venv that has fastembed:  ~/.local/state/femme/.venv/bin/python -I topic-index-dense.py
Headers (editable): ~/.local/state/femme/topic-headers.json
Outputs: reports/chats-by-topic.md and .json (uuid -> header + score).
Everything is local; only the model is downloaded once, no chat text leaves the box.
"""
import json, os, re, sys, time
from collections import defaultdict

import numpy as np
from fastembed import TextEmbedding

HOME = os.path.expanduser("~")
BASE = os.path.join(HOME, ".claude/projects")
HEADERS = os.path.join(HOME, ".local/state/femme/topic-headers.json")
OUT_MD = os.path.join(HOME, ".local/state/femme/reports/chats-by-topic.md")
OUT_JSON = os.path.join(HOME, ".local/state/femme/reports/chats-by-topic.json")
OVR = os.path.join(HOME, ".local/state/femme/topic-overrides.json")
MODEL = "sentence-transformers/all-MiniLM-L6-v2"
CUTOFF_DAYS = 120
WEAK = 0.25  # cosine below this is flagged as a weak match


def first_user(o):
    m = o.get("message")
    if isinstance(m, dict):
        c = m.get("content")
        if isinstance(c, str):
            return c
        if isinstance(c, list):
            for p in c:
                if isinstance(p, dict) and p.get("type") == "text":
                    return p.get("text", "")
    return ""


def read_session(path):
    cwd = ""; custom = ""; ai = ""; msgs = []; asst = []
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            for line in f:
                if not line.startswith("{"):
                    continue
                try:
                    o = json.loads(line)
                except Exception:
                    continue
                if not cwd and o.get("cwd"):
                    cwd = o["cwd"]
                if o.get("customTitle"):
                    custom = o["customTitle"]
                elif o.get("aiTitle") and not ai:
                    ai = o["aiTitle"]
                if o.get("type") == "user" and len(msgs) < 12:
                    t = first_user(o).strip()
                    if t and not t.startswith("<"):
                        msgs.append(t)
                elif o.get("type") == "assistant" and len(asst) < 6:
                    # the replies restate what the chat is about, which helps a vague opener
                    t = first_user(o).strip()
                    if t and not t.startswith("<"):
                        asst.append(t)
    except Exception:
        return None
    if not cwd and not msgs:
        return None
    text = " ".join(msgs + asst)[:6000]
    title = custom or ai or (msgs[0][:120] if msgs else "")
    return cwd, title, text


def pin(uuid, hid):
    ov = json.load(open(OVR, encoding="utf-8")) if os.path.exists(OVR) else {}
    if hid == "-":  # unpin
        ov.pop(uuid, None)
        json.dump(ov, open(OVR, "w", encoding="utf-8"), indent=1)
        print(f"unpinned {uuid}")
        return
    headers = json.load(open(HEADERS, encoding="utf-8"))
    ids = {h["id"] for h in headers}
    if hid not in ids:
        print("unknown header id; choose one of:", ", ".join(sorted(ids)))
        sys.exit(2)
    ov[uuid] = hid
    json.dump(ov, open(OVR, "w", encoding="utf-8"), indent=1)
    print(f"pinned {uuid} -> {hid}  ({OVR})")


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "--pin":
        return pin(sys.argv[2], sys.argv[3])
    headers = json.load(open(HEADERS, encoding="utf-8"))
    ids = {h["id"] for h in headers}
    labels = {h["id"]: h["label"] for h in headers}
    overrides = {}
    if os.path.exists(OVR):
        try:
            overrides = json.load(open(OVR, encoding="utf-8"))
        except Exception:
            overrides = {}
    elif not os.path.exists(OVR):
        json.dump({}, open(OVR, "w", encoding="utf-8"))
    rows = []
    cut = time.time() - CUTOFF_DAYS * 86400
    for proj in sorted(os.listdir(BASE)):
        pdir = os.path.join(BASE, proj)
        if not os.path.isdir(pdir):
            continue
        for fn in os.listdir(pdir):
            if not fn.endswith(".jsonl"):
                continue
            p = os.path.join(pdir, fn)
            try:
                mt = os.path.getmtime(p)
            except OSError:
                continue
            if mt < cut:
                continue
            r = read_session(p)
            if not r:
                continue
            cwd, title, text = r
            rows.append(dict(uuid=fn[:-6], cwd=cwd, title=title, text=text, mtime=mt))

    def doc_text(r):
        tail = "/".join([s for s in r["cwd"].split("/") if s][-2:])
        return f"{r['title']}\n{r['text']}\n{cwd_words(tail)}".strip()

    def head_text(h):
        return f"{h['label']}. {h.get('desc', '')} {h['words']}"

    model = TextEmbedding(model_name=MODEL)
    hv = np.vstack([np.asarray(v) for v in model.embed([head_text(h) for h in headers])])
    dv = np.vstack([np.asarray(v) for v in model.embed([doc_text(r) for r in rows])])
    hv /= np.linalg.norm(hv, axis=1, keepdims=True) + 1e-9
    dv /= np.linalg.norm(dv, axis=1, keepdims=True) + 1e-9
    sims = dv @ hv.T  # rows x headers

    for i, r in enumerate(rows):
        if r["cwd"].startswith("/tmp"):
            r["header"] = "scratch"
            r["label"] = next((h["label"] for h in headers if h["id"] == "scratch"), "Scratch / tests")
            r["score"] = 1.0
            continue
        j = int(np.argmax(sims[i]))
        r["header"] = headers[j]["id"]
        r["label"] = headers[j]["label"]
        r["score"] = float(sims[i][j])

    # manual pins win over the model
    for r in rows:
        hid = overrides.get(r["uuid"])
        if hid in ids:
            r["header"] = hid
            r["label"] = labels[hid]
            r["score"] = 1.0
            r["override"] = True

    groups = defaultdict(list)
    for r in rows:
        groups[r["header"]].append(r)
    for g in groups.values():
        g.sort(key=lambda r: r["mtime"], reverse=True)
    order = sorted(groups.items(), key=lambda kv: len(kv[1]), reverse=True)

    print(f"{len(rows)} chats -> {len(groups)} headers (dense: {MODEL})\n")
    for hid, g in order:
        print(f"{len(g):4d}  {g[0]['label']}")
    weak = sum(1 for r in rows if r["score"] < WEAK and not r["cwd"].startswith("/tmp"))
    print(f"\n{weak} real chats score < {WEAK} (weak match)")
    for key in ("tinkertech", "experimental", "femme", "claude", "selfserve-platform", "personal"):
        if key in groups:
            print(f"\n-- {groups[key][0]['label']} --")
            for r in groups[key][:4]:
                print(f"   {r['score']:.2f}  {(r['title'] or '(untitled)')[:66]}  [{r['cwd']}]")
    weakrows = sorted(
        (r for r in rows
         if not r["cwd"].startswith("/tmp") and r["score"] < WEAK and not r.get("override")),
        key=lambda r: r["score"])[:25]
    if weakrows:
        print("\nweak matches (pin: --pin <uuid> <header-id>):")
        for r in weakrows:
            print(f"  {r['uuid']}  {r['header']:<20} {r['score']:.2f}  {(r['title'] or '(untitled)')[:54]}")

    os.makedirs(os.path.dirname(OUT_MD), exist_ok=True)
    md = ["# Chats by topic (dense vector index)", "",
          f"{len(rows)} chats, {len(groups)} headers. Model {MODEL}.", ""]
    for hid, g in order:
        md.append(f"## {g[0]['label']} ({len(g)})")
        for r in g:
            when = time.strftime("%Y-%m-%d", time.localtime(r["mtime"]))
            md.append(f"- {when}  {r['title'] or '(untitled)'}  — `{r['cwd']}`  ({r['score']:.2f}, {r['uuid'][:8]})")
        md.append("")
    open(OUT_MD, "w", encoding="utf-8").write("\n".join(md))
    json.dump({"generated": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
               "model": MODEL, "headers": headers,
               "chats": [{"uuid": r["uuid"], "cwd": r["cwd"], "title": r["title"],
                          "header": r["header"], "label": r["label"], "score": round(r["score"], 3),
                          "override": bool(r.get("override"))}
                         for r in rows]},
              open(OUT_JSON, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print("\nwrote", OUT_MD)
    print("wrote", OUT_JSON)


def cwd_words(tail):
    return " ".join(re.findall(r"[a-z0-9]+", tail.lower()))


if __name__ == "__main__":
    main()
