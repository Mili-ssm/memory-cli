"""`mem hook <event>`: dispatch to a registered handler, and the rule that a hook never breaks the host session."""

import json
import os
import threading
from pathlib import Path

import pytest
from memory_cli.hooks import dispatch, registry
from memory_cli.hooks import input as hook_input
from memory_cli.hooks.input import HookInput
from support import waiting


@pytest.fixture
def seen(monkeypatch):
    """A handler registered as `probe`; the inputs it received."""
    inputs: list[HookInput] = []

    def probe(hook: HookInput) -> int:
        inputs.append(hook)
        print("handled")
        return 0

    monkeypatch.setitem(registry.HANDLERS, "probe", probe)
    monkeypatch.delenv(dispatch.HOST_ENV, raising=False)
    return inputs


def _stdin(tmp_path, text: str) -> int:
    path = tmp_path / "stdin"
    path.write_text(text, encoding="utf-8", newline="\n")
    return os.open(path, os.O_RDONLY)


def _run(tmp_path, text: str, *argv: str) -> int:
    fd = _stdin(tmp_path, text)
    try:
        return dispatch.run(["probe", *argv], stdin_fd=fd, deadline=2)
    finally:
        os.close(fd)


def test_dispatches_to_the_registered_handler(seen, tmp_path, capsys):
    assert _run(tmp_path, json.dumps({"cwd": str(tmp_path), "k": 1})) == 0
    out = capsys.readouterr()
    assert out.out == "handled\n"
    assert not out.err
    assert seen[0].payload == {"cwd": str(tmp_path), "k": 1}
    assert seen[0].raw.startswith("{")


def test_an_existing_cwd_is_the_project_and_the_process_does_not_change_folder(
    seen, tmp_path, monkeypatch
):
    here = tmp_path / "elsewhere"
    here.mkdir()
    monkeypatch.chdir(here)
    project = tmp_path / "project"
    project.mkdir()
    _run(tmp_path, json.dumps({"cwd": str(project)}))
    assert seen[0].project == project
    assert os.getcwd() == str(here)


@pytest.mark.parametrize("text", ['{"cwd": "/no/such/folder"}', '{"cwd": 5}', "{}", "", "[1]"])
def test_without_a_usable_cwd_the_project_is_the_current_folder(seen, tmp_path, monkeypatch, text):
    monkeypatch.chdir(tmp_path)
    _run(tmp_path, text)
    assert seen[0].project == tmp_path
    assert seen[0].payload is None or isinstance(seen[0].payload, dict)


@pytest.mark.parametrize(
    ("case", "host"),
    [
        (((), None), "claude"),
        (((), "codex"), "codex"),
        (((), "other"), "claude"),
        ((("--host", "codex"), None), "codex"),
        ((("--host", "claude"), "codex"), "claude"),
    ],
)
def test_host_comes_from_the_flag_then_mem_host_then_claude(
    seen, tmp_path, monkeypatch, case, host
):
    argv, env = case
    if env:
        monkeypatch.setenv(dispatch.HOST_ENV, env)
    _run(tmp_path, "{}", *argv)
    assert seen[0].host == host


def test_a_bad_host_exits_zero_without_running_the_handler(seen, tmp_path, capsys):
    assert _run(tmp_path, "{}", "--host", "vim") == 0
    assert seen == []
    assert capsys.readouterr().err.startswith("memory: hook:")


@pytest.mark.parametrize("argv", [["no-such-event"], [], ["--host", "claude"]])
def test_an_unknown_event_exits_zero_with_one_stderr_line(argv, capsys):
    assert dispatch.run(argv, stdin_fd=None) == 0
    out = capsys.readouterr()
    assert not out.out
    assert out.err.startswith("memory: hook: ") and out.err.count("\n") == 1


def test_input_that_is_not_json_reaches_the_handler_as_no_payload(seen, tmp_path, capsys):
    assert _run(tmp_path, "{not json") == 0
    out = capsys.readouterr()
    assert [(hook.payload, hook.raw) for hook in seen] == [(None, "{not json")]
    assert out.out == "handled\n" and not out.err


def test_a_handler_exception_exits_zero_with_one_stderr_line(monkeypatch, tmp_path, capsys):
    def boom(_hook: HookInput) -> int:
        raise RuntimeError("broken")

    monkeypatch.setitem(registry.HANDLERS, "probe", boom)
    assert _run(tmp_path, "{}") == 0
    out = capsys.readouterr()
    assert not out.out
    assert "RuntimeError: broken" in out.err and out.err.count("\n") == 1


@pytest.mark.parametrize("code", [1, 2, 7])
def test_a_non_zero_handler_code_exits_zero_with_one_stderr_line(
    monkeypatch, tmp_path, capsys, code
):
    monkeypatch.setitem(registry.HANDLERS, "probe", lambda _hook: code)
    assert _run(tmp_path, "{}") == 0
    err = capsys.readouterr().err
    assert err.startswith("memory: hook: probe") and str(code) in err and err.count("\n") == 1


@pytest.mark.parametrize(
    ("exit_code", "stderr_lines"), [(2, 1), (1, 1), ("bad", 1), (0, 0), (None, 0)]
)
def test_a_handler_sys_exit_exits_zero(monkeypatch, tmp_path, capsys, exit_code, stderr_lines):
    def leave(_hook: HookInput) -> int:
        raise SystemExit(exit_code)

    monkeypatch.setitem(registry.HANDLERS, "probe", leave)
    assert _run(tmp_path, "{}") == 0
    assert capsys.readouterr().err.count("\n") == stderr_lines


def test_a_handler_that_prints_then_fails_leaves_no_stdout(monkeypatch, tmp_path, capsys):
    def half(_hook: HookInput) -> int:
        print("partial")
        raise RuntimeError("late")

    monkeypatch.setitem(registry.HANDLERS, "probe", half)
    assert _run(tmp_path, "{}") == 0
    out = capsys.readouterr()
    assert not out.out and "RuntimeError: late" in out.err


def test_the_host_flag_also_takes_the_equals_form(seen, tmp_path, capsys):
    _run(tmp_path, "{}", "--host=codex")
    assert seen[0].host == "codex"
    assert _run(tmp_path, "{}", "--host=vim") == 0
    assert len(seen) == 1
    assert capsys.readouterr().err.count("memory: hook: --host") == 1


def test_a_utf8_bom_before_the_json_is_ignored(seen, tmp_path):
    path = tmp_path / "bom"
    path.write_bytes(b"\xef\xbb\xbf" + b'{"k": 1}')
    fd = os.open(path, os.O_RDONLY)
    try:
        assert dispatch.run(["probe"], stdin_fd=fd, deadline=2) == 0
    finally:
        os.close(fd)
    assert seen[0].payload == {"k": 1}


def test_an_unexpected_read_error_is_no_input(seen, monkeypatch, capsys):
    def broken(_fd, _size):
        raise RuntimeError("read")

    monkeypatch.setattr(os, "read", broken)
    assert dispatch.run(["probe"], stdin_fd=0, deadline=2) == 0
    out = capsys.readouterr()
    assert seen[0].payload is None and "Traceback" not in out.err


def test_plugin_root_precedence():
    env = {"MEM_PLUGIN_ROOT": "a", "CLAUDE_PLUGIN_ROOT": "b", "PLUGIN_ROOT": "c"}
    assert hook_input.plugin_root(env) == Path("a")
    del env["MEM_PLUGIN_ROOT"]
    assert hook_input.plugin_root(env) == Path("b")
    del env["CLAUDE_PLUGIN_ROOT"]
    assert hook_input.plugin_root(env) == Path("c")
    assert hook_input.plugin_root({"MEM_PLUGIN_ROOT": ""}) is None


def test_an_event_that_reads_no_input_never_reads_stdin(monkeypatch):
    """The bash hook never read stdin: an event in `NO_INPUT` does not even try."""
    seen: list[HookInput] = []
    reads: list[int | None] = []
    monkeypatch.setitem(registry.HANDLERS, "probe", lambda hook: seen.append(hook) or 0)
    monkeypatch.setattr(registry, "NO_INPUT", {"probe"})
    monkeypatch.setattr(hook_input, "read_stdin", lambda fd, _deadline: reads.append(fd) or "x")
    assert dispatch.run(["probe"], stdin_fd=0, deadline=5) == 0
    assert reads == [] and not seen[0].raw and seen[0].payload is None


@pytest.mark.slow
def test_a_pipe_held_open_is_read_as_absent_input_at_the_deadline(monkeypatch):
    """A real descriptor that never gets data nor EOF: the hook returns at the deadline with empty input."""
    seen: list[HookInput] = []
    monkeypatch.setitem(registry.HANDLERS, "probe", lambda hook: seen.append(hook) or 0)
    monkeypatch.delenv(dispatch.HOST_ENV, raising=False)
    read_end, write_end = os.pipe()
    codes: list[int] = []
    worker = threading.Thread(
        target=lambda: codes.append(dispatch.run(["probe"], stdin_fd=read_end, deadline=0.2)),
        daemon=True,
    )
    try:
        worker.start()
        # far above the 0.2 s deadline, so only a hang fails it
        waiting.wait_until(
            lambda: not worker.is_alive(), timeout=15, message="the hook waited on the open pipe"
        )
        assert codes == [0]
        assert not seen[0].raw and seen[0].payload is None
    finally:
        os.close(write_end)  # EOF ends the reader thread
        worker.join(5)
        os.close(read_end)
