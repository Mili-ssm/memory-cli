"""A process-level world for `mem-settle run` (Task 14 R2b): a store with memories, a fake `claude`, Python's entry and
the Rust binary started as processes on identical worlds, and a snapshot of everything a run leaves.

No monkeypatch reaches a Rust process, so the two sides see the same real clock and differ only where a run writes the
time: the run folder's name (`<stamp>-<pid>`), the clock prefix of a log line, `started`, `finished` and `at` of the
status, `last_apply` of the settle state. `snapshot` masks exactly those and nothing else. Paths are rewritten to
`<STATE>` and `<ROOT>` because each world lives in its own folder (and the settle state folder is named after a hash of
the store path).

The Rust binary sits in a small install of its own (`mem`, `mem-settle` and the `mem-py` launcher of this environment),
and every Python start of that install is logged by a `sitecustomize` on `PYTHONPATH`: `deferred_to_python` tells
whether the driver itself was handed to Python, which would make the parity vacuous."""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import sysconfig
import time
from dataclasses import dataclass
from pathlib import Path
from typing import NamedTuple

from memory_cli.core import resources
from memory_cli.settle import state as settle_state
from support import process_mode
from support.executables import WINDOWS, write_fake
from support.fakes.claude import FakeClaude
from support.isolation import child_basics

HOOK = (
    "import json, os, sys\n"
    "log = os.environ.get('MEM_TEST_START_LOG')\n"
    "if log:\n"
    "    with open(log, 'a', encoding='utf-8') as f:\n"
    "        f.write(json.dumps(sys.orig_argv[1:]) + '\\n')\n"
)
TIMEOUT = 180
STAMP = re.compile(r"\d{8}-\d{6}-\d+")
TEMP = re.compile(r"\.[A-Za-z0-9_]{6,8}\.tmp")  # the random name of a temporary file
CLOCK = re.compile(r"(?m)^\d\d:\d\d:\d\d ")
TIMES = re.compile(r'"(started|finished|at|last_apply)": [0-9][0-9.e+-]*|"t": "[0-9TZ:-]+"')
OLD = "Use the build cache for every release build."
NEW = "Use the build cache for every release build today."
OTHER = "Zebra migration windows differ per region."
IMPLS = ("py", "rs")


def record(claim: str, created: str = "2026-11-01") -> str:
    return f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: 1\nstatus: active\n---\n"


class Outcome(NamedTuple):
    code: int
    out: str
    err: str


@dataclass
class Install:
    """The binaries of the Rust side and the folder whose `sitecustomize` logs every Python start."""

    bin: Path
    hook: Path
    python_log: Path | None = None

    @property
    def settle(self) -> Path:
        return self.bin / ("mem-settle.exe" if WINDOWS else "mem-settle")


def install(folder: Path) -> Install:
    found = process_mode._rust_binaries()
    launcher = Path(sysconfig.get_path("scripts")) / "mem-py"
    if not launcher.is_file():
        raise RuntimeError(f"the launcher {launcher} is not installed in this environment")
    bin_dir = folder / "bin"
    bin_dir.mkdir(parents=True)
    for name in ("mem", "mem-settle"):
        shutil.copy2(found[name], bin_dir / name)
    shutil.copy2(launcher, bin_dir / "mem-py")
    hook = folder / "hook"
    hook.mkdir()
    (hook / "sitecustomize.py").write_text(HOOK, encoding="utf-8", newline="\n")
    return Install(bin_dir, hook)


def deferral_install(folder: Path, log: Path) -> Install:
    """An install whose Python is a script that only records its arguments and exits 97: a call the binary hands over
    ends as 97 and leaves its arguments in `log`, so a test can tell a deferral (and that nothing was written before
    it) from a run. On POSIX it holds what a native run reads: `mem`, the launcher naming that Python and the engine's
    brief; on Windows the binary reads none of it and hands every `run` to the `python.exe` beside it."""
    found = process_mode._rust_binaries()
    bin_dir, site = folder / "bin", folder / "lib" / "python3.99" / "site-packages"
    bin_dir.mkdir(parents=True)
    if WINDOWS:
        write_fake(
            bin_dir,
            "python",
            f"import sys\nopen({str(log)!r}, 'a').write(' '.join(sys.argv[1:]) + '\\n')\nsys.exit(97)\n",
        )
    else:
        python = bin_dir / "python"
        python.write_text(
            f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{log}"\nexit 97\n', encoding="utf-8", newline="\n"
        )
        python.chmod(0o755)
        launcher = bin_dir / "mem-py"
        launcher.write_text(f"#!{python}\n", encoding="utf-8", newline="\n")
        launcher.chmod(0o755)
    for name in ("mem", "mem-settle"):
        shutil.copy2(found[name], bin_dir / found[name].name)
    package = Path(resources.__file__).resolve().parents[1]
    for part in ("__init__.py", "core/resources.py", "synthesize/briefs/settle-brief.md"):
        target = site / "memory_cli" / part
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(package / part, target)
    return Install(bin_dir, folder, log)


@dataclass
class World:
    root: Path
    impl: str
    tools: Install
    store: Path
    memories: Path
    state: Path
    fake: FakeClaude
    env: dict[str, str]

    @property
    def starts(self) -> list[list[str]]:
        """The Python starts of this world (the engine's and the fake `claude`'s), one argv each."""
        log = self.root / "starts.log"
        if not log.exists():
            return []
        return [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]

    @property
    def deferred_to_python(self) -> bool:
        """The driver itself was started in Python (a `mem` child may be: that is not a deferral of the driver)."""
        return any("mem-settle" in start for start in self.starts)

    @property
    def command(self) -> list[str]:
        if self.impl == "py":
            return resources.mem_command("mem-settle")
        return [str(self.tools.settle)]

    def run(self, *args: str, env: dict[str, str] | None = None) -> Outcome:
        extra = {"MEM_IMPL": "python"} if self.impl == "py" else {}
        done = subprocess.run(
            [*self.command, *args],
            env={**self.env, **extra, **(env or {})},
            capture_output=True,
            text=True,
            check=False,
            timeout=TIMEOUT,
            cwd=self.root,
        )
        return Outcome(done.returncode, done.stdout, done.stderr)

    def start(self, *extra: str, env: dict[str, str] | None = None) -> Outcome:
        """`mem-settle run` for this world's store and fake `claude`."""
        return self.run(
            "run", "--store", str(self.store), "--claude", str(self.fake.binary), *extra, env=env
        )

    def status_of(self, *args: str) -> Outcome:
        return self.run(*args, "--store", str(self.store))


def make(
    root: Path,
    impl: str,
    tools: Install,
    records: dict[str, str] | None = None,
    judged: list[str] | None = None,
) -> World:
    """A store with `records` (handle: file text) and the handles in `judged` already settled."""
    store, home, data = root / "store", root / "home", root / "data"
    folder = store / "memories"
    folder.mkdir(parents=True)
    home.mkdir()
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for handle, text in (records or {}).items():
        (folder / f"{handle}.md").write_text(text, encoding="utf-8", newline="\n")
    state = {"judged": judged or [], "last_apply": None, "acked": 0, "offered": None}
    (folder / ".settle-state.json").write_text(json.dumps(state), encoding="utf-8", newline="\n")
    fake = FakeClaude(root / "fake")
    fake.folder.mkdir()
    fake.install()
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "MEM_DATA": str(data),
        "XDG_CONFIG_HOME": str(root / "cfg"),
        "TZ": "UTC",
        "PYTHONPATH": str(tools.hook),
        "MEM_TEST_START_LOG": str(root / "starts.log"),
        "FAKE_CLAUDE_PLAN": str(fake.plan_file),
        "FAKE_CLAUDE_COUNT": str(fake.count_file),
        "FAKE_CLAUDE_LOG": str(fake.log_file),
    }
    state_dir = settle_state.settle_dir(data, store)
    return World(root, impl, tools, store, folder, state_dir, fake, env)


def both(
    tmp_path: Path,
    tools: Install,
    records: dict[str, str] | None = None,
    judged: list[str] | None = None,
) -> tuple[World, World]:
    """The same world twice: Python's side and the Rust side."""
    return tuple(  # pyright: ignore[reportReturnType]
        make(tmp_path / impl, impl, tools, records, judged) for impl in IMPLS
    )


def seeded(tmp_path: Path, tools: Install, *, pair: bool = True) -> tuple[World, World]:
    """An old memory already judged and a new look-alike (when `pair`) or an unrelated new one."""
    new = record(NEW if pair else OTHER, "2026-11-16")
    return both(tmp_path, tools, {"old-one": record(OLD), "new-one": new}, ["old-one"])


def verdicts(decision: str = "supersede") -> dict:
    """A session step that judges every pair of `pairs.json` as `decision`."""
    py = (
        "pairs = json.load(open('pairs.json'))\n"
        f"json.dump([{{'a': p['a'], 'b': p['b'], 'decision': {decision!r}, 'reason': 'r'}} for p in pairs],"
        " open('verdicts.json', 'w'))"
    )
    return {"py": py, "result": "2"}


def norm(world: World, text: str) -> str:
    text = text.replace(str(world.state), "<STATE>").replace(str(world.root), "<ROOT>")
    return TEMP.sub(".<rand>.tmp", CLOCK.sub("<T> ", STAMP.sub("<RUN>", text)))


def masked(world: World, data: bytes) -> str:
    shown = norm(world, data.decode("latin-1"))
    return TIMES.sub(lambda m: f'"{m.group(1) or "t"}": <t>', shown)


def tree(world: World, folder: Path) -> dict[str, tuple[str, int | None, str | None]]:
    """Every entry under `folder`: kind, POSIX permission bits and masked content, by masked relative path."""
    out: dict[str, tuple[str, int | None, str | None]] = {}
    if not folder.exists():
        return out
    for path in [folder, *sorted(folder.rglob("*"))]:
        info = path.lstat()
        mode = stat.S_IMODE(info.st_mode)
        name = STAMP.sub("<RUN>", path.relative_to(folder).as_posix())
        if path.is_symlink():
            out[name] = ("link", None, norm(world, os.readlink(path)))
        elif path.is_dir():
            out[name] = ("dir", mode, None)
        else:
            out[name] = ("file", mode, masked(world, path.read_bytes()))
    return out


def calls(world: World) -> list[dict]:
    """What the fake `claude` recorded, with the world's paths and the run folder's name masked."""
    found = []
    for call in world.fake.calls:
        call["env"].pop("MEM_IMPL", None)
        found.append(json.loads(norm(world, json.dumps(call))))
    return found


def snapshot(world: World, outcome: Outcome | None = None) -> dict:
    """The outcome of a call, the settle state (every run folder), the store and the fake's calls."""
    shown = None
    if outcome is not None:
        shown = (outcome.code, norm(world, outcome.out), norm(world, outcome.err))
    return {
        "outcome": shown,
        "state": tree(world, world.state),
        "store": tree(world, world.store),
        "calls": calls(world),
    }


def status(world: World) -> dict:
    return json.loads((world.state / "status.json").read_text(encoding="utf-8"))


def recent(seconds: float, window: float = 600.0) -> bool:
    return abs(time.time() - seconds) < window
