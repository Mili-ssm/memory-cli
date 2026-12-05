"""`mem hook` in a real process: the deadline on an open stdin, and the fast start (no heavy modules)."""

import os
import subprocess
import sys
import time

import pytest
from support.paths import ENGINE

pytestmark = pytest.mark.slow

CHECK = (
    "import sys; from memory_cli import launcher; "
    "code = launcher.main(['hook', sys.argv[1]]); "
    "loaded = sorted(m for m in sys.modules if m == 'memory_cli.mem' or m.startswith('memory_cli.commands')); "
    "print(loaded); sys.exit(code)"
)


@pytest.mark.parametrize(
    "event",
    [
        "no-such-event",
        "offload-policy",
        "post-compact",
        "pre-compact",
        "session-end",
        "session-env",
        "session-start-sync",
        "subagent-start",
    ],
)
def test_mem_hook_loads_neither_mem_nor_the_command_modules(event):
    done = subprocess.run(
        [sys.executable, "-c", CHECK, event],
        check=False,
        cwd=ENGINE,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout.splitlines()[-1] == "[]"  # after what the hook printed
    assert ("unknown event" in done.stderr) is (event == "no-such-event")


def test_session_index_status_loads_no_command_module(tmp_path):
    env = {**os.environ, "MEM_DATA": str(tmp_path)}
    (tmp_path / "cli-status").write_text("memory: status\n", encoding="utf-8")
    code = (
        "import sys; from memory_cli import launcher; "
        "code = launcher.main(['hook', 'session-index', 'status']); "
        "print([m for m in sys.modules if m == 'memory_cli.mem' or m.startswith('memory_cli.commands')]); "
        "sys.exit(code)"
    )
    done = subprocess.run(
        [sys.executable, "-c", code],
        check=False,
        cwd=ENGINE,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
        env=env,
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout.splitlines() == ["memory: status", "[]"]


def test_mem_still_loads_for_every_other_command():
    code = "import sys; from memory_cli import launcher; launcher.main(['protocol']); print('memory_cli.mem' in sys.modules)"
    done = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert done.stdout.splitlines()[-1] == "True", done.stderr


def test_other_commands_do_not_load_the_hook_modules():
    code = (
        "import sys; from memory_cli import launcher; launcher.main(['protocol']); "
        "print(sorted(m for m in sys.modules if m.startswith('memory_cli.hooks')))"
    )
    done = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert done.stdout.splitlines()[-1] == "[]", done.stderr


def test_an_open_stdin_does_not_block_a_hook(tmp_path):
    code = (
        "import sys; from memory_cli.hooks import dispatch, registry; "
        "registry.HANDLERS['probe'] = lambda hook: print(repr(hook.raw)) or 0; "
        "sys.exit(dispatch.run(['probe'], deadline=0.3))"
    )
    started = time.monotonic()
    with subprocess.Popen(
        [sys.executable, "-c", code],
        cwd=ENGINE,
        stdin=subprocess.PIPE,  # never written, never closed
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ) as proc:
        out, err = proc.communicate(timeout=15)
    assert proc.returncode == 0, err
    assert out == "''\n"
    assert time.monotonic() - started < 10


def test_hook_output_is_utf8_bytes_without_newline_translation_whatever_the_console_encoding():
    """Non-ASCII text and an undecodable byte come out unchanged and newlines are not translated (byte identity)."""
    code = (
        "import sys; from memory_cli.hooks import dispatch, registry; "
        "registry.HANDLERS['probe'] = lambda hook: print('caf\\u00e9\\n\\udcff end', end='') or 0; "
        "sys.exit(dispatch.run(['probe'], deadline=0.3))"
    )
    done = subprocess.run(
        [sys.executable, "-c", code],
        cwd=ENGINE,
        input=b"{}",
        capture_output=True,
        check=False,
        timeout=30,
        env={**os.environ, "PYTHONIOENCODING": "cp1252", "PYTHONUTF8": "0"},
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout == "café\n".encode() + b"\xff end"
