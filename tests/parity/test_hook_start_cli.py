"""The native `mem hook session-start-sync`, `mem hook pre-compact` and `mem hook session-end`, its `--tail` included
(Tasks 11d and Z1 of the Rust port plan).

A start runs the native binary beside the one under test (`mem`, `mem-capture`, ...), and only when that file is missing
the interpreter of the sibling `mem-py` launcher, as Python's `detached.start` does
(`<python> -P -m memory_cli [--bin ENTRY] ARGS`, `child_env`). The binary under test is named `mem-hook`, so that its
sibling `mem` is a recorder too: every recorder writes the arguments as Python would pass them, the environment, the
standard input and which program ran. Python is run with its `sys.executable` set to the fake interpreter. The exit
code, the output, the argument list, the working folder, the whole environment, the standard input and the files left in
the data folder of each start are compared with what Python does. A call the binary hands over (Codex, a pinned
protocol, neither a binary nor an interpreter to start) must start nothing and fail on the missing `mem-py`. The starts
run on POSIX only (the recorders are POSIX scripts). Skipped when the launcher is missing.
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
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Mapping

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(os.name == "nt", reason="the starts are recorded by POSIX scripts")
WINDOWS = pytest.mark.skipif(os.name != "nt", reason="the hand-over of a start is Windows-only")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
SYNC = ["hook", "session-start-sync"]
PRE = ["hook", "pre-compact"]
# The binary under test: its sibling `mem` is then a recorder, not itself.
UNDER_TEST = "mem-hook"
SIBLINGS = ("mem", "mem-capture", "mem-auto", "mem-settle")
ENVIRONMENT = "env | sort | grep -Ev '^(_|PWD|OLDPWD|SHLVL)='"


def as_python(name: str) -> str:
    """What a recorder prints before its own arguments, so a native start reads as Python's argument list."""
    if name == "fake-python":
        return ""
    return "-P -m memory_cli " if name == "mem" else f"-P -m memory_cli --bin {name} "


def one_start(name: str) -> str:
    """The recorder of one start: the standard input first (bytes), then the text, whose last line says it is done."""
    return (
        '#!/bin/sh\nd=$(dirname "$0")\n{ cat > "$d/seen-stdin.bin"; basename "$0" > "$d/program.txt"; '
        f'echo "args: {as_python(name)}$*"; echo "cwd: $(pwd)"; {ENVIRONMENT}; echo end; }} > "$d/seen.txt"\n'
    )


def keyed_start(name: str) -> str:
    """The recorder of starts that run at the same time, told apart by a key made from their arguments."""
    return (
        f'#!/bin/sh\nargs="{as_python(name)}$*"; key=$(echo "$args" | cksum | cut -d" " -f1); d=$(dirname "$0")\n'
        'cat > "$d/stdin-$key.bin"; basename "$0" > "$d/program-$key.txt"\n'
        f'{{ echo "args: $args"; echo "cwd: $(pwd)"; {ENVIRONMENT}; echo end; }} > "$d/seen-$key.txt"\n'
    )


def executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8", newline="\n")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def comparable(text: str) -> str:
    """`MEM_IMPL=rust-only` lays out no `mem-py`, so the binary cannot know the `PYTHONPATH` Python sets."""
    if process_mode.handover_allowed():
        return text
    return re.sub(r"(?m)^PYTHONPATH=.*\n", "", text)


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


def install(
    folder: Path,
    binary: Path,
    *,
    package: bool = True,
    siblings: tuple[str, ...] = SIBLINGS,
    recorder=one_start,
) -> Path:
    """The binary under test beside recorders for its `siblings` and a `mem-py` whose interpreter is one too."""
    folder.mkdir(parents=True)
    shutil.copy2(binary, folder / UNDER_TEST)
    for name in siblings:
        executable(folder / name, recorder(name))
    interpreter = folder / "fake-python"
    executable(interpreter, recorder("fake-python"))
    # with no sibling to start, `mem-py` only names the interpreter: it is laid out in `rust-only` too
    launcher = write_launcher if siblings else executable
    launcher(folder / "mem-py", f"#!{interpreter}\n")
    if package:
        core = (
            folder.parent / "lib" / "python3.12" / "site-packages" / "memory_cli" / "core"
        ).resolve()
        core.mkdir(parents=True)
        (core / "resources.py").write_text("", newline="\n")
        (core.parent / "__init__.py").write_text("", newline="\n")
    return folder / UNDER_TEST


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


def program_of(folder: Path) -> str:
    return (folder / "program.txt").read_text(encoding="utf-8").strip()


class Run(NamedTuple):
    """What one implementation did: its answer, the child it started, and what it left in the data folder."""

    code: int
    out: bytes
    err: bytes
    child: str | None
    child_stdin: bytes | None
    data: dict[str, bytes]
    program: str | None = None


def observe(
    command: list[str], rig, args: list[str], stdin: str, child: bool, **env: str | None
) -> Run:
    """Runs `command` on a clean slate and reports it; the paths of the rig are named the same for both sides."""
    folder, _, root = rig
    for name in ("seen.txt", "seen-stdin.bin", "program.txt"):
        (folder / name).unlink(missing_ok=True)
    shutil.rmtree(root / "data", ignore_errors=True)
    done = call(command, args, root, stdin, **env)
    text = started(folder, 5 if child else GRACE)
    if text is not None:
        for path in (site_of(folder), PACKAGE_DIR.parent):
            text = text.replace(str(path), "<site>")
        text = comparable(text)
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
        program_of(folder) if text is not None else None,
    )


def both(rig, args: list[str], stdin: str = "", *, child: bool = True, **env: str | None) -> Run:
    """The binary and Python (run with the recorder as its interpreter) on the same call: they must agree."""
    folder, command, root = rig
    root.mkdir(exist_ok=True)
    python = [sys.executable, "-c", PYTHON_ENTRY, str(folder / "fake-python")]
    expected = observe(python, rig, args, stdin, child, **env)
    got = observe([str(command)], rig, args, stdin, child, **env)
    assert got._replace(program=None) == expected._replace(program=None)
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
    assert done.program == "mem"
    assert "args: -P -m memory_cli history commit --hook --detached --point start\n" in done.child
    assert "MEM_STORE=/the/store\n" in done.child
    assert_python_path(done.child, "<site>:/keep:/more")
    assert done.child_stdin == b""  # closed, as Python's `DEVNULL`


def assert_python_path(seen: str, expected: str) -> None:
    if process_mode.handover_allowed():
        assert f"PYTHONPATH={expected}\n" in seen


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
    assert done.program == "mem-capture"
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


# --- the Codex host: the options come from config files, then the handler runs as for Claude -----------------------


def option_files(root: Path, files: Mapping[str, bytes]) -> None:
    folder = root / "config" / "agent-memory"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    for name, content in files.items():
        (folder / name).write_bytes(content)


# the `auto_capture` file and the variable of the same option; whether a capture starts
OPTION_RULES: dict[str, tuple[dict[str, bytes], str | None, bool]] = {
    "absent": ({}, None, False),
    "exact": ({"auto_capture": b"true\n"}, None, True),
    "no-final-newline": ({"auto_capture": b"true"}, None, True),
    "blank": ({"auto_capture": b"  \t \n"}, None, False),
    "blank-first-line": ({"auto_capture": b"\ntrue\n"}, None, False),
    "extra-spaces": ({"auto_capture": b" \t true  \nfalse\n"}, None, True),
    "crlf": ({"auto_capture": b"true\r\nfalse\r\n"}, None, True),
    "not-utf8": ({"auto_capture": b"true\n\xff\n"}, None, False),
    "bom": ({"auto_capture": b"\xef\xbb\xbftrue\n"}, None, False),
    "wrong-case": ({"auto_capture": b"TRUE\n"}, None, False),
    "variable-beats-file": ({"auto_capture": b"true\n"}, "false", False),
    "variable-without-file": ({}, "true", True),
    "empty-variable-yields-to-file": ({"auto_capture": b"true\n"}, "", True),
}


@POSIX
@pytest.mark.parametrize("case", OPTION_RULES)
def test_a_codex_option_is_read_from_its_file_by_pythons_rules(case, rig):
    files, variable, captures = OPTION_RULES[case]
    _, _, root = rig
    root.mkdir()
    option_files(root, files)
    env = {} if variable is None else {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": variable}
    done = both(rig, [*PRE, "--host", "codex"], '{"a": 1}', child=captures, **env)
    assert (done.code, done.out, done.err) == (0, b"", b"")  # Codex ignores a PreCompact output
    if captures:
        assert done.child is not None
        assert "MEM_HOST=codex\n" in done.child


@POSIX
@pytest.mark.parametrize(
    ("args", "env"),
    [([*SYNC, "--host", "codex"], {}), (SYNC, {"MEM_HOST": "codex"})],
    ids=["flag", "environment"],
)
def test_a_codex_sync_starts_natively_with_the_options_in_its_environment(args, env, rig):
    _, _, root = rig
    root.mkdir()
    option_files(root, {"store": b"/named\n", "memories": b" /mine \n", "research_depth": b"deep"})
    done = both(rig, args, **env)
    assert done.child is not None
    for line in (
        "MEM_HOST=codex",
        "MEM_STORE=/named",
        "MEM_MEMORIES=/mine",
        "CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH=deep",
    ):
        assert f"{line}\n" in done.child


@POSIX
@pytest.mark.parametrize(
    ("args", "env", "codex"),
    [
        ([*PRE, "--host", "claude"], {"MEM_HOST": "codex"}, False),
        (PRE, {"MEM_HOST": "codex"}, True),
    ],
    ids=["claude-flag-codex-environment", "environment"],
)
def test_the_host_of_the_call_decides_what_pre_compact_prints(args, env, codex, rig):
    _, _, root = rig
    root.mkdir()
    option_files(root, {"auto_capture": b"true\n"})
    done = both(rig, args, "{}", child=codex, **env)
    assert done.out == (b"" if codex else (handoff.INSTRUCTION + "\n").encode())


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


def native_alone(
    rig_folder: Path, command: Path, root: Path, args: list[str], stdin: str = "", **env: str
):
    """The call with no `mem-py`, so no interpreter is known: only a native start can answer it."""
    root.mkdir()
    drop_launcher(rig_folder)
    return call([str(command)], args, root, stdin, **env)


@POSIX
def test_a_sync_with_an_unknown_interpreter_starts_the_sibling_mem(mem_binary, tmp_path):
    """A native start runs the sibling `mem`, so an interpreter the binary cannot know changes nothing."""
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    done = native_alone(folder, command, tmp_path / "run", SYNC, CLAUDE_PLUGIN_OPTION_STORE="/s")
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    seen = started(folder)
    assert seen is not None
    assert "args: -P -m memory_cli history commit --hook --detached --point start\n" in seen
    assert "MEM_STORE=/s\n" in seen
    assert program_of(folder) == "mem"


@POSIX
@pytest.mark.parametrize(
    ("event", "args"),
    [(SYNC, "history commit --hook"), (PRE, "--bin mem-capture auto --trigger pre-compact")],
    ids=["session-start-sync", "pre-compact"],
)
def test_without_the_sibling_binary_the_interpreter_runs_the_start(
    event, args, mem_binary, tmp_path
):
    folder = tmp_path / "prefix" / "bin"
    command = install(folder, mem_binary, siblings=())
    rig = folder, command, tmp_path / "run"
    done = both(
        rig,
        event,
        "{}",
        CLAUDE_PLUGIN_OPTION_STORE="/s",
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
    )
    assert done.program == "fake-python"
    assert done.child is not None
    assert args in done.child


@POSIX
@pytest.mark.parametrize("event", [SYNC, PRE], ids=["session-start-sync", "pre-compact"])
def test_with_neither_a_binary_nor_an_interpreter_the_call_goes_to_python_unread(
    event, mem_binary, tmp_path
):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False, siblings=())
    done = native_alone(
        folder,
        command,
        tmp_path / "run",
        event,
        CLAUDE_PLUGIN_OPTION_STORE="/s",
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
    )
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
    assert done.program == "mem-capture"
    assert (
        "args: -P -m memory_cli --bin mem-capture auto --trigger pre-compact --claude /opt/claude\n"
        in done.child
    )
    assert "MEM_RUNNER_OPTION=mine\n" in done.child
    assert done.child_stdin == b'{"a": 1}\n'


@POSIX
def test_a_capture_with_an_unknown_interpreter_starts_the_sibling_mem_capture(mem_binary, tmp_path):
    """The capture is the sibling `mem-capture`, so the hook answers and starts it with no interpreter."""
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    done = native_alone(
        folder, command, tmp_path / "run", PRE, '{"a": 1}', CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true"
    )
    assert (done.returncode, done.stdout, done.stderr) == (
        0,
        (handoff.INSTRUCTION + "\n").encode(),
        b"",
    )
    seen = started(folder)
    assert seen is not None
    assert "args: -P -m memory_cli --bin mem-capture auto --trigger pre-compact" in seen
    assert program_of(folder) == "mem-capture"
    assert (folder / "seen-stdin.bin").read_bytes() == b'{"a": 1}\n'


# --- session-end: two children, told apart by their arguments (they run at the same time) -------------------------

END = ["hook", "session-end"]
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
    programs: dict[str, str] | None = None  # the args line -> the program that ran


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
    command: list[str],
    rig,
    sent: tuple[list[str], str],  # the hook's arguments and its standard input
    count: int,
    env: Mapping[str, str | None],
) -> Children:
    folder, _, root = rig
    for old in [
        *folder.glob("seen-*.txt"),
        *folder.glob("stdin-*.bin"),
        *folder.glob("program-*.txt"),
    ]:
        old.unlink()
    shutil.rmtree(root / "data", ignore_errors=True)
    args, stdin = sent
    done = call(command, args, root, stdin, **env)
    children = {}
    programs = {}
    for seen in finished(folder, count, 5 if count else GRACE):
        text = seen.read_text(encoding="utf-8")
        for path in (site_of(folder), PACKAGE_DIR.parent):
            text = text.replace(str(path), "<site>")
        text = comparable(text)
        key = text.splitlines()[0]
        program = folder / seen.name.replace("seen-", "program-")
        programs[key] = program.read_text(encoding="utf-8").strip()
        children[key] = (
            text,
            (folder / seen.name.replace("seen-", "stdin-").replace(".txt", ".bin")).read_bytes(),
        )
    data = {
        path.relative_to(root / "data").as_posix(): path.read_bytes()
        for path in sorted((root / "data").rglob("*"))
        if path.is_file()
    }
    return Children(done.returncode, done.stdout, done.stderr, children, data, programs)


def both_end(
    rig,
    stdin: str = "",
    *,
    count: int = 1,
    env: Mapping[str, str | None] | None = None,
    args: list[str] = END,
) -> Children:
    folder, command, root = rig
    root.mkdir(exist_ok=True)
    python = [sys.executable, "-c", PYTHON_ENTRY, str(folder / "fake-python")]
    expected = observe_end(python, rig, (args, stdin), count, env or {})
    got = observe_end([str(command)], rig, (args, stdin), count, env or {})
    assert got._replace(programs=None) == expected._replace(programs=None)
    assert len(got.children) == count
    return got


@pytest.fixture
def end_rig(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "bin"
    return folder, install(folder, mem_binary, recorder=keyed_start), tmp_path / "run"


@POSIX
def test_session_end_starts_the_capture_and_the_tail_as_python_does(end_rig):
    done = both_end(end_rig, '{"a": 1}\n\n\n', count=2, env={**FULL, "PYTHONPATH": "/keep::/more"})
    assert (done.code, done.out, done.err) == (0, b"", b"")
    capture = (
        "args: -P -m memory_cli --bin mem-capture auto --trigger session-end --claude /opt/claude"
    )
    tail = "args: -P -m memory_cli hook session-end --tail --claude /opt/claude --auto --settle"
    assert set(done.children) == {capture, tail}
    assert done.programs == {capture: "mem-capture", tail: "mem"}
    seen, stdin = done.children[capture]
    assert stdin == b'{"a": 1}\n'
    assert "MEM_RUNNER_OPTION=mine\n" in seen
    assert_python_path(seen, "<site>:/keep:/more")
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


CODEX_OPTIONS = {
    "auto_capture": b"true\n",
    "auto_curation": b"true\r\n",
    "auto_settle": b" true \n",
    "memories": b"/the/memories\n",
    "store": b"/the/store\n",
}


@POSIX
@pytest.mark.parametrize(
    ("args", "env"),
    [([*END, "--host", "codex"], {}), (END, {"MEM_HOST": "codex"})],
    ids=["flag", "environment"],
)
def test_a_codex_session_end_starts_what_its_option_files_ask_for(args, env, end_rig):
    _, _, root = end_rig
    root.mkdir()
    option_files(root, CODEX_OPTIONS)
    done = both_end(end_rig, "{}", count=2, args=args, env={"CLAUDE_CODE_EXECPATH": "/c", **env})
    assert set(done.children) == {
        "args: -P -m memory_cli --bin mem-capture auto --trigger session-end --claude /c",
        "args: -P -m memory_cli hook session-end --tail --claude /c --auto --settle",
    }
    for seen, _ in done.children.values():
        assert "MEM_HOST=codex\n" in seen
        assert "MEM_STORE=/the/store\n" in seen


@POSIX
@pytest.mark.parametrize(
    ("args", "env"),
    [
        ([*END, "--tail"], {"MEM_HOST": "codex"}),
        ([*END, "--host", "codex", "--tail", "--claude", "/c", "--auto"], {}),
    ],
    ids=["environment", "flag"],
)
def test_a_codex_tail_is_native_and_reads_no_option_file(args, env, end_rig):
    _, _, root = end_rig
    root.mkdir()
    option_files(root, CODEX_OPTIONS)
    count = 2 if "--auto" in args else 1
    done = both_end(end_rig, "", count=count, args=args, env={"MEM_STORE": "/s", **env})
    assert (done.code, done.out, done.err) == (0, b"", b"")
    assert all("CLAUDE_PLUGIN_OPTION_" not in seen for seen, _ in done.children.values())


@POSIX
def test_session_end_with_no_claude_found_starts_a_tail_without_the_option(end_rig, tmp_path):
    path = "/usr/bin:/bin"
    if shutil.which("claude", path=path):
        pytest.skip("a claude command is on the minimal path")
    done = both_end(end_rig, "", env={"CLAUDE_PLUGIN_OPTION_STORE": "/s", "PATH": path})
    assert set(done.children) == {"args: -P -m memory_cli hook session-end --tail"}


@POSIX
def test_session_end_with_an_unknown_interpreter_starts_the_sibling_binaries(mem_binary, tmp_path):
    """The capture and the tail are sibling binaries: no interpreter is needed to start them."""
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False, recorder=keyed_start)
    done = native_alone(folder, command, tmp_path / "run", END, "{}", **FULL)
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    seen = finished(folder, 2, 5)
    assert sorted(p.read_text(encoding="utf-8").splitlines()[0] for p in seen) == [
        "args: -P -m memory_cli --bin mem-capture auto --trigger session-end --claude /opt/claude",
        "args: -P -m memory_cli hook session-end --tail --claude /opt/claude --auto --settle",
    ]


@POSIX
def test_session_end_without_sibling_binaries_starts_through_the_interpreter(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "bin"
    command = install(folder, mem_binary, siblings=(), recorder=keyed_start)
    done = both_end((folder, command, tmp_path / "run"), "{}", count=2, env=FULL)
    assert set((done.programs or {}).values()) == {"fake-python"}


@POSIX
@pytest.mark.parametrize("missing", ["mem", "mem-capture"])
def test_session_end_with_a_start_nothing_can_run_goes_to_python_unread(
    missing, mem_binary, tmp_path
):
    folder = tmp_path / "prefix" / "nopackage"
    siblings = tuple(name for name in SIBLINGS if name != missing)
    command = install(folder, mem_binary, package=False, siblings=siblings, recorder=keyed_start)
    root = tmp_path / "run"
    root.mkdir()
    drop_launcher(folder)
    before = tree(root, folder)
    done = call([str(command)], END, root, **FULL)
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert not finished(folder, 1, GRACE)
    assert tree(root, folder) == before


# --- session-end --tail: the commit, then the automatic runs together ---------------------------------------------

TAIL = [*END, "--tail"]
COMMIT_ARGS = "args: -P -m memory_cli history commit --hook --detached"
AUTO_ARGS = "args: -P -m memory_cli --bin mem-auto run --store /s"
SETTLE_ARGS = "args: -P -m memory_cli --bin mem-settle run --store /s --minutes 0"


@POSIX
@pytest.mark.parametrize(
    ("flags", "runs"),
    [
        ([], {}),
        (["--auto"], {AUTO_ARGS: "mem-auto"}),
        (["--settle"], {SETTLE_ARGS: "mem-settle"}),
        (
            ["--claude", "/c", "--auto", "--settle"],
            {f"{AUTO_ARGS} --claude /c": "mem-auto", f"{SETTLE_ARGS} --claude /c": "mem-settle"},
        ),
    ],
    ids=["commit-only", "auto", "settle", "both-with-claude"],
)
def test_the_tail_commits_and_runs_what_its_flags_name_as_python_does(flags, runs, end_rig):
    done = both_end(
        end_rig,
        "not read",
        count=1 + len(runs),
        env={"MEM_STORE": "/s", "MEM_RUNNER_OPTION": "mine"},
        args=[*TAIL, *flags],
    )
    assert (done.code, done.out, done.err) == (0, b"", b"")
    assert done.programs == {COMMIT_ARGS: "mem", **runs}
    for seen, stdin in done.children.values():
        assert stdin == b""
        assert "MEM_STORE=/s\n" in seen
        assert "MEM_RUNNER_OPTION=mine\n" in seen


@POSIX
def test_the_runs_start_together_after_the_commit_and_are_waited_for(end_rig, tmp_path):
    folder, command, root = end_rig
    root.mkdir()
    executable(folder / "mem", '#!/bin/sh\nsleep 0.5; : > "$(dirname "$0")/committed"\n')
    for name, other in (("mem-auto", "mem-settle"), ("mem-settle", "mem-auto")):
        executable(
            folder / name,
            f'#!/bin/sh\nd=$(dirname "$0"); [ -e "$d/committed" ] || exit 0; : > "$d/{name}.started"\n'
            f'i=0; while [ ! -e "$d/{other}.started" ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done\n'
            f'[ -e "$d/{other}.started" ] && : > "$d/{name}.together"\n',
        )
    done = call([str(command)], [*TAIL, "--auto", "--settle"], root, MEM_STORE="/s")
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    assert (folder / "mem-auto.together").exists()
    assert (folder / "mem-settle.together").exists()


@POSIX
@pytest.mark.parametrize("missing", ["mem-auto", "mem-settle"])
def test_a_run_with_no_program_does_not_stop_the_other(missing, mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "nopackage"
    siblings = tuple(name for name in SIBLINGS if name != missing)
    command = install(folder, mem_binary, package=False, siblings=siblings, recorder=keyed_start)
    done = native_alone(
        folder, command, tmp_path / "run", [*TAIL, "--auto", "--settle"], MEM_STORE="/s"
    )
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    ran = {p.read_text(encoding="utf-8").strip() for p in folder.glob("program-*.txt")}
    assert ran == {"mem", "mem-auto", "mem-settle"} - {missing}


# --- Windows: a lone binary with no sibling and no interpreter hands every call that must start a child to Python


@pytest.fixture(scope="module")
def windows_commands(mem_binary, tmp_path_factory):
    """Python's launcher, the binary with its `mem-py.exe` beside it, and the lone binary."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    beside, lone = tmp_path_factory.mktemp("win-bin"), tmp_path_factory.mktemp("win-lone")
    shutil.copy2(mem_binary, beside / MEM_NAME)
    place_launcher(beside)
    under_test = UNDER_TEST + ".exe"
    shutil.copy2(mem_binary, lone / under_test)
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(beside / MEM_NAME)],
        "lone": [str(lone / under_test)],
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
