"""What the differential tests of the native write commands (`mem remember`, `mem confirm`, `mem refute`, `mem forget`, `mem restore`) share: one machine
(a git project, a store, a data folder) copied per case, run through `mem-py` and through the Rust binary, and
compared by exit code, output and every file under it (records as their canonical tagged form).
"""

from __future__ import annotations

import datetime
import json
import os
import re
import shutil
import stat
import subprocess
import sysconfig
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any

from memory_cli.core import frontmatter
from parity import yaml_canon
from parity.usage_parity import assert_same_outcomes
from support import process_mode
from support.waiting import wait_until

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

REMOVE_LIMIT = 30.0  # seconds a detached start may keep a folder of its call
MEM_NAME = "mem.exe" if os.name == "nt" else "mem"  # Windows starts a program by its suffix
LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")


def place_launcher(folder: Path, launcher: Path = LAUNCHER) -> None:
    """Lays `launcher` (the `mem-py` the binary hands over to) beside the Rust binary in `folder`. `MEM_IMPL=rust-only`
    lays out nothing, so a test that only passes through Python fails there: it is not native."""
    if process_mode.handover_allowed():
        shutil.copy2(launcher, folder)


def write_launcher(target: Path, text: str) -> None:
    """A stub `mem-py` (a script) at `target`; `MEM_IMPL=rust-only` writes none, as `place_launcher` copies none."""
    if process_mode.handover_allowed():
        target.write_text(text, encoding="utf-8", newline="\n")
        target.chmod(0o755)


def drop_launcher(folder: Path) -> None:
    """Removes the `mem-py` beside the binary. Strict where hand-overs are allowed (a missing one is a broken
    precondition); `MEM_IMPL=rust-only` laid none out."""
    (folder / "mem-py").unlink(missing_ok=not process_mode.handover_allowed())


TODAY = datetime.date(2026, 12, 6)
NOW = "1796544000"  # 2026-12-06T08:00:00Z
PINNED_STAMP = "2026-12-06T08:00:00Z"
# what each run leaves: the records' canonical forms differ in bytes (not in types) only where `yaml::dump` documents it
BYTE_RATE: dict[str, int] = {"bytes": 0, "types": 0}
IGNORED = {"memory-write.lock"}
# Python stamps the undo marker of `restore` with the real clock, which `MEM_TEST_CLOCK` does not pin
RESTORE_STAMP = re.compile(rb'("t": ")[^"]*(", "action": "restore")')
# What a restore writes, in the key order of Python's `journal.undo_marker_line`
RESTORE_MARKER = re.compile(
    r'\{"t": "\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "action": "restore", "handle": "[^"]*", "undone": "[^"]*"\}'
)


@dataclass
class Machine:
    root: Path
    env: dict[str, str] = field(default_factory=dict)

    @property
    def project(self) -> Path:
        return self.root / "home" / "proj"

    @property
    def store(self) -> Path:
        return self.root / "home" / "store"

    @property
    def data(self) -> Path:
        return self.root / "home" / "data"

    @property
    def elsewhere(self) -> Path:
        return self.root / "home" / "elsewhere"


@dataclass
class Call:
    args: list[str]
    env: dict[str, str] = field(default_factory=dict)
    where: str = "project"
    stdin: str | bytes | None = None


WHERE = {
    "project": "proj",
    "elsewhere": "elsewhere",
}  # any other `where` is a folder under the home

Run = tuple[int, str, str]


def pinned_env(machine: Machine) -> dict[str, str]:
    """The environment of the machine: the pins of the home, the store, the data folder and the clock."""
    return {
        "HOME": str(machine.root / "home"),
        "XDG_CONFIG_HOME": str(machine.root / "home" / "config"),
        "MEM_STORE": str(machine.store),
        "MEM_DATA": str(machine.data),
        "MEM_TODAY": TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": NOW,
        "PYTHONUTF8": "1",
    }


def init_project(machine: Machine) -> None:
    """The folders of the machine and a git project with one commit."""
    machine.elsewhere.mkdir(parents=True)
    machine.project.mkdir(parents=True)
    # No background auto-maintenance: its transient `maintenance.lock` races the per-case copy of the machine.
    git = [
        *("git", "-c", "user.name=t", "-c", "user.email=t@t"),
        *("-c", "maintenance.auto=false", "-c", "gc.auto=0", "-C", str(machine.project)),
    ]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "commit", "-q", "--allow-empty", "-m", "x"], check=True, capture_output=True
    )


def child_project(memories: dict[str, str], name: str = "child") -> Callable[[Path], None]:
    """Setup: a child project `proj/<name>` that holds `memories` (handle to file text) and is in the registry."""

    def setup(work: Path) -> None:
        folder = work / "home" / "proj" / name
        (folder / ".memory").mkdir(parents=True)
        for handle, text in memories.items():
            (folder / ".memory" / f"{handle}.md").write_bytes(text.encode("utf-8"))
        registry = work / "home" / "data" / "projects.json"
        known = json.loads(registry.read_text(encoding="utf-8")) if registry.exists() else {}
        known[name] = {"path": str(folder), "seen": "2026-12-01"}
        registry.parent.mkdir(parents=True, exist_ok=True)
        registry.write_text(json.dumps(known, indent=2) + "\n", encoding="utf-8", newline="\n")

    return setup


def _writable_then_retry(function, path, _error) -> None:
    Path(path).chmod(stat.S_IWRITE)
    function(path)


def remove_tree(path: Path) -> None:
    """`shutil.rmtree` that also deletes read-only files: Windows refuses them, and git writes its objects so."""
    shutil.rmtree(path, onexc=_writable_then_retry)


def _removed(path: Path) -> bool:
    try:
        remove_tree(path)
    except PermissionError:
        return False
    return True


def reset(machine: Machine, work: Path) -> Path:
    """A fresh copy of the machine at `work`; the same path every time within one test."""
    if work.exists():
        # Windows refuses to delete the working folder of a running process, such as a start an earlier call detached
        wait_until(lambda: _removed(work), timeout=REMOVE_LIMIT, message=f"{work} is still in use")
    shutil.copytree(machine.root, work, symlinks=True)
    return work


def environment(machine: Machine, work: Path, extra: dict[str, str]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    return env | {k: v.replace(str(machine.root), str(work)) for k, v in extra.items()}


def execute(command: list[str], machine: Machine, work: Path, calls: list[Call]) -> list[Run]:
    results = []
    for call in calls:
        done = subprocess.run(
            [*command, *call.args],
            # Bytes both ways: text mode would write `\r\n` for each `\n` on Windows (and reshape the byte count a
            # `PYTHONIOENCODING` case decodes) and would crash its reader thread on a stream that is not UTF-8.
            input=call.stdin.encode("utf-8") if isinstance(call.stdin, str) else call.stdin,
            capture_output=True,
            env=environment(machine, work, call.env),
            cwd=work / "home" / WHERE.get(call.where, call.where),
            check=False,
            timeout=120,
        )
        if str(command[0]) != str(LAUNCHER):
            print("PROBE", call.args[:3], done.returncode, repr(done.stdout.decode("utf-8", "replace")[:80]), repr(done.stderr.decode("utf-8", "replace").replace(str(work), "WORK")[:260]))
        results.append((
            done.returncode,
            _text(done.stdout).replace(str(work), "WORK"),
            _text(done.stderr).replace(str(work), "WORK"),
        ))
    return results


def _text(data: bytes) -> str:
    """What `subprocess.run(text=True, encoding="utf-8")` returned: universal newlines, but never a decode failure.
    `surrogateescape` keeps each invalid byte distinct, so two different streams never compare equal."""
    return data.decode("utf-8", errors="surrogateescape").replace("\r\n", "\n").replace("\r", "\n")


def snapshot(work: Path) -> dict[str, Any]:
    """Every file and folder under the machine (a folder made and left empty is a side effect too): records as
    their canonical tagged form, the rest as bytes; of `.git`, only the exclude file."""
    seen: dict[str, Any] = {}
    for path in sorted(work.rglob("*")):
        relative = path.relative_to(work)
        keep = relative.parts[-3:] == (".git", "info", "exclude")
        if ".git" in relative.parts and not keep:
            continue
        if path.is_dir():
            seen[relative.as_posix() + "/"] = "folder"
        elif path.is_file() and path.name not in IGNORED:
            seen[relative.as_posix()] = _content(path, relative)
    return seen


def _content(path: Path, relative: Path) -> Any:
    """A record as its canonical tagged form, the curation log with restore stamps masked, anything else as bytes."""
    # a case that closes a file on purpose: its mode is what the snapshot can say
    try:
        data = path.read_bytes()
    except PermissionError:
        return ("unreadable", path.stat().st_mode)
    if path.name == ".curation-log":
        return RESTORE_STAMP.sub(rb"\1MASKED\2", data)
    if path.suffix == ".md" and relative.parts[0] == "home" and path.name != "body.md":
        # a record the engine itself cannot read: its bytes are all there is to compare
        try:
            parts = frontmatter.split(data.decode("utf-8"))
        except UnicodeDecodeError:
            return data
        if parts is None:
            return None
        return (yaml_canon.load(parts.head, "safe"), parts.body, parts.bom, parts.eol, parts.close)
    return data


def _raw_bytes(path: Path) -> bytes | tuple[str, int]:
    """A file's bytes; a file closed on purpose has none to compare, so its mode stands for it (as in `_content`)."""
    try:
        return path.read_bytes()
    except PermissionError:
        return ("unreadable", path.stat().st_mode)


def raw(work: Path) -> dict[str, bytes | tuple[str, int]]:
    return {
        path.relative_to(work).as_posix(): _raw_bytes(path)
        for path in sorted(work.rglob("*.md"))
        if path.is_file() and ".git" not in path.relative_to(work).parts
    }


def restore_markers(work: Path) -> list[str]:
    """The restore markers in every `.curation-log` under the machine."""
    return [
        line
        for path in sorted(work.rglob(".curation-log"))
        for line in path.read_text("utf-8", errors="replace").splitlines()
        if '"action": "restore"' in line
    ]


def assert_real_stamps(before: list[str], after: list[str]) -> None:
    """Each marker a call wrote has the format of Python's `t`, and the real time: `MEM_TEST_CLOCK` pins none."""
    for line in (Counter(after) - Counter(before)).elements():
        assert RESTORE_MARKER.fullmatch(line), line
        assert f'"t": "{PINNED_STAMP}"' not in line, line


def _masked(files: dict[str, Any], mask: re.Pattern[bytes] | None) -> dict[str, Any]:
    if mask is None:
        return files
    return {
        name: mask.sub(b"*", data) if isinstance(data, bytes) else data
        for name, data in files.items()
    }


def assert_refused_alike(rust: Sequence[Run], python: Sequence[Run], names: Sequence[str]) -> None:
    """What a refusal keeps when the binary words it itself: status, empty stdout, a `mem: ` message with the values."""
    assert names, "a refusal that names nothing proves nothing: give the values it must name"
    assert len(rust) == len(python)
    for (code, out, err), (py_code, py_out, py_err) in zip(rust, python, strict=True):
        assert (code, out) == (py_code, py_out), (rust, python)
        assert py_err.startswith("mem: "), python
        assert err.startswith("mem: ") and "mem-py" not in err, rust
        assert all(name in err for name in names), (names, rust)


def assert_outcomes(
    lines: Sequence[Sequence[str]],
    rust: Sequence[Run],
    python: Sequence[Run],
    refused_naming: Sequence[str] | None,
) -> None:
    if refused_naming is None:
        assert_same_outcomes(lines, rust, python)
    else:
        assert_refused_alike(rust, python, refused_naming)


def compare(  # ruff: ignore[too-many-arguments]
    native: list[str],
    machine: Machine,
    tmp_path: Path,
    calls: list[Call],
    setup: Callable[[Path], None] | None = None,
    *,
    mask: re.Pattern[str] | None = None,
    mask_files: re.Pattern[bytes] | None = None,
    refused_naming: Sequence[str] | None = None,
) -> list[Run]:
    """`refused_naming`: Python refuses each call and the binary refuses it in its own words: the same exit status,
    stdout and files, a `mem: ` line on stderr that hands nothing over and names every one of these values.
    `mask`: text of the output (both streams) that differs by chance, such as a temporary file's random name.
    `mask_files`: bytes of the files that differ by chance, such as a wall-clock value (each match becomes `*`)."""
    outcomes = []
    for command in ([str(LAUNCHER)], native):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        before = raw(work)
        markers = restore_markers(work)
        results = execute(command, machine, work, calls)
        if mask is not None:
            results = [(code, mask.sub("*", out), mask.sub("*", err)) for code, out, err in results]
        assert_real_stamps(markers, restore_markers(work))
        outcomes.append((results, _masked(snapshot(work), mask_files), raw(work), before))
    (py_results, py_files, py_raw, before), (rs_results, rs_files, rs_raw, _) = outcomes
    # a line argparse refuses or helps keeps its properties, not its bytes (`usage_parity`)
    assert_outcomes([call.args for call in calls], rs_results, py_results, refused_naming)
    assert rs_files == py_files, {  # the files that differ, so a CI log on another OS says which
        name: (rs_files.get(name), py_files.get(name))
        for name in sorted(set(rs_files) | set(py_files))
        if rs_files.get(name) != py_files.get(name)
    }
    for name, text in py_raw.items():
        if text != before.get(name):
            BYTE_RATE["bytes" if rs_raw[name] == text else "types"] += 1
    return py_results
