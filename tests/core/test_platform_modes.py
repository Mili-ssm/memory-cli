"""The mode seam (`core/platform/modes.py`): both branches run on every system, with the platform flag faked."""

import os
import stat
import sys
from types import SimpleNamespace

import pytest
from memory_cli.core.platform import modes

posix = pytest.mark.skipif(sys.platform == "win32", reason="real POSIX modes")


@pytest.fixture
def windows(monkeypatch):
    monkeypatch.setattr(modes, "WINDOWS", True)


@posix
def test_chmod_fd_sets_the_mode_of_the_open_file(tmp_path):
    path = tmp_path / "f"
    with path.open("wb") as f:
        modes.chmod_fd(f.fileno(), 0o600)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600


@posix
def test_umask_reads_the_mask_and_leaves_it_unchanged():
    before = os.umask(0o027)
    try:
        assert modes.umask() == 0o027
        assert modes.umask() == 0o027
    finally:
        os.umask(before)


@posix
def test_owned_by_me_compares_the_user_id():
    assert modes.owned_by_me(SimpleNamespace(st_uid=os.getuid()))  # type: ignore[arg-type]
    assert not modes.owned_by_me(SimpleNamespace(st_uid=os.getuid() + 1))  # type: ignore[arg-type]


def test_windows_chmod_fd_does_nothing(windows, monkeypatch):
    monkeypatch.setattr(os, "fchmod", lambda *_: pytest.fail("fchmod called"), raising=False)
    modes.chmod_fd(-1, 0o600)


def test_windows_umask_is_the_usual_022(windows):
    assert modes.umask() == 0o022


def test_windows_owner_is_never_checked(windows):
    assert modes.owned_by_me(SimpleNamespace(st_uid=12345))  # type: ignore[arg-type]


@posix
def test_has_mode_compares_the_permission_bits(tmp_path):
    path = tmp_path / "f"
    path.write_text("")
    path.chmod(0o640)
    assert modes.has_mode(path, 0o640)
    assert not modes.has_mode(path, 0o600)


def test_windows_has_mode_is_always_true(windows, tmp_path):
    assert modes.has_mode(tmp_path, 0o000)
