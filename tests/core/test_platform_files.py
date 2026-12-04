"""The file seam (`core/platform/files.py`): the Windows branch runs on the CI Windows probe, the POSIX one is covered
by `test_safe_io`. Windows-only cases skip elsewhere."""

import errno
import os
import sys
import threading
import time

import pytest
from memory_cli.core.platform import files

windows = pytest.mark.skipif(sys.platform != "win32", reason="the Windows branch of the file seam")


def _is_refusal(error: OSError) -> bool:
    return error.errno == errno.ELOOP


def _junction(link, target):
    import _winapi  # ruff: ignore[import-outside-top-level, import-private-name]  (Windows only)

    _winapi.CreateJunction(str(target), str(link))


@windows
def test_a_regular_file_opens(tmp_path):
    target = tmp_path / "f.txt"
    target.write_bytes(b"data")
    fd = files.open_read(target, follow_symlinks=False)
    try:
        assert os.read(fd, 10) == b"data"
    finally:
        os.close(fd)


@windows
def test_a_symlink_is_refused(tmp_path):
    target = tmp_path / "f.txt"
    target.write_bytes(b"data")
    link = tmp_path / "link"
    try:
        link.symlink_to(target)
    except OSError as error:
        pytest.skip(f"this runner may not create symlinks: {error}")
    with pytest.raises(OSError) as refused:
        files.open_read(link, follow_symlinks=False)
    assert _is_refusal(refused.value)
    with pytest.raises(OSError) as refused_write:
        files.open_nofollow(link, os.O_WRONLY | os.O_CREAT, 0o600)
    assert _is_refusal(refused_write.value)
    assert files.is_link(link)


@windows
def test_a_junction_is_refused(tmp_path):
    folder = tmp_path / "real"
    folder.mkdir()
    (folder / "f.txt").write_bytes(b"data")
    link = tmp_path / "junction"
    _junction(link, folder)
    assert files.is_link(link)
    with pytest.raises(OSError) as refused:
        files.open_read(link, follow_symlinks=False)
    assert _is_refusal(refused.value)


@windows
def test_replace_retries_while_the_target_is_held_open(tmp_path):
    src, dst = tmp_path / "src", tmp_path / "dst"
    src.write_bytes(b"new")
    dst.write_bytes(b"old")
    held = os.open(
        dst, os.O_RDONLY
    )  # Python opens without sharing deletes: a replace over it fails

    def release():
        time.sleep(0.12)
        os.close(held)

    thread = threading.Thread(target=release)
    thread.start()
    try:
        files.replace(src, dst)
    finally:
        thread.join()
    assert dst.read_bytes() == b"new"


def test_replace_retries_a_permission_error_then_succeeds(tmp_path, monkeypatch):
    calls = []

    def flaky(src, dst):
        calls.append(1)
        if len(calls) < 3:
            raise PermissionError(errno.EACCES, "sharing violation")

    monkeypatch.setattr(files, "_RETRY_DELAY", 0)
    monkeypatch.setattr(files, "_WINDOWS", True)
    monkeypatch.setattr(os, "replace", flaky)
    files.replace("a", "b")
    assert len(calls) == 3


def test_replace_gives_up_after_the_bound_and_posix_never_retries(monkeypatch):
    calls = []

    def always(src, dst):
        calls.append(1)
        raise PermissionError(errno.EACCES, "denied")

    monkeypatch.setattr(files, "_RETRY_DELAY", 0)
    monkeypatch.setattr(os, "replace", always)
    monkeypatch.setattr(files, "_WINDOWS", True)
    with pytest.raises(PermissionError):
        files.replace("a", "b")
    assert len(calls) == files._RETRIES
    calls.clear()
    monkeypatch.setattr(files, "_WINDOWS", False)
    with pytest.raises(PermissionError):
        files.replace("a", "b")
    assert calls == [1]


def test_relpath_is_relative_on_one_drive(tmp_path):
    assert files.relpath(tmp_path / "a" / "b", tmp_path) == os.path.join("a", "b")


def test_relpath_gives_the_absolute_path_when_the_drives_differ(tmp_path, monkeypatch):
    def across_drives(path, start):
        raise ValueError("path is on mount 'C:', start on mount 'D:'")

    monkeypatch.setattr(files.os.path, "relpath", across_drives)
    assert files.relpath(tmp_path / "x", "elsewhere") == os.path.abspath(tmp_path / "x")
