"""The native `mem hook session-start-sync` and `mem hook pre-compact` (Task 11d of the Rust port plan).

Both start a detached child through the interpreter of the sibling `mem-py` launcher, as Python's `detached.start`
does (`<python> -P -m memory_cli [--bin ENTRY] ARGS`, `child_env`). A fake interpreter records what it was started
with, so the argument list, the environment and the standard input of each start are compared with what Python
passes. A call the binary hands over (Codex, the sandbox, a pinned protocol, an interpreter it cannot learn) must
start nothing and fail on the missing `mem-py` of a lone binary. Skipped on Windows (every hook call goes to Python
there) and when the launcher is missing.
"""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import sysconfig
import time
from pathlib import Path

import pytest
from memory_cli.session import handoff

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(
        os.name == "nt", reason="the binary hands every Windows hook call to Python"
    ),
]

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
SYNC = ["hook", "session-start-sync"]
PRE = ["hook", "pre-compact"]
BODY = (
    'echo "args: $*"; echo "store: $MEM_STORE"; echo "memories: $MEM_MEMORIES"; echo "runner: $MEM_RUNNER_OPTION"; '
    'echo "pythonpath: $PYTHONPATH"; echo "stdin: $(cat)"; echo end'
)


def install(folder: Path, binary: Path, *, package: bool = True) -> Path:
    """The binary beside a `mem-py` whose interpreter is a script recording its start in `folder/seen.txt`."""
    folder.mkdir(parents=True)
    shutil.copy2(binary, folder / "mem")
    interpreter = folder / "fake-python"
    interpreter.write_text(f'#!/bin/sh\n{{ {BODY}; }} > "{folder / "seen.txt"}"\n', newline="\n")
    interpreter.chmod(interpreter.stat().st_mode | stat.S_IXUSR)
    (folder / "mem-py").write_text(f"#!{interpreter}\n", newline="\n")
    (folder / "mem-py").chmod(0o755)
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


def environment(root: Path, extra: dict[str, str | None]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("MEM_", "CLAUDE_"))}
    env |= {
        "HOME": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "share"),
        "MEM_DATA": str(root / "data"),
    }
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def call(command: Path, args: list[str], root: Path, stdin: str = "", **env: str | None):
    return subprocess.run(
        [str(command), *args],
        input=stdin.encode(),
        capture_output=True,
        env=environment(root, env),
        cwd=root,
        check=False,
        timeout=60,
    )


def started(folder: Path) -> str | None:
    """What the detached child recorded, once it has finished; None when it never ran."""
    seen = folder / "seen.txt"
    for _ in range(100):
        if seen.is_file() and seen.read_text(encoding="utf-8").endswith("end\n"):
            return seen.read_text(encoding="utf-8")
        time.sleep(0.05)
    return None


@pytest.fixture
def rig(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "bin"
    return folder, install(folder, mem_binary), tmp_path / "run"


def test_session_start_sync_starts_the_history_commit_detached(rig):
    folder, command, root = rig
    root.mkdir()
    done = call(
        command,
        SYNC,
        root,
        CLAUDE_PLUGIN_OPTION_STORE="/the/store",
        CLAUDE_PLUGIN_OPTION_MEMORIES="/the/memories",
        PYTHONPATH="/keep::/more",
    )
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")
    text = started(folder)
    assert text is not None
    assert "args: -P -m memory_cli history commit --hook --detached --point start\n" in text
    assert "store: /the/store\n" in text
    assert "memories: /the/memories\n" in text
    assert f"pythonpath: {site_of(folder)}:/keep:/more\n" in text
    assert "stdin: \n" in text  # closed, as Python's `DEVNULL`


def test_session_start_sync_takes_the_store_from_the_config_file_or_the_environment(rig):
    folder, command, root = rig
    (root / "config" / "agent-memory").mkdir(parents=True)
    (root / "config" / "agent-memory" / "store").write_text("/named\n", newline="\n")
    call(command, SYNC, root)
    text = started(folder)
    assert text is not None
    assert "store: /named\n" in text
    (folder / "seen.txt").unlink()
    (root / "config" / "agent-memory" / "store").unlink()
    call(command, SYNC, root, MEM_STORE="/ambient")
    text = started(folder)
    assert text is not None
    assert "store: /ambient\n" in text


def test_session_start_sync_with_no_store_starts_nothing_and_needs_no_python(mem_binary, tmp_path):
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(mem_binary, lone / "mem")
    root = tmp_path / "run"
    root.mkdir()
    done = call(lone / "mem", SYNC, root)
    assert (done.returncode, done.stdout, done.stderr) == (0, b"", b"")


@pytest.mark.parametrize(
    ("args", "env"),
    [
        ([*SYNC, "--host", "codex"], {}),
        (SYNC, {"MEM_HOST": "codex"}),
        (SYNC, {"MEM_SANDBOX": "1"}),
        (SYNC, {"MEM_REQUIRE_PROTOCOL": "3"}),
        ([*PRE, "--host", "codex"], {}),
        (PRE, {"MEM_HOST": "codex"}),
        (PRE, {"MEM_SANDBOX": "1"}),
        (PRE, {"MEM_REQUIRE_PROTOCOL": "x"}),
        (["hook", "session-start-sync", "--host", "other"], {}),
    ],
)
def test_what_python_answers_starts_nothing_and_goes_to_mem_py(args, env, rig):
    folder, command, root = rig
    root.mkdir()
    (folder / "mem-py").unlink()  # nothing to hand the call to: the binary says so
    done = call(command, args, root, CLAUDE_PLUGIN_OPTION_STORE="/s", **env)
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert not (folder / "seen.txt").exists()


def test_a_start_where_the_interpreter_is_unknown_goes_to_python_before_it_runs_anything(
    mem_binary, tmp_path
):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    root = tmp_path / "run"
    root.mkdir()
    (folder / "mem-py").unlink()
    done = call(command, SYNC, root, CLAUDE_PLUGIN_OPTION_STORE="/s")
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
    assert not (folder / "seen.txt").exists()


def test_pre_compact_prints_the_handoff_instruction(mem_binary, tmp_path):
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(mem_binary, lone / "mem")
    root = tmp_path / "run"
    root.mkdir()
    done = call(lone / "mem", PRE, root, stdin="not json")
    assert (done.returncode, done.stdout, done.stderr) == (
        0,
        (handoff.INSTRUCTION + "\n").encode(),
        b"",
    )
    python = call(LAUNCHER, PRE, root, stdin="not json")
    assert (python.returncode, python.stdout, python.stderr) == (0, done.stdout, b"")


def test_pre_compact_with_auto_capture_starts_the_capture_with_the_input(rig):
    folder, command, root = rig
    root.mkdir()
    done = call(
        command,
        PRE,
        root,
        stdin='{"a": 1}\n\n\n',
        CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true",
        CLAUDE_PLUGIN_OPTION_RUNNER="mine",
        CLAUDE_CODE_EXECPATH="/opt/claude",
    )
    assert (done.returncode, done.stdout) == (0, (handoff.INSTRUCTION + "\n").encode())
    text = started(folder)
    assert text is not None
    assert (
        "args: -P -m memory_cli --bin mem-capture auto --trigger pre-compact --claude /opt/claude\n"
        in text
    )
    assert "runner: mine\n" in text
    assert 'stdin: {"a": 1}\n' in text


@pytest.mark.parametrize("value", ["false", "TRUE", "1", ""])
def test_any_other_auto_capture_value_starts_nothing(value, rig):
    folder, command, root = rig
    root.mkdir()
    done = call(command, PRE, root, stdin="x", CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE=value)
    assert done.stdout == (handoff.INSTRUCTION + "\n").encode()
    time.sleep(0.3)
    assert not (folder / "seen.txt").exists()


def test_pre_compact_with_a_capture_and_no_interpreter_goes_to_python_unread(mem_binary, tmp_path):
    folder = tmp_path / "prefix" / "nopackage"
    command = install(folder, mem_binary, package=False)
    (folder / "mem-py").unlink()
    root = tmp_path / "run"
    root.mkdir()
    done = call(command, PRE, root, CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE="true")
    assert b"mem-py" in done.stderr
    assert done.returncode != 0
