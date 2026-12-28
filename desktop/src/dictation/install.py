"""Puts Duyu-small on this computer when it is not there yet, then becomes its server.

  python3 -c install.py <dir> <int8|q4|fp32> <tr|en|mix|auto> <port> <source of server.py>

Run by the desktop's Dictation switch, with any Python 3 and nothing but its standard library.
<dir> gets two folders, both built beside their final name and renamed when complete, so an
interrupted download never looks installed: `model-*`, the few files of the Hugging Face repository
the chosen precision needs (57 MB for int8), at a pinned revision and checked by SHA-256, and
`venv-*`, a Python with PACKAGES. A last line starting with "femme: " is why it failed, for the user.
"""
import ctypes
import fcntl
import hashlib
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

REPO = "https://huggingface.co/KaanAydinli/Duyu-small/resolve/"
REVISION = "a9aa79751ea6e99c1e035fcb056318d5c1b67f13"
# numpy and onnxruntime both have wheels for Python 3.12 to 3.14 (onnxruntime has none for 3.15)
PACKAGES = ["numpy==2.5.5", "onnxruntime==1.32.0", "sentencepiece==0.2.3"]
PYTHONS = ["3.14", "3.13", "3.12"]
FILES = {
    "LICENSE": "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
    "duyu_small/__init__.py": "c754f9118e6a68568ae3c00adece21140aa467aadfb9647f4c3bc8f47d6b9bf8",
    "duyu_small/audio.py": "3257b5507af4b055d29dcb4e1004d87c3c48965221299d970ae7a16437188b8e",
    "duyu_small/decode.py": "3c35bccbdf97b29f0d0a66184f18a48a46eebc5cc1c71499b769b624ab2437d2",
    "duyu_small/features.py": "52c4df89b25d36e35fb123a2d853396995db539ebdd8e8eda7328147f51b7a01",
    "duyu_small/model.py": "12d39ca6bcc0aeb722f10d1716357bc32eb0a3b99f2246099f23db3b66b39027",
    "engine.json": "66a661f4234fadac70d6e7910fd700be6307f2c2691563ff75553bb3c357b7dc",
    "fbank.npz": "6d4f916ae5e170a56f73fc95f8f63b02e1d73c81b62cfd823609da9603bc7ad6",
    "passes.npz": "feacbb3296889a175d274d0e7e5f7fcb019811d51e083ce8f6209e03af0115a2",
    "spm.model": "3e2367ec7844d3ea222819bcb51a48068ae0169ef15e6b32d6cc57054b6e1205",
}
GRAPHS = {
    "int8": {
        "decoder": "d580c32ccfaeaf45439f8eaff6908181b3568d818a3b6c12658545ce0364cab6",
        "encoder_pass": "2a43a3bd75ee7da8796f9c41e5b41a00f7a9518907f65c210ca9a76f2eff22bd",
        "encoder_post": "c0600b87e63596f60140c84c64836b9b40db9f3d10add2aab2067bb338b2bd03",
        "encoder_pre": "4953211efcf5ac624be5a78f7d5a8871355c0e0c5c78c7b4de554730c023274c",
    },
    "q4": {
        "decoder": "431fe35935bdc90ad620eaf30d8d4660f5f62489021be29d78f62b89dfd2089d",
        "encoder_pass": "5829766e2e6e4e1fe15dea896b26cadef948feffc528aff2492e48a99a3658c4",
        "encoder_post": "82eedef57a864f20af3f4e86d6379f28b0e02156166d99ecf354eb91e20d16b8",
        "encoder_pre": "d46f4b3748e1b41776464ee347c0932f7b2ea54403ecf9045dc3af430743f3ec",
    },
    "fp32": {
        "decoder": "52dbf15a43b56eb5e231ce84c6114d6901866937148e2fda1670dff8637193b4",
        "encoder_pass": "5991715df44a26a37b1fede2feacc3cc40e6d9483503d72a8276374ac32f6b2f",
        "encoder_post": "fa950c33bd5b4bbb4f45dbe0198f92c94524936e3e1f5621b9e9af07d72d8fb9",
        "encoder_pre": "d7ae7afa00951c6701ed49f4baa00696552f53fc0292dbaa6a3e44778cb5d318",
    },
}


def say(line: str) -> None:
    print(line, flush=True)


def stop(why: str) -> None:
    say(f"femme: {why}")
    sys.exit(1)


def run(*args: object) -> None:
    """A command that ends with this process (the switch kills it), its output in the log."""
    subprocess.run(
        [str(a) for a in args],
        check=True,
        stdin=subprocess.DEVNULL,
        preexec_fn=lambda: ctypes.CDLL(None).prctl(1, signal.SIGKILL),  # PR_SET_PDEATHSIG
    )


def fetch(name: str, sha256: str, to: Path) -> None:
    to.parent.mkdir(parents=True, exist_ok=True)
    seen, got, told = hashlib.sha256(), 0, 0
    with urllib.request.urlopen(f"{REPO}{REVISION}/{name}", timeout=30) as r, to.open("wb") as f:
        while part := r.read(1 << 16):
            f.write(part)
            seen.update(part)
            got += len(part)
            if got - told >= 5_000_000:  # a slow download is seen to move
                told = got
                say(f"{name}: {got // 1_000_000} MB")
    if seen.hexdigest() != sha256:
        stop(f"the download of {name} is damaged; switch Dictation off and on to try again")
    say(f"{name}: done")


def get_model(part: Path, quant: str) -> None:
    graphs = {f"{quant}/{name}.onnx": sha for name, sha in GRAPHS[quant].items()}
    for name, sha256 in {**FILES, **graphs}.items():
        fetch(name, sha256, part / name)


def program(*names: str) -> "str | None":
    """The first of these on PATH, or where a desktop's shorter PATH misses it."""
    home = Path.home()
    more = [home / ".local/bin", home / ".cargo/bin", "/usr/local/bin", "/usr/bin"]
    path = os.pathsep.join([os.environ.get("PATH", ""), *map(str, more)])
    return next(filter(None, (shutil.which(n, path=path) for n in names)), None)


def get_venv(part: Path) -> None:
    python = part / "bin/python"
    if uv := program("uv"):
        # uv brings a Python of its own when the computer has none of these
        wanted = f">={PYTHONS[-1]},<3.{int(PYTHONS[0][2:]) + 1}"
        run(uv, "--no-config", "venv", "--python", wanted, part)
        run(uv, "--no-config", "pip", "install", "--only-binary", ":all:", "--python", python, *PACKAGES)
        return
    base = program(*(f"python{v}" for v in PYTHONS))
    if not base:
        stop(f"dictation needs uv, or one of Python {', '.join(PYTHONS)}")
    run(base, "-I", "-m", "venv", part)
    run(python, "-I", "-m", "pip", "install", "--only-binary", ":all:", *PACKAGES)


def works(venv: Path) -> bool:
    """False too when the Python it was made from has been updated away."""
    check = [venv / "bin/python", "-I", "-c", "import numpy, onnxruntime, sentencepiece"]
    try:
        return subprocess.run(check, stderr=subprocess.DEVNULL).returncode == 0
    except OSError:
        return False


def install(root: Path, model: Path, venv: Path, quant: str) -> None:
    root.mkdir(parents=True, exist_ok=True)
    with (root / ".lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)  # a second FEMME waits for the first one's download
        for left in root.glob(".part-*"):
            shutil.rmtree(left, ignore_errors=True)
        for final, get in [(venv, get_venv), (model, lambda p: get_model(p, quant))]:
            if works(venv) if final == venv else model.is_dir():
                continue
            part = Path(tempfile.mkdtemp(prefix=".part-", dir=root)) / final.name
            get(part)
            shutil.rmtree(final, ignore_errors=True)
            part.rename(final)
            part.parent.rmdir()


def main() -> None:
    root, quant, lang, port, server = Path(sys.argv[1]).absolute(), *sys.argv[2:6]
    if quant not in GRAPHS:
        stop(f"FEMME_DICTATION_QUANT is {quant!r}, not one of {', '.join(GRAPHS)}")
    model = root / f"model-{REVISION[:8]}-{quant}"
    venv = root / f"venv-{hashlib.sha256(' '.join(PACKAGES).encode()).hexdigest()[:8]}"
    if not (model.is_dir() and works(venv)):
        say(f"installing the speech model in {root}")
        try:
            install(root, model, venv, quant)
        except subprocess.CalledProcessError as e:
            stop(f"the speech model's Python could not be set up ({Path(e.cmd[0]).name} failed)")
        except OSError as e:  # no network, a stalled download, a full disk
            stop(f"the speech model could not be installed: {getattr(e, 'reason', None) or e}")
    python = str(venv / "bin/python")
    os.execv(python, [python, "-I", "-c", server, str(model), port, quant, lang])


main()
