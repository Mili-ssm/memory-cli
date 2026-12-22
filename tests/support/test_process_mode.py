"""The process-mode runner itself: bytes pass through unchanged, and a hung run ends with its whole tree."""

import os
import shutil
import subprocess
import sys
import sysconfig
import time
from pathlib import Path

import pytest
from support import process_mode


def python_command(code: str):
    return lambda _entry=None: [sys.executable, "-c", code]


def test_a_bare_carriage_return_survives_stdin_and_stdout(monkeypatch):
    echo = "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"
    monkeypatch.setattr(process_mode, "mem_command", python_command(echo))
    done = process_mode.run(None, [], dict(os.environ), None, "a\rb\nc\n")
    assert done.stdout == "a\rb\nc\n"


@pytest.mark.skipif(
    os.name == "nt", reason="the Windows kill (`taskkill /T`) is proven by the CI parity leg"
)
def test_a_timeout_kills_the_children_of_the_run(monkeypatch, tmp_path):
    pid_file = tmp_path / "pid"
    hang = (
        "import subprocess, sys, time\n"
        "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
        f"open({str(pid_file)!r}, 'w').write(str(p.pid))\n"
        "time.sleep(60)\n"
    )
    monkeypatch.setattr(process_mode, "mem_command", python_command(hang))
    monkeypatch.setattr(process_mode, "TIMEOUT", 2)
    with pytest.raises(subprocess.TimeoutExpired):
        process_mode.run(None, [], dict(os.environ), None, "")
    grandchild = int(pid_file.read_text())
    for _ in range(50):
        try:
            os.kill(grandchild, 0)
        except ProcessLookupError:
            return
        time.sleep(0.1)
    pytest.fail("the grandchild outlived the timeout")


def test_a_missing_binary_fails_in_rust_mode_instead_of_running_python(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path))
    for name in process_mode.RUST_BINARIES:
        entry = None if name == "mem" else name
        with pytest.raises(AssertionError, match="is missing"):
            process_mode.mem_command(entry)


def test_an_entry_without_a_binary_runs_python_in_rust_mode(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path))
    assert process_mode.mem_command("mem-corroborate")[-2:] == ["--bin", "mem-corroborate"]


def test_rust_only_is_rust_without_a_launcher(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_ONLY_MODE)
    assert process_mode.rust() and not process_mode.handover_allowed()
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    assert process_mode.rust() and process_mode.handover_allowed()
    binary = tmp_path / "mem"
    binary.write_text("")
    folder = tmp_path / "lay"
    folder.mkdir()
    process_mode._lay_out(str(folder), {"mem": binary}, None)
    assert [p.name for p in folder.iterdir()] == [process_mode._exe("mem")]


def test_rust_only_prepare_lays_out_the_binary_alone_and_counts_the_start(monkeypatch, tmp_path):
    built = tmp_path / "built"
    built.mkdir()
    binaries = {}
    for name in process_mode.shipped_and_unrouted():
        binaries[name] = built / process_mode._exe(name)
        binaries[name].write_text("")
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_ONLY_MODE)
    monkeypatch.setattr(process_mode, "_rust_binaries", lambda: binaries)
    monkeypatch.setitem(process_mode._RUST, "dir", None)
    monkeypatch.delenv(process_mode.RUST_DIR_VAR, raising=False)  # `prepare` sets it
    folder = process_mode.prepare()
    assert folder
    try:
        assert not any(p.name.startswith("mem-py") for p in Path(folder).rglob("*"))
        process_mode.reset_starts()
        assert process_mode.mem_command(None) == [str(process_mode._binary_path(folder, "mem"))]
        assert process_mode.starts() == (1, 0)

        process_mode.mem_command("mem-corroborate")  # no binary of its own: Python
        assert process_mode.starts() == (1, 1)
    finally:
        shutil.rmtree(folder)
        os.environ.pop(process_mode.RUST_DIR_VAR, None)


def test_a_binary_run_by_its_own_path_counts_as_a_rust_start(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_ONLY_MODE)
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path / "session"))
    process_mode.reset_starts()
    elsewhere = tmp_path / "lone"
    elsewhere.mkdir()
    process_mode.note_direct_start([str(elsewhere / process_mode._exe("mem")), "stats"])
    process_mode.note_direct_start([str(elsewhere / "mem-py")])  # the launcher is not a binary
    session = tmp_path / "session"
    session.mkdir()
    process_mode.note_direct_start([
        str(session / process_mode._exe("mem"))
    ])  # `mem_command` counted it
    assert process_mode.starts() == (1, 0)


def test_python_starts_by_a_tests_own_path_count_once(monkeypatch):
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_ONLY_MODE)
    process_mode.reset_starts()
    process_mode.note_direct_start([sys.executable, "-m", "memory_cli", "stats"])
    process_mode.note_direct_start([sys.executable, "-c", "pass"])
    process_mode.note_direct_start([
        sys.executable,
        "-P",
        "-m",
        "memory_cli",
    ])  # `mem_command` counted it
    scripts = Path(sysconfig.get_path("scripts"))
    process_mode.note_direct_start([str(scripts / "mem-py")])  # the Python oracle's launcher
    assert process_mode.starts() == (0, 3)


def test_the_hand_over_lines_of_a_run_are_recorded_by_kind(monkeypatch):
    shown = (
        "import sys; sys.stderr.write('mem: the Python launcher `mem-py` is not next to this binary\\n"
        "mem: hand-over (unported): a flag\\nmem: hand-over (unclassified)\\n')"
    )
    monkeypatch.setattr(process_mode, "mem_command", python_command(shown))
    process_mode.reset_starts()
    done = process_mode.run(None, [], dict(os.environ), None, "")
    assert "hand-over (unported)" in done.stderr  # the text is passed on unchanged
    assert process_mode.handover_kinds() == ["unclassified", "unported"]
    process_mode.reset_starts()
    assert process_mode.handover_kinds() == []


def test_an_unrouted_binary_is_reached_only_when_asked_for_by_name(monkeypatch, tmp_path):
    monkeypatch.setattr(process_mode, "UNROUTED_BINARIES", ("mem-unrouted",))
    monkeypatch.setitem(process_mode._RUST, "dir", str(tmp_path))
    binary = process_mode._binary_path(str(tmp_path), "mem-unrouted")
    binary.parent.mkdir(parents=True, exist_ok=True)
    binary.write_text("")
    assert "mem-unrouted" in process_mode.shipped_and_unrouted()
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.RUST_MODE)
    process_mode.reset_starts()
    assert process_mode.mem_command("mem-unrouted")[-2:] == ["--bin", "mem-unrouted"]
    assert process_mode.mem_command("mem-unrouted", native=True) == [str(binary)]
    assert process_mode.starts() == (1, 1)
    monkeypatch.setattr(process_mode, "_IMPL", process_mode.MODE)
    assert process_mode.mem_command("mem-unrouted", native=True)[-2:] == ["--bin", "mem-unrouted"]
