"""`core/mem_child.py`: the one busy-retrying runner of `mem` children and the hardened session environment."""

import subprocess
from pathlib import Path

import pytest
from memory_cli.core import mem_child, write_lock
from memory_cli.core.platform import executables
from support.paths import PACKAGE

HARDENED = "NODEFAULTCURRENTDIRECTORYINEXEPATH"


class Runs:
    """A stand-in for `subprocess.run`: answers with the exit codes in turn (an exception is raised) and keeps the calls."""

    def __init__(self, *answers: int | BaseException) -> None:
        self.answers: list[int | BaseException] = list(answers)
        self.calls: list[tuple[list[str], dict]] = []

    def __call__(self, cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        self.calls.append((cmd, dict(kwargs)))
        answer = self.answers[min(len(self.calls), len(self.answers)) - 1]
        if isinstance(answer, BaseException):
            raise answer
        return subprocess.CompletedProcess(cmd, answer, "out", "err")


@pytest.fixture
def runs(monkeypatch: pytest.MonkeyPatch) -> Runs:
    monkeypatch.setattr(write_lock, "BUSY_PAUSE", 0)
    fake = Runs(0)
    monkeypatch.setattr(mem_child.subprocess, "run", fake)
    return fake


def test_session_env_is_hardened_on_windows(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    assert mem_child.session_env(tmp_path)[HARDENED] == "1"


def test_session_env_is_left_alone_on_posix(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", False)
    assert HARDENED not in mem_child.session_env(tmp_path)


def test_run_passes_its_arguments_to_the_child(runs: Runs, tmp_path: Path) -> None:
    done = mem_child.run(["mem", "x"], {"K": "v"}, cwd=tmp_path, stdin="in", timeout=7)
    assert done is not None and done.returncode == 0
    cmd, kwargs = runs.calls[0]
    assert cmd == ["mem", "x"]
    assert (kwargs["cwd"], kwargs["input"], kwargs["timeout"]) == (tmp_path, "in", 7)
    assert kwargs["env"]["K"] == "v"


def test_run_retries_a_busy_child_and_notes_it(runs: Runs) -> None:
    runs.answers = [write_lock.BUSY_EXIT, 0]
    notes: list[str] = []
    done = mem_child.run(["mem"], {}, note=notes.append)
    assert done is not None and done.returncode == 0
    assert len(runs.calls) == 2
    assert notes == [
        f"mem busy (exit {write_lock.BUSY_EXIT}): retry 1 of {write_lock.BUSY_RETRIES}"
    ]


@pytest.mark.parametrize("error", [FileNotFoundError("mem"), subprocess.TimeoutExpired(["mem"], 1)])
def test_run_answers_none_when_the_child_cannot_run_or_times_out(
    runs: Runs, error: BaseException
) -> None:
    runs.answers = [error]
    notes: list[str] = []
    assert mem_child.run(["mem"], {}, note=notes.append) is None
    assert notes == [f"mem could not run ({type(error).__name__})"]
    assert len(runs.calls) == 1  # a child that could not run is not retried


def test_mem_raises_when_the_child_cannot_start(runs: Runs, tmp_path: Path) -> None:
    runs.answers = [FileNotFoundError("mem")]
    with pytest.raises(OSError, match="could not run"):
        mem_child.mem(tmp_path, {}, "check")


def test_only_mem_child_retries_busy_children() -> None:
    callers = sorted(
        path.relative_to(PACKAGE).as_posix()
        for path in PACKAGE.rglob("*.py")
        if "run_retrying(" in path.read_text(encoding="utf-8") and path.name != "write_lock.py"
    )
    assert callers == ["core/mem_child.py"]
