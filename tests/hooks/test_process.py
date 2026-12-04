"""`mem hook` in a real process: the deadline on an open stdin, and the fast start (no heavy modules)."""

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


@pytest.mark.parametrize("event", ["no-such-event", "offload-policy", "subagent-start"])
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


def test_mem_still_loads_for_every_other_command():
    code = "import sys; from memory_cli import launcher; launcher.main(['protocol']); print('memory_cli.mem' in sys.modules)"
    done = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert done.stdout.splitlines()[-1] == "True", done.stderr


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
