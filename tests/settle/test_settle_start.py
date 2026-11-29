"""The write-path trigger starts the settle child from the installed package, never a `mem` found on PATH."""

import datetime
import os

from memory_cli.core import resources
from memory_cli.settle import state as settle_state
from support.paths import PACKAGE


def test_the_write_path_starts_the_installed_package_not_a_mem_on_path(monkeypatch, tmp_path):
    started = []
    monkeypatch.setattr(
        settle_state.subprocess, "Popen", lambda cmd, **kw: started.append((cmd, kw["env"]))
    )
    monkeypatch.setattr(settle_state.settle_verdicts, "due", lambda *_: object())
    environ = {settle_state.ENV_FLAG: "1", "PYTHONPATH": "/elsewhere"}
    assert settle_state.maybe_start(tmp_path, None, environ, 0.0, datetime.date(2026, 1, 1))
    [(cmd, env)] = started
    assert cmd[: len(resources.mem_command("mem-settle"))] == resources.mem_command("mem-settle")
    assert env["PYTHONPATH"].split(os.pathsep) == [str(PACKAGE.parent), "/elsewhere"]
