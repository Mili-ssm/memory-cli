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
