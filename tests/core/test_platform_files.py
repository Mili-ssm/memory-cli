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


# The Windows open logic, run on any system with the flag faked: a real race cannot be staged, so `os.open` is
# wrapped to do what another process would do just before the real open.


@pytest.fixture
def windows_open(monkeypatch):
    monkeypatch.setattr(files, "_WINDOWS", True)
    monkeypatch.setattr(files, "_is_windows_link", lambda info: False)
    opened: list[int] = []
    real_open = os.open

    def before_open(action):
        def wrapper(path, flags, mode=0o777):
            opened.append(flags)
            action(path)
            return real_open(path, flags, mode)

        monkeypatch.setattr(files.os, "open", wrapper)

    return before_open, opened


def _symlink(link, target):
    try:
        link.symlink_to(target)
    except OSError as error:
        pytest.skip(f"this runner may not create symlinks: {error}")


def test_o_trunc_truncates_only_after_the_opened_file_is_the_one_lstat_saw(tmp_path, windows_open):
    before_open, opened = windows_open
    before_open(lambda path: None)
    target = tmp_path / "f.txt"
    target.write_bytes(b"old content")
    fd = files.open_nofollow(target, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    os.close(fd)
    assert target.read_bytes() == b""
    assert not opened[0] & os.O_TRUNC  # the open itself never truncates


def test_a_link_swapped_in_before_an_o_trunc_open_keeps_its_target_untouched(
    tmp_path, windows_open
):
    before_open, _ = windows_open
    victim = tmp_path / "victim.txt"
    victim.write_bytes(b"precious")
    path = tmp_path / "f.txt"
    path.write_bytes(b"mine")

    def swap(opening):
        opening.unlink()
        _symlink(opening, victim)

    before_open(swap)
    with pytest.raises(OSError) as refused:
        files.open_nofollow(path, os.O_WRONLY | os.O_TRUNC)
    assert _is_refusal(refused.value)
    assert victim.read_bytes() == b"precious"


def test_a_missing_file_is_created_exclusively_so_a_planted_link_is_never_followed(
    tmp_path, windows_open
):
    before_open, opened = windows_open
    victim = tmp_path / "victim.txt"
    victim.write_bytes(b"precious")
    path = tmp_path / "f.txt"
    before_open(lambda planted: planted.is_symlink() or _symlink(planted, victim))  # planted once
    with pytest.raises(
        OSError
    ) as refused:  # EEXIST from the exclusive create, then the retry sees the link
        files.open_nofollow(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    assert _is_refusal(refused.value)
    assert opened[0] & os.O_EXCL
    assert victim.read_bytes() == b"precious"


def test_a_file_that_appears_after_lstat_is_retried_a_bounded_number_of_times(
    tmp_path, windows_open, monkeypatch
):
    path = tmp_path / "f.txt"
    path.write_bytes(b"x")
    monkeypatch.setattr(
        files, "_lstat_refusing_links", lambda p: None
    )  # always "missing" at the check
    calls = []
    real_open = os.open

    def spy(p, flags, mode=0o777):
        calls.append(flags)
        return real_open(p, flags, mode)

    monkeypatch.setattr(files.os, "open", spy)
    with pytest.raises(FileExistsError):
        files.open_nofollow(path, os.O_WRONLY | os.O_CREAT, 0o600)
    assert len(calls) == files._CREATE_TRIES


def test_a_missing_file_without_o_creat_is_not_found(tmp_path, windows_open):
    with pytest.raises(FileNotFoundError):
        files.open_nofollow(tmp_path / "none", os.O_WRONLY)
    with pytest.raises(FileNotFoundError):
        files.open_read(tmp_path / "none", follow_symlinks=False)


@pytest.mark.parametrize(
    ("value", "windows", "refused"),
    [
        ("\\\\server\\share\\x", True, True),
        ("\\\\?\\C:\\x", True, True),
        ("\\\\.\\pipe\\x", True, True),
        ("//server/share", True, True),
        ("/\\srv\\share", True, True),
        ("\\/srv\\share", True, True),
        ("//srv", True, True),
        ("\\??\\UNC\\srv\\share", True, True),
        ("/??/UNC/srv", True, True),
        ("C:\\Users\\u", True, False),
        ("relative\\dir", True, False),
        ("/home/u", True, False),
        ("//server/share", False, False),  # POSIX: a leading `//` is a local path
    ],
)
def test_unc_and_device_paths_are_refused_on_windows_only(monkeypatch, value, windows, refused):
    monkeypatch.setattr(files, "_WINDOWS", windows)
    assert files.is_remote_or_device_path(value) is refused
