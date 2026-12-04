"""core/platform/executables.py: lookup by name on both systems (the flag is faked) and the stub launcher."""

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
