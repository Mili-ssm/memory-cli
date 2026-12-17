"""The native `mem hook session-start-sync`, `mem hook pre-compact` and `mem hook session-end` (Task 11d of the Rust
port plan).

Both start a detached child through the interpreter of the sibling `mem-py` launcher, as Python's `detached.start`
does (`<python> -P -m memory_cli [--bin ENTRY] ARGS`, `child_env`). A fake interpreter records what it was started
with; Python is run with its `sys.executable` set to that interpreter. The exit code, the output, the argument list,
the working folder, the whole environment, the standard input and the files left in the data folder of each start are
compared with what Python does. A call the binary hands over (Codex, the sandbox, a pinned protocol, an interpreter it cannot learn) must
start nothing and fail on the missing `mem-py` of a lone binary. The starts run on POSIX only (a fake interpreter
script records them); on Windows the binary cannot learn the interpreter (`mem-py.exe` is a trampoline), so a call that
needs a start goes to Python and the others stay native. Skipped when the launcher is missing.
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sys
import sysconfig
import time
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import pytest
from memory_cli.core.resources import PACKAGE_DIR
from memory_cli.session import handoff
from parity.write_cli_world import MEM_NAME, drop_launcher, place_launcher, write_launcher

if TYPE_CHECKING:
    from collections.abc import Mapping

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the starts are recorded by a fake interpreter, a POSIX script"
)
WINDOWS = pytest.mark.skipif(os.name != "nt", reason="the hand-over of a start is Windows-only")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
SYNC = ["hook", "session-start-sync"]
PRE = ["hook", "pre-compact"]
# What a start records: the standard input first (bytes), then the text, whose last line says the child is done.
BODY = (
    'cat > "$(dirname "$0")/seen-stdin.bin"; echo "args: $*"; echo "cwd: $(pwd)"; '
    "env | sort | grep -Ev '^(_|PWD|OLDPWD|SHLVL)='; echo end"
)
# Python's entry with its interpreter swapped for the recorder: the children it starts are the recorder's.
PYTHON_ENTRY = (
    "import sys; sys.executable = sys.argv[1]; "
    "from memory_cli.launcher import main; sys.exit(main(sys.argv[2:]))"
)
STAMP = re.compile(rb'"t": "[^"]*"')  # the hook log stamps the real clock
ACCEPTED = [
    "",
    "1",
    " 2",
    "+2",
    "02",
    "0_2",
    "2\t",
]  # `int()` reads them as a revision Python serves
REFUSED = [
    "x",
    "3",
    "0",
    "2_",
    "-2",
]  # Python exits 78 on them: so does the binary, starting nothing
GRACE = 0.5  # how long a start that must NOT happen is waited for


def install(folder: Path, binary: Path, *, package: bool = True, script: str | None = None) -> Path:
    """The binary beside a `mem-py` whose interpreter is a script recording its start in `folder/seen.txt`."""
    folder.mkdir(parents=True)
    shutil.copy2(binary, folder / "mem")
    interpreter = folder / "fake-python"
    interpreter.write_text(
        script or f'#!/bin/sh\n{{ {BODY}; }} > "{folder / "seen.txt"}"\n', newline="\n"
    )
    interpreter.chmod(interpreter.stat().st_mode | stat.S_IXUSR)
    write_launcher(folder / "mem-py", f"#!{interpreter}\n")
    if package:
        core = (
            folder.parent / "lib" / "python3.12" / "site-packages" / "memory_cli" / "core"
        ).resolve()
        core.mkdir(parents=True)
        (core / "resources.py").write_text("", newline="\n")
        (core.parent / "__init__.py").write_text("", newline="\n")
    return folder / "mem"


def site_of(folder: Path) -> Path:
    return (folder.parent / "lib" / "python3.12" / "site-packages").resolve()


def environment(root: Path, extra: Mapping[str, str | None]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("MEM_", "CLAUDE_"))}
    env |= {
        "HOME": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "share"),
        "MEM_DATA": str(root / "data"),
    }
    if os.name == "nt":  # no write may leave the test root through the profile folders
        env |= {
            "USERPROFILE": str(root / "home"),
            "APPDATA": str(root / "home" / "AppData" / "Roaming"),
            "LOCALAPPDATA": str(root / "home" / "AppData" / "Local"),
        }
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def call(command: list[str], args: list[str], root: Path, stdin: str = "", **env: str | None):
    return subprocess.run(
        [*command, *args],
        input=stdin.encode(),
        capture_output=True,
        env=environment(root, env),
        cwd=root,
        check=False,
        timeout=60,
    )


def started(folder: Path, seconds: float = 5) -> str | None:
    """What the detached child recorded, once it has finished; None when it never ran within `seconds`."""
    seen = folder / "seen.txt"
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if seen.is_file() and seen.read_text(encoding="utf-8").endswith("end\n"):
            return seen.read_text(encoding="utf-8")
        time.sleep(0.02)
    return None


def assert_nothing_started(folder: Path) -> None:
    """Absence is only proven by waiting: a child that was started takes a moment to leave its record."""
    assert started(folder, GRACE) is None
    assert not (folder / "seen.txt").exists()


class Run(NamedTuple):
    """What one implementation did: its answer, the child it started, and what it left in the data folder."""

    code: int
    out: bytes
    err: bytes
    child: str | None
    child_stdin: bytes | None
    data: dict[str, bytes]


def observe(
    command: list[str], rig, args: list[str], stdin: str, child: bool, **env: str | None
) -> Run:
    """Runs `command` on a clean slate and reports it; the paths of the rig are named the same for both sides."""
    folder, _, root = rig
    for name in ("seen.txt", "seen-stdin.bin"):
        (folder / name).unlink(missing_ok=True)
    shutil.rmtree(root / "data", ignore_errors=True)
    done = call(command, args, root, stdin, **env)
    text = started(folder, 5 if child else GRACE)
    if text is not None:
        for path in (site_of(folder), PACKAGE_DIR.parent):
            text = text.replace(str(path), "<site>")
    seen_stdin = folder / "seen-stdin.bin"
    data = {
        path.relative_to(root / "data").as_posix(): STAMP.sub(b'"t": 0', path.read_bytes())
        for path in sorted((root / "data").rglob("*"))
        if path.is_file()
    }
    return Run(
        done.returncode,
        done.stdout,
        done.stderr,
        text,
        seen_stdin.read_bytes() if seen_stdin.is_file() else None,
        data,
    )


def both(rig, args: list[str], stdin: str = "", *, child: bool = True, **env: str | None) -> Run:
    """The binary and Python (run with the recorder as its interpreter) on the same call: they must agree."""
    folder, command, root = rig
    root.mkdir(exist_ok=True)
    python = [sys.executable, "-c", PYTHON_ENTRY, str(folder / "fake-python")]
    expected = observe(python, rig, args, stdin, child, **env)
    got = observe([str(command)], rig, args, stdin, child, **env)
    assert got == expected
    assert (got.child is not None) == child
    return got


@pytest.fixture
def rig(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "bin"
    return folder, install(folder, mem_binary), tmp_path / "run"


@POSIX
def test_session_start_sync_starts_the_history_commit_detached(rig):
    done = both(
        rig,
        SYNC,
        CLAUDE_PLUGIN_OPTION_STORE="/the/store",
        CLAUDE_PLUGIN_OPTION_MEMORIES="/the/memories",
        PYTHONPATH="/keep::/more",
    )
    assert (done.code, done.out, done.err) == (0, b"", b"")
    assert done.child is not None
    assert "args: -P -m memory_cli history commit --hook --detached --point start\n" in done.child
    assert "MEM_STORE=/the/store\n" in done.child
    assert "PYTHONPATH=<site>:/keep:/more\n" in done.child
    assert done.child_stdin == b""  # closed, as Python's `DEVNULL`


def without_mem_py(rig, args: list[str], stdin: str = "", **env: str | None):
    """The binary alone (no `mem-py` to hand the call to): a hand-over would fail naming it."""
    folder, command, root = rig
    root.mkdir(exist_ok=True)
    drop_launcher(folder)
    return call([str(command)], args, root, stdin, **env)


@POSIX
def test_a_sandboxed_session_starts_no_sync(rig):
    env = {"CLAUDE_PLUGIN_OPTION_STORE": "/the/store", "MEM_SANDBOX": "1"}
    done = both(rig, SYNC, child=False, **env)
    assert (done.code, done.out, done.err) == (0, b"", b"")
    alone = without_mem_py(rig, SYNC, **env)
    assert (alone.returncode, alone.stdout, alone.stderr) == (0, b"", b"")
    assert_nothing_started(rig[0])


@POSIX
def test_a_sandboxed_pre_compact_still_starts_the_capture(rig):
    done = both(rig, PRE, '{"a": 1}', CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true", MEM_SANDBOX="1")
    assert (done.code, done.out) == (0, (handoff.INSTRUCTION + "\n").encode())
    assert done.child is not None
    assert "MEM_SANDBOX=1\n" in done.child
    # a hand-over would run `mem-py hook pre-compact` in the interpreter: only the binary's own start has these arguments
    assert "args: -P -m memory_cli --bin mem-capture auto --trigger pre-compact" in done.child


@POSIX
def test_session_start_sync_takes_the_store_from_the_config_file_or_the_environment(rig):
    _, _, root = rig
    (root / "config" / "agent-memory").mkdir(parents=True)
    (root / "config" / "agent-memory" / "store").write_text("/named\n", newline="\n")
    named = both(rig, SYNC)
    assert named.child is not None
    assert "MEM_STORE=/named\n" in named.child
    (root / "config" / "agent-memory" / "store").unlink()
    ambient = both(rig, SYNC, MEM_STORE="/ambient")
    assert ambient.child is not None
    assert "MEM_STORE=/ambient\n" in ambient.child


@POSIX
def test_session_start_sync_with_no_store_starts_nothing_and_needs_no_python(mem_binary, tmp_path):
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(mem_binary, lone / "mem")
    root = tmp_path / "run"
    root.mkdir()
    done = call([str(lone / "mem")], SYNC, root)
    python = call([sys.executable, "-c", PYTHON_ENTRY, str(lone / "none")], SYNC, root)
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    assert (python.returncode, python.stdout, python.stderr) == (0, b"", b"")


@POSIX
@pytest.mark.parametrize("value", ACCEPTED)
@pytest.mark.parametrize("event", [SYNC, PRE])
def test_a_protocol_python_serves_starts_natively(event, value, rig):
    done = both(
        rig,
        event,
        '{"a": 1}',
        CLAUDE_PLUGIN_OPTION_STORE="/s",
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
        MEM_REQUIRE_PROTOCOL=value,
    )
    assert done.code == 0


@POSIX
@pytest.mark.parametrize(
    ("args", "env"),
    [
        ([*SYNC, "--host", "codex"], {}),
        (SYNC, {"MEM_HOST": "codex"}),
        ([*PRE, "--host", "codex"], {}),
        (PRE, {"MEM_HOST": "codex"}),
    ],
)
def test_what_python_answers_starts_nothing_and_goes_to_mem_py(args, env, rig):
    folder, command, root = rig
    root.mkdir()
    drop_launcher(folder)  # nothing to hand the call to: the binary says so
    done = call([str(command)], args, root, CLAUDE_PLUGIN_OPTION_STORE="/s", **env)
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert_nothing_started(folder)


@POSIX
@pytest.mark.parametrize(
    "args",
    [
        ["hook", "session-start-sync", "--host", "other"],
        ["hook", "pre-compact", "--host=other"],
        ["hook", "session-end", "--host", "other"],
    ],
    ids=["session-start-sync", "pre-compact", "session-end"],
)
def test_a_bad_host_is_refused_natively_and_starts_nothing(args, rig):
    done = both(rig, args, "{}", child=False, CLAUDE_PLUGIN_OPTION_STORE="/s")
    assert (done.code, done.out) == (0, b"")
    assert done.err == b"memory: hook: --host takes claude or codex\n".replace(
        b"\n", os.linesep.encode()
    )


@POSIX
@pytest.mark.parametrize("value", REFUSED)
@pytest.mark.parametrize("event", [SYNC, PRE])
def test_a_protocol_python_refuses_is_refused_natively_and_starts_nothing(event, value, rig):
    done = both(
        rig,
        event,
        '{"a": 1}',
        child=False,
        CLAUDE_PLUGIN_OPTION_STORE="/s",
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
        MEM_REQUIRE_PROTOCOL=value,
    )
    assert done.code == 78
    assert done.err.startswith(b"memory: this mem")


@POSIX
def test_a_start_where_the_interpreter_is_unknown_goes_to_python_before_it_runs_anything(
    mem_binary, tmp_path
):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    root = tmp_path / "run"
    root.mkdir()
    drop_launcher(folder)
    done = call([str(command)], SYNC, root, CLAUDE_PLUGIN_OPTION_STORE="/s")
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert_nothing_started(folder)


@pytest.mark.parametrize("value", [None, "", "false", "TRUE", "1"])
def test_pre_compact_prints_the_handoff_instruction(value, mem_binary, tmp_path):
    """Only the exact `true` starts a capture, so every other value is answered by the binary alone, on Windows too."""
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(mem_binary, lone / MEM_NAME)
    root = tmp_path / "run"
    root.mkdir()
    env = {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": value}
    done = call([str(lone / MEM_NAME)], PRE, root, stdin="not json", **env)
    assert (done.returncode, done.stdout, done.stderr) == (
        0,
        (handoff.INSTRUCTION + "\n").encode(),
        b"",
    )
    python = call([str(LAUNCHER)], PRE, root, stdin="not json", **env)
    assert (python.returncode, python.stdout, python.stderr) == (0, done.stdout, b"")


@POSIX
def test_pre_compact_with_auto_capture_starts_the_capture_with_the_input(rig):
    done = both(
        rig,
        PRE,
        '{"a": 1}\n\n\n',
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
        CLAUDE_PLUGIN_OPTION_RUNNER="mine",
        CLAUDE_CODE_EXECPATH="/opt/claude",
    )
    assert (done.code, done.out) == (0, (handoff.INSTRUCTION + "\n").encode())
    assert done.child is not None
    assert (
        "args: -P -m memory_cli --bin mem-capture auto --trigger pre-compact --claude /opt/claude\n"
        in done.child
    )
    assert "MEM_RUNNER_OPTION=mine\n" in done.child
    assert done.child_stdin == b'{"a": 1}\n'


@POSIX
def test_pre_compact_with_a_capture_and_no_interpreter_goes_to_python_unread(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    drop_launcher(folder)
    root = tmp_path / "run"
    root.mkdir()
    done = call([str(command)], PRE, root, CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true")
    assert b"mem-py" in done.stderr
    assert done.returncode != 0


# --- session-end: two children, told apart by their arguments (they run at the same time) -------------------------

END = ["hook", "session-end"]
KEYED = (
    '#!/bin/sh\nkey=$(echo "$*" | cksum | cut -d" " -f1); d=$(dirname "$0")\n'
    'cat > "$d/stdin-$key.bin"\n{ echo "args: $*"; echo "cwd: $(pwd)"; '
    "env | sort | grep -Ev '^(_|PWD|OLDPWD|SHLVL)='; echo end; } "
    '> "$d/seen-$key.txt"\n'
)
FULL = {
    "CLAUDE_PLUGIN_OPTION_STORE": "/the/store",
    "CLAUDE_PLUGIN_OPTION_MEMORIES": "/the/memories",
    "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true",
    "CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true",
    "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true",
    "CLAUDE_PLUGIN_OPTION_RUNNER": "mine",
    "CLAUDE_CODE_EXECPATH": "/opt/claude",
}


class Children(NamedTuple):
    code: int
    out: bytes
    err: bytes
    children: dict[str, tuple[str, bytes]]  # the args line -> (what it saw, its standard input)
    data: dict[str, bytes]


def tree(*folders: Path) -> dict[str, bytes | None]:
    """Every file (its bytes) and folder (None) under the folders: a deferral must leave them as they were."""
    return {
        str(path): None if path.is_dir() else path.read_bytes()
        for top in folders
        for path in [top, *sorted(top.rglob("*"))]
    }


def finished(folder: Path, count: int, seconds: float) -> list[Path]:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        seen = sorted(folder.glob("seen-*.txt"))
        if len(seen) >= count and all(
            p.read_text(encoding="utf-8").endswith("end\n") for p in seen
        ):
            return seen
        time.sleep(0.02)
    return sorted(folder.glob("seen-*.txt"))


def observe_end(
    command: list[str], rig, stdin: str, count: int, env: Mapping[str, str | None]
) -> Children:
    folder, _, root = rig
    for old in [*folder.glob("seen-*.txt"), *folder.glob("stdin-*.bin")]:
        old.unlink()
    shutil.rmtree(root / "data", ignore_errors=True)
    done = call(command, END, root, stdin, **env)
    children = {}
    for seen in finished(folder, count, 5 if count else GRACE):
        text = seen.read_text(encoding="utf-8")
        for path in (site_of(folder), PACKAGE_DIR.parent):
            text = text.replace(str(path), "<site>")
        key = text.splitlines()[0]
        children[key] = (
            text,
            (folder / seen.name.replace("seen-", "stdin-").replace(".txt", ".bin")).read_bytes(),
        )
    data = {
        path.relative_to(root / "data").as_posix(): path.read_bytes()
        for path in sorted((root / "data").rglob("*"))
        if path.is_file()
    }
    return Children(done.returncode, done.stdout, done.stderr, children, data)


def both_end(
    rig, stdin: str = "", *, count: int = 1, env: Mapping[str, str | None] | None = None
) -> Children:
    folder, command, root = rig
    root.mkdir(exist_ok=True)
    python = [sys.executable, "-c", PYTHON_ENTRY, str(folder / "fake-python")]
    expected = observe_end(python, rig, stdin, count, env or {})
    got = observe_end([str(command)], rig, stdin, count, env or {})
    assert got == expected
    assert len(got.children) == count
    return got


@pytest.fixture
def end_rig(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "bin"
    return folder, install(folder, mem_binary, script=KEYED), tmp_path / "run"


@POSIX
def test_session_end_starts_the_capture_and_the_tail_as_python_does(end_rig):
    done = both_end(end_rig, '{"a": 1}\n\n\n', count=2, env={**FULL, "PYTHONPATH": "/keep::/more"})
    assert (done.code, done.out, done.err) == (0, b"", b"")
    capture = (
        "args: -P -m memory_cli --bin mem-capture auto --trigger session-end --claude /opt/claude"
    )
    tail = "args: -P -m memory_cli hook session-end --tail --claude /opt/claude --auto --settle"
    assert set(done.children) == {capture, tail}
    seen, stdin = done.children[capture]
    assert stdin == b'{"a": 1}\n'
    assert "MEM_RUNNER_OPTION=mine\n" in seen
    assert "PYTHONPATH=<site>:/keep:/more\n" in seen
    seen, stdin = done.children[tail]
    assert stdin == b""  # closed, as Python's `DEVNULL`
    assert "MEM_MEMORIES=/the/memories\n" in seen
    assert "MEM_STORE=/the/store\n" in seen
    assert "MEM_RUNNER_OPTION=mine\n" in seen


@POSIX
def test_a_sandboxed_session_end_starts_the_same_children(end_rig):
    done = both_end(end_rig, "{}", count=2, env={**FULL, "MEM_SANDBOX": "1"})
    assert (done.code, done.out, done.err) == (0, b"", b"")
    assert all("MEM_SANDBOX=1\n" in seen for seen, _ in done.children.values())


@POSIX
def test_session_end_without_capture_starts_only_the_tail(end_rig):
    done = both_end(
        end_rig, "x", env={"CLAUDE_PLUGIN_OPTION_STORE": "/s", "CLAUDE_CODE_EXECPATH": "/c"}
    )
    assert set(done.children) == {"args: -P -m memory_cli hook session-end --tail --claude /c"}


@POSIX
@pytest.mark.parametrize(
    ("env", "flags"),
    [
        ({"CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true"}, " --auto"),
        ({"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true"}, " --settle"),
        (
            {"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "TRUE", "CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "1"},
            "",
        ),
    ],
)
def test_the_automatic_runs_follow_only_with_a_store_and_the_exact_option(env, flags, end_rig):
    base = {"CLAUDE_CODE_EXECPATH": "/c", **env}
    with_store = both_end(end_rig, "", env={**base, "CLAUDE_PLUGIN_OPTION_STORE": "/s"})
    tail = "args: -P -m memory_cli hook session-end --tail --claude /c"
    assert set(with_store.children) == {tail + flags}
    assert set(both_end(end_rig, "", env=base).children) == {tail}


@POSIX
def test_session_end_takes_the_store_from_the_config_file_or_the_environment(end_rig):
    _, _, root = end_rig
    (root / "config" / "agent-memory").mkdir(parents=True)
    (root / "config" / "agent-memory" / "store").write_text("/named\n", newline="\n")
    settle = {"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true", "CLAUDE_CODE_EXECPATH": "/c"}
    named = both_end(end_rig, "", env=settle)
    ((args, (seen, _)),) = named.children.items()
    assert args.endswith("--settle")
    assert "MEM_STORE=/named\n" in seen
    (root / "config" / "agent-memory" / "store").unlink()
    ambient = both_end(end_rig, "", env={**settle, "MEM_STORE": "/ambient"})
    ((_, (seen, _)),) = ambient.children.items()
    assert "MEM_STORE=/ambient\n" in seen


@POSIX
@pytest.mark.parametrize("value", ACCEPTED)
def test_session_end_serves_the_protocols_python_serves(value, end_rig):
    done = both_end(end_rig, "{}", count=2, env={**FULL, "MEM_REQUIRE_PROTOCOL": value})
    assert done.code == 0


@POSIX
@pytest.mark.parametrize("value", REFUSED)
def test_session_end_refuses_the_protocols_python_refuses_and_starts_nothing(value, end_rig):
    done = both_end(end_rig, "{}", count=0, env={**FULL, "MEM_REQUIRE_PROTOCOL": value})
    assert done.code == 78
    assert done.err.startswith(b"memory: this mem")


@POSIX
@pytest.mark.parametrize(
    ("args", "env"),
    [
        ([*END, "--host", "codex"], {}),
        (END, {"MEM_HOST": "codex"}),
        ([*END, "--tail"], {}),
        ([*END, "--tail", "--claude", "/c", "--auto"], {}),
    ],
)
def test_what_python_answers_in_session_end_starts_nothing_and_goes_to_mem_py(args, env, end_rig):
    folder, command, root = end_rig
    root.mkdir()
    drop_launcher(folder)
    before = tree(root, folder)
    done = call([str(command)], args, root, **FULL, **env)
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert not finished(folder, 1, GRACE)
    assert tree(root, folder) == before  # no lock, folder or file was created


@POSIX
def test_session_end_with_no_claude_found_starts_a_tail_without_the_option(end_rig, tmp_path):
    path = "/usr/bin:/bin"
    if shutil.which("claude", path=path):
        pytest.skip("a claude command is on the minimal path")
    done = both_end(end_rig, "", env={"CLAUDE_PLUGIN_OPTION_STORE": "/s", "PATH": path})
    assert set(done.children) == {"args: -P -m memory_cli hook session-end --tail"}


@POSIX
def test_session_end_where_the_interpreter_is_unknown_goes_to_python_unread(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False, script=KEYED)
    drop_launcher(folder)
    root = tmp_path / "run"
    root.mkdir()
    before = tree(root, folder)
    done = call([str(command)], END, root, **FULL)
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert not finished(folder, 1, GRACE)
    assert tree(root, folder) == before


# --- Windows: the binary cannot learn the interpreter of the launcher, so a call that must start a child is Python's


@pytest.fixture(scope="module")
def windows_commands(mem_binary, tmp_path_factory):
    """Python's launcher, the binary with its `mem-py.exe` beside it, and the lone binary."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    beside, lone = tmp_path_factory.mktemp("win-bin"), tmp_path_factory.mktemp("win-lone")
    shutil.copy2(mem_binary, beside / MEM_NAME)
    place_launcher(beside)
    shutil.copy2(mem_binary, lone / MEM_NAME)
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(beside / MEM_NAME)],
        "lone": [str(lone / MEM_NAME)],
    }


STORE = "C:/nowhere/store"  # a store the child Python starts finds nothing in
STARTS = {
    "session-start-sync": (SYNC, {"CLAUDE_PLUGIN_OPTION_STORE": STORE}),
    "session-end": (END, {"CLAUDE_PLUGIN_OPTION_STORE": STORE}),
    "pre-compact-capture": (PRE, {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true"}),
}


@WINDOWS
@pytest.mark.parametrize("case", STARTS, ids=list(STARTS))
def test_a_start_goes_to_python_and_nothing_is_written_before(case, windows_commands, tmp_path):
    args, env = STARTS[case]
    root = tmp_path / "lone"
    root.mkdir()
    done = call(windows_commands["lone"], args, root, **env)
    assert done.returncode != 0 and done.stdout == b"" and b"mem-py" in done.stderr
    assert not any(root.rglob("*"))


@WINDOWS
@pytest.mark.parametrize("case", ["session-start-sync", "session-end"])
def test_a_start_that_python_answers_has_python_s_output(case, windows_commands, tmp_path):
    """Both print nothing and exit 0; the call that starts a capture is left out, Python would run `claude` for it.
    `rust` runs the binary with `mem-py.exe` beside it, so equality alone cannot tell a hand-over from a bypass: the
    lone binary, which only hands over, must also fail naming `mem-py`."""
    args, env = STARTS[case]
    answers = {}
    for name in ("python", "rust"):
        root = tmp_path / name
        root.mkdir()
        done = call(windows_commands[name], args, root, **env)
        answers[name] = (done.returncode, done.stdout, done.stderr)
    assert answers["rust"] == answers["python"] == (0, b"", b"")
    root = tmp_path / "lone"
    root.mkdir()
    lone = call(windows_commands["lone"], args, root, **env)
    assert lone.returncode != 0 and lone.stdout == b"" and b"mem-py" in lone.stderr
