"""The process-mode runner itself: bytes pass through unchanged, and a hung run ends with its whole tree."""

import os
import subprocess
import sys
import time

import pytest
from support import process_mode


def python_command(code: str):
    return lambda _entry=None: [sys.executable, "-c", code]


def test_a_bare_carriage_return_survives_stdin_and_stdout(monkeypatch):
    echo = "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"
    monkeypatch.setattr(process_mode, "mem_command", python_command(echo))
    done = process_mode.run(None, [], dict(os.environ), None, "a\rb\nc\n")
    assert done.stdout == "a\rb\nc\n"


@pytest.mark.skipif(
    os.name == "nt", reason="the Windows kill (`taskkill /T`) is proven by the CI parity leg"
)
def test_a_timeout_kills_the_children_of_the_run(monkeypatch, tmp_path):
    pid_file = tmp_path / "pid"
    hang = (
        "import subprocess, sys, time\n"
        "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
        f"open({str(pid_file)!r}, 'w').write(str(p.pid))\n"
        "time.sleep(60)\n"
    )
    monkeypatch.setattr(process_mode, "mem_command", python_command(hang))
    monkeypatch.setattr(process_mode, "TIMEOUT", 2)
    with pytest.raises(subprocess.TimeoutExpired):
        process_mode.run(None, [], dict(os.environ), None, "")
    grandchild = int(pid_file.read_text())
    for _ in range(50):
        try:
            os.kill(grandchild, 0)
        except ProcessLookupError:
            return
        time.sleep(0.1)
    pytest.fail("the grandchild outlived the timeout")


def test_a_missing_binary_fails_in_rust_mode_instead_of_running_python(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path))
    for name in process_mode.RUST_BINARIES:
        entry = None if name == "mem" else name
        with pytest.raises(AssertionError, match="is missing"):
            process_mode.mem_command(entry)


def test_an_entry_without_a_binary_runs_python_in_rust_mode(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path))
    assert process_mode.mem_command("mem-auto")[-2:] == ["--bin", "mem-auto"]


def test_rust_only_is_rust_without_a_launcher(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_ONLY_MODE)
    assert process_mode.rust() and not process_mode.handover_allowed()
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    assert process_mode.rust() and process_mode.handover_allowed()
    binary = tmp_path / "mem"
    binary.write_text("")
    folder = tmp_path / "lay"
    folder.mkdir()
    process_mode._lay_out(str(folder), {"mem": binary}, None)
    assert [p.name for p in folder.iterdir()] == ["mem"]
