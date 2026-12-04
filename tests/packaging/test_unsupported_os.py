"""On native Windows the package stops at import with one clear line, until the port lands (ADR 0059)."""

import os
import subprocess
import sys

PROBE = "import sys; sys.platform = 'win32'; import memory_cli"


def _run(env_extra: dict[str, str]) -> subprocess.CompletedProcess[str]:
    env = {k: v for k, v in os.environ.items() if k != "MEM_UNSUPPORTED_OS_OK"} | env_extra
    return subprocess.run(
        [sys.executable, "-c", PROBE], capture_output=True, text=True, env=env, check=False
    )


def test_windows_import_exits_with_a_clear_message():
    result = _run({})
    assert result.returncode == 1
    assert "native Windows is not supported yet" in result.stderr
    assert "Traceback" not in result.stderr


def test_the_ci_probe_variable_lets_the_import_through():
    assert _run({"MEM_UNSUPPORTED_OS_OK": "1"}).returncode == 0
