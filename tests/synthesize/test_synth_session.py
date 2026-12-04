"""Background sessions run in a sandbox: scoped reads, a `mem` allow-list, no network, body files under the roots."""

import os
import subprocess

from memory_cli.core import headless
from memory_cli.synthesize import pipeline as sp

USAGE_ERROR = 2  # the exit code of a refused `mem` call


def test_run_session_scopes_reads_and_sets_the_sandbox(monkeypatch, tmp_path):
    seen = {}

    def fake_run(cmd, **kwargs):
        seen.update(cmd=cmd, env=kwargs["env"])
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    monkeypatch.setattr(headless.subprocess, "run", fake_run)
    store, work = tmp_path / "store", tmp_path / "work"
    store.mkdir()
    work.mkdir()
    env = {"PATH": "/bin"}
    sp.run_session(
        "claude",
        "haiku",
        "p",
        work,
        tmp_path / "s.json",
        env=env,
        log=tmp_path / "log",
        read_roots=[store, work],
    )
    cmd = seen["cmd"]
    assert "Read" not in cmd and "Grep" not in cmd and "Glob" not in cmd
    for tool in ("Read", "Grep", "Glob"):
        assert f"{tool}({headless.permission_path(store)}/**)" in cmd
    assert (
        "Bash(mem *)" not in cmd and "Bash(mem show*)" in cmd and "Bash(mem synthesis edit*)" in cmd
    )
    assert not any(c.startswith(("Bash(mem import", "Bash(mem fetch")) for c in cmd)
    assert seen["env"]["MEM_SANDBOX"] == "1"
    assert seen["env"]["MEM_SANDBOX_ROOTS"].split(os.pathsep) == [str(store), str(work)]
    assert "MEM_SANDBOX" not in env  # the caller's environment is left alone
