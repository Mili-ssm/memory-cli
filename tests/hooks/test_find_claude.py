"""`find_claude`: the `claude` binary that runs the hook's session (port of `find-claude.sh`)."""

import os

import pytest
from memory_cli.core.platform import executables, processes
from memory_cli.hooks import find_claude


@pytest.fixture(autouse=True)
def no_parent(monkeypatch):
    """The parent of the test process is not `claude`, whatever runs the suite."""
    monkeypatch.setattr(processes, "parent_executable", lambda: None)


def _program(folder, name="claude"):
    folder.mkdir(exist_ok=True)
    found = folder / name
    found.write_text("")
    found.chmod(0o755)
    return found


def _claude_name() -> str:
    return "claude.exe" if executables.WINDOWS else "claude"


def test_the_execpath_variable_wins_over_everything(monkeypatch, tmp_path):
    monkeypatch.setattr(processes, "parent_executable", lambda: "/opt/bin/claude")
    _program(tmp_path / "bin", _claude_name())
    env = {"CLAUDE_CODE_EXECPATH": "/x/claude", "PATH": str(tmp_path / "bin")}
    assert find_claude.find_claude(env) == "/x/claude"


@pytest.mark.parametrize("parent", ["/opt/bin/claude", "/opt/bin/claude.exe"])
def test_a_claude_parent_process_is_taken(monkeypatch, parent):
    monkeypatch.setattr(processes, "parent_executable", lambda: parent)
    assert find_claude.find_claude({}) == parent


def test_another_parent_is_ignored_and_the_path_is_searched(monkeypatch, tmp_path):
    monkeypatch.setattr(processes, "parent_executable", lambda: "/usr/bin/bash")
    found = _program(tmp_path / "bin", _claude_name())
    path = f"{tmp_path / 'none'}{os.pathsep}{tmp_path / 'bin'}"
    assert find_claude.find_claude({"PATH": path}) == str(found)


def test_the_path_is_searched_when_there_is_no_parent(tmp_path):
    found = _program(tmp_path / "bin", _claude_name())
    assert find_claude.find_claude({"PATH": str(tmp_path / "bin")}) == str(found)


def test_the_result_is_empty_when_there_is_none(tmp_path):
    assert not find_claude.find_claude({"PATH": str(tmp_path)})
    assert not find_claude.find_claude({})


def test_relative_path_entries_are_never_searched(tmp_path, monkeypatch):
    _program(tmp_path / "bin", _claude_name())
    monkeypatch.chdir(tmp_path)
    for path in ("bin", ".", "", f"bin{os.pathsep}."):
        assert not find_claude.find_claude({"PATH": path})


def test_an_absolute_entry_matches_after_a_relative_one(tmp_path):
    found = _program(tmp_path / "bin", _claude_name())
    assert find_claude.find_claude({"PATH": f"bin{os.pathsep}{tmp_path / 'bin'}"}) == str(found)


def test_a_windows_cmd_shim_is_found_when_no_exe_exists(monkeypatch, tmp_path):
    monkeypatch.setattr(executables, "WINDOWS", True)
    shim = _program(tmp_path / "bin", "claude.cmd")
    assert find_claude.find_claude({"PATH": str(tmp_path / "bin")}) == str(shim)


def test_a_windows_exe_is_preferred_to_the_cmd_shim(monkeypatch, tmp_path):
    monkeypatch.setattr(executables, "WINDOWS", True)
    _program(tmp_path / "bin", "claude.cmd")
    exe = _program(tmp_path / "bin", "claude.exe")
    assert find_claude.find_claude({"PATH": str(tmp_path / "bin")}) == str(exe)
