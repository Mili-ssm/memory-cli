"""`mem-synthesize --self-check`: the offline trial with a fake `claude` must keep passing."""

import subprocess

import pytest
from memory_cli.core import resources

pytestmark = pytest.mark.slow


def test_self_check_passes():
    done = subprocess.run(
        [*resources.mem_command("mem-synthesize"), "--self-check"],
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    assert done.returncode == 0, done.stdout + done.stderr
    assert "self-check passed" in done.stdout
