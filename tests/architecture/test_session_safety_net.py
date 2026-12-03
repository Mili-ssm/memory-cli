"""A test that undoes its own monkeypatching still cannot reach the owner's real home, config, state or store."""

from __future__ import annotations

import os
from pathlib import Path

from memory_cli.core import config
from memory_cli.memories import locations


def _under(path: Path | None, root: Path) -> bool:
    return path is not None and root in {path, *path.parents}


def test_after_monkeypatch_undo_every_location_stays_in_the_session_folder(
    monkeypatch, session_net
):
    root, before = session_net
    session = Path(root)
    real_home = before["HOME"]
    assert real_home is None or Path(real_home) != session
    monkeypatch.undo()  # back to what the process had before the test: the net, not the real environment
    env = os.environ
    for name in ("MEM_STORE", "MEM_DATA", "MEM_PROJECT", "MEM_PROJECT_ID", "MEM_SANDBOX"):
        assert name not in env
    assert _under(config.config_dir(env), session)
    assert _under(config.default_store_path(env), session)
    assert _under(locations._data_dir(env), session)
    assert _under(Path.home(), session)
    if real_home:
        for path in (
            config.config_dir(env),
            config.default_store_path(env),
            locations._data_dir(env),
        ):
            assert path is not None and not _under(path, Path(real_home))
