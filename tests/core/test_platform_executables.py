"""core/platform/executables.py: lookup by name on both systems (the flag is faked) and the stub launcher."""

import os
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli.core.platform import executables


def test_posix_finds_only_an_executable_file_named_exactly(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", False)
    plain = tmp_path / "mem"
    plain.write_text("x", encoding="utf-8", newline="\n")
    if sys.platform != "win32":  # Windows has no execute bit: `os.access` accepts any file
        assert executables.find_in(tmp_path, "mem") is None
    plain.chmod(0o755)
    assert executables.find_in(tmp_path, "mem") == plain
    (tmp_path / "other.exe").write_text("x", encoding="utf-8", newline="\n")
    assert executables.find_in(tmp_path, "other") is None
    assert not executables.is_script(tmp_path / "claude.cmd")


@pytest.mark.parametrize("suffix", [".exe", ".cmd", ".bat"])
def test_windows_finds_exe_cmd_and_bat(tmp_path: Path, monkeypatch, suffix: str):
    monkeypatch.setattr(executables, "_WINDOWS", True)
    assert executables.find_in(tmp_path, "mem") is None
    found = tmp_path / f"mem{suffix}"
    found.write_text("x", encoding="utf-8", newline="\n")  # no execute bit: Windows has none
    assert executables.find_in(tmp_path, "mem") == found
    assert executables.is_script(found) == (suffix != ".exe")
    (tmp_path / "mem.txt").write_text("x", encoding="utf-8", newline="\n")
    assert not executables.is_executable(tmp_path / "mem.txt")


def test_windows_prefers_exe_over_a_script(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", True)
    for name in ("mem.cmd", "mem.exe"):
        (tmp_path / name).write_text("x", encoding="utf-8", newline="\n")
    assert executables.find_in(tmp_path, "mem") == tmp_path / "mem.exe"


def test_the_python_launcher_runs_the_code_with_its_arguments(tmp_path: Path):
    launcher = executables.write_python_launcher(
        tmp_path, "tool", "import sys\nprint('|'.join(sys.argv[1:]))\n"
    )
    assert launcher.suffix == (".cmd" if sys.platform == "win32" else "")
    done = subprocess.run(
        [str(launcher), "a", "b"], capture_output=True, text=True, check=True, timeout=30
    )
    assert done.stdout.strip() == "a|b"


def test_the_windows_launcher_is_a_crlf_cmd_next_to_its_script(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", True)
    launcher = executables.write_python_launcher(tmp_path, "tool", "print(1)\n")
    assert launcher == tmp_path / "tool.cmd" and (tmp_path / "tool.py").is_file()
    assert launcher.read_bytes() == f'@"{sys.executable}" "%~dp0tool.py" %*\r\n'.encode()


def _plant(folder: Path, file_name: str) -> Path:
    folder.mkdir(exist_ok=True)
    planted = folder / file_name
    planted.write_text("x", encoding="utf-8", newline="\n")
    planted.chmod(0o755)
    return planted


@pytest.mark.parametrize(
    ("windows", "planted"),
    [(False, "git"), (True, "git.exe"), (True, "claude.bat"), (True, "codex.cmd")],
)
def test_a_program_planted_in_the_current_folder_is_never_chosen(
    tmp_path: Path, monkeypatch, windows: bool, planted: str
):
    """A hook runs in the user's project: `.` first on Windows (CreateProcess, `shutil.which`) lets a repo plant it."""
    monkeypatch.setattr(executables, "_WINDOWS", windows)
    project, real = tmp_path / "project", tmp_path / "real"
    _plant(project, planted)
    monkeypatch.chdir(project)
    name = planted.split(".", maxsplit=1)[0]
    scripts = planted.endswith((".cmd", ".bat"))
    mixed = os.pathsep.join(["", ".", str(real)])
    assert executables.resolve(name, str(real), allow_script=scripts) is None
    assert executables.resolve(name, mixed, allow_script=scripts) is None
    found = _plant(real, planted)
    assert executables.resolve(name, mixed, allow_script=scripts) == str(found)


def test_a_relative_path_entry_is_ignored(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", False)
    _plant(tmp_path / "bin", "tool")
    monkeypatch.chdir(tmp_path)
    assert executables.resolve("tool", "bin") is None
    assert executables.resolve("tool", str(tmp_path / "bin")) == str(tmp_path / "bin" / "tool")


def test_resolve_reads_the_path_variable_and_takes_the_first_absolute_entry(
    tmp_path: Path, monkeypatch
):
    monkeypatch.setattr(executables, "_WINDOWS", False)
    first = _plant(tmp_path / "a", "tool")
    _plant(tmp_path / "b", "tool")
    monkeypatch.setenv("PATH", os.pathsep.join([str(tmp_path / "a"), str(tmp_path / "b")]))
    assert executables.resolve("tool") == str(first)
    monkeypatch.setenv("PATH", "")
    assert executables.resolve("tool") is None


def test_windows_finds_a_cmd_script_in_an_absolute_entry_and_prefers_exe(
    tmp_path: Path, monkeypatch
):
    monkeypatch.setattr(executables, "_WINDOWS", True)
    script = _plant(tmp_path, "codex.cmd")
    assert executables.resolve("codex", str(tmp_path), allow_script=True) == str(script)
    exe = _plant(tmp_path, "codex.exe")
    assert executables.resolve("codex", str(tmp_path), allow_script=True) == str(exe)


def test_program_raises_file_not_found_where_a_missing_bare_name_would(tmp_path: Path):
    with pytest.raises(FileNotFoundError):
        executables.program("no-such-program-xyz", str(tmp_path))


def test_system_program_is_under_system32_whatever_the_path(monkeypatch):
    monkeypatch.setenv("SYSTEMROOT", "C:/Windows")
    monkeypatch.setenv("PATH", "")
    assert Path(executables.system_program("taskkill")) == Path("C:/Windows/System32/taskkill.exe")


def test_a_script_is_chosen_only_when_allowed(tmp_path: Path, monkeypatch):
    """`cmd.exe` re-reads `& | ^` in an argument: a `git.cmd` must never take `git -C <folder named x&evil>`."""
    monkeypatch.setattr(executables, "_WINDOWS", True)
    _plant(tmp_path, "git.cmd")
    _plant(tmp_path, "claude.cmd")
    assert executables.resolve("git", str(tmp_path)) is None
    with pytest.raises(FileNotFoundError):
        executables.program("git", str(tmp_path))
    assert executables.resolve("claude", str(tmp_path), allow_script=True) == str(
        tmp_path / "claude.cmd"
    )
    assert executables.program("claude", str(tmp_path), allow_script=True) == str(
        tmp_path / "claude.cmd"
    )
    exe = _plant(tmp_path, "git.exe")
    assert executables.program("git", str(tmp_path)) == str(exe)


def test_find_in_never_searches_a_folder_that_is_not_absolute(tmp_path: Path, monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", False)
    monkeypatch.chdir(tmp_path)
    _plant(tmp_path / "bin", "tool")
    assert executables.find_in("bin", "tool") is None
    assert executables.find_in(tmp_path / "bin", "tool") is not None


def test_cmd_special_characters_include_delayed_expansion_but_not_the_parentheses():
    """`Read(//c/x)` permission rules sit in every claude argv: refusing `(` would refuse every `claude.cmd` run."""
    for char in "!&|<>^%":
        assert executables.script_unsafe_char(["a" + char]) == char
    assert executables.script_unsafe_char(["Read(//c/x)"]) is None


def test_harden_env_sets_the_cwd_exe_guard_on_windows_only(monkeypatch):
    monkeypatch.setattr(executables, "_WINDOWS", False)
    assert "NODEFAULTCURRENTDIRECTORYINEXEPATH" not in executables.harden_env({})
    monkeypatch.setattr(executables, "_WINDOWS", True)
    assert executables.harden_env({})["NODEFAULTCURRENTDIRECTORYINEXEPATH"] == "1"
