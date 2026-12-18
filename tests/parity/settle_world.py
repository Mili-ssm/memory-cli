"""What only `mem-settle` tests need on top of `parity/driver_world.py`: memories and their settle state, the
arguments of `run`, `status` and `ack`, the status file, a session step that judges every pair, and an install whose
Python only records its arguments (a deferral shows as exit 97)."""

from __future__ import annotations

import json
import shutil
import time
from pathlib import Path

from memory_cli.core import resources
from memory_cli.settle import state as settle_state
from parity import driver_world as dw
from parity.write_cli_world import write_launcher
from support import process_mode
from support.executables import WINDOWS, write_fake
from support.fakes.claude import FakeClaude

ENTRY = "mem-settle"
OLD = "Use the build cache for every release build."
NEW = "Use the build cache for every release build today."
OTHER = "Zebra migration windows differ per region."


def record(claim: str, created: str = "2026-11-01") -> str:
    return f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: 1\nstatus: active\n---\n"


def deferral_install(folder: Path, log: Path) -> dw.Install:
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
        write_launcher(bin_dir / "mem-py", f"#!{python}\n")
    for name in ("mem", ENTRY):
        shutil.copy2(found[name], bin_dir / found[name].name)
    package = Path(resources.__file__).resolve().parents[1]
    for part in ("__init__.py", "core/resources.py", "synthesize/briefs/settle-brief.md"):
        target = site / "memory_cli" / part
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(package / part, target)
    return dw.Install(bin_dir, folder, log)


class World(dw.World):
    @property
    def memories(self) -> Path:
        return self.store / "memories"

    def start(self, *extra: str, env: dict[str, str] | None = None) -> dw.Outcome:
        """`mem-settle run` for this world's store and fake `claude`."""
        return self.run(
            "run", "--store", str(self.store), "--claude", str(self.fake.binary), *extra, env=env
        )

    def status_of(self, *args: str) -> dw.Outcome:
        return self.run(*args, "--store", str(self.store))


def make(
    root: Path,
    impl: str,
    tools: dw.Install,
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
    env = dw.environment(root, tools, fake)
    return World(root, impl, ENTRY, tools, store, settle_state.settle_dir(data, store), fake, env)


def both(
    tmp_path: Path,
    tools: dw.Install,
    records: dict[str, str] | None = None,
    judged: list[str] | None = None,
) -> tuple[World, World]:
    """The same world twice: Python's side and the Rust side."""
    return tuple(  # pyright: ignore[reportReturnType]
        make(tmp_path / impl, impl, tools, records, judged) for impl in dw.IMPLS
    )


def seeded(tmp_path: Path, tools: dw.Install, *, pair: bool = True) -> tuple[World, World]:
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


def status(world: dw.World) -> dict:
    return json.loads((world.state / "status.json").read_text(encoding="utf-8"))


def recent(seconds: float, window: float = 600.0) -> bool:
    return abs(time.time() - seconds) < window
