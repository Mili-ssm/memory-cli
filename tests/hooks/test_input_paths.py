"""Hook input never reaches a network share or a device: on Windows a UNC or device `cwd` / `transcript_path` is
treated as absent. Faked on any system: `//tmp/x` is a real local path on POSIX, so a refusal here is the guard's."""

import io
import json
import sys
from pathlib import Path

import pytest
from memory_cli.capture import auto as capture_auto
from memory_cli.capture import sweep
from memory_cli.commands import hooks as hook_commands
from memory_cli.core.platform import files
from memory_cli.hooks import input as hook_input


@pytest.fixture
def folder(tmp_path: Path) -> Path:
    (tmp_path / "t.jsonl").write_text("{}\n", encoding="utf-8")
    return tmp_path


def _unc(path: Path) -> str:
    return "/" + str(path)  # `//tmp/...`: UNC-looking on Windows, the same local folder on POSIX


def test_project_folder_takes_a_local_cwd_and_ignores_a_unc_or_device_one(
    folder: Path, monkeypatch, tmp_path: Path
):
    monkeypatch.chdir(tmp_path)
    other = folder / "sub"
    other.mkdir()
    monkeypatch.setattr(files, "_WINDOWS", True)
    assert hook_input.project_folder({"cwd": str(other)}) == other
    assert hook_input.project_folder({"cwd": _unc(other)}) == Path.cwd()
    assert hook_input.project_folder({"cwd": "\\\\server\\share"}) == Path.cwd()
    assert hook_input.project_folder({"cwd": "\\\\?\\C:\\x"}) == Path.cwd()
    if sys.platform != "win32":  # `//tmp/x` names the same folder only on POSIX
        monkeypatch.setattr(files, "_WINDOWS", False)
        assert hook_input.project_folder({"cwd": _unc(other)}) == Path(
            _unc(other)
        )  # POSIX keeps it


def test_capture_hook_input_drops_a_unc_transcript_or_cwd(folder: Path, monkeypatch):
    def read(payload: dict):
        monkeypatch.setattr("sys.stdin", io.StringIO(json.dumps(payload)))
        return capture_auto.hook_input()

    good = {"transcript_path": str(folder / "t.jsonl"), "cwd": str(folder)}
    monkeypatch.setattr(files, "_WINDOWS", True)
    assert read(good) == (folder / "t.jsonl", folder)
    assert read({**good, "transcript_path": _unc(folder / "t.jsonl")}) is None
    assert read({**good, "cwd": _unc(folder)}) is None


def test_sweep_drops_a_unc_transcript(folder: Path, monkeypatch):
    monkeypatch.setattr(files, "_WINDOWS", True)
    assert (
        sweep._swept_transcript({"transcript_path": str(folder / "t.jsonl")}) == folder / "t.jsonl"
    )
    assert sweep._swept_transcript({"transcript_path": _unc(folder / "t.jsonl")}) is None


def test_hook_scope_cwd_falls_back_to_the_current_folder_for_a_unc_cwd(
    folder: Path, monkeypatch, tmp_path: Path
):
    monkeypatch.chdir(tmp_path)
    sub = folder / "s"
    sub.mkdir()
    monkeypatch.setattr(files, "_WINDOWS", True)
    assert hook_commands._hook_cwd({"cwd": str(sub)}) == sub
    assert hook_commands._hook_cwd({"cwd": _unc(sub)}) == Path.cwd()
