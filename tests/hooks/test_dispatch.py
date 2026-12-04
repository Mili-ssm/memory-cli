"""`mem hook <event>`: dispatch to a registered handler, and the rule that a hook never breaks the host session."""

import json
import os

import pytest
from memory_cli.hooks import dispatch, registry
from memory_cli.hooks.input import HookInput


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


def test_bad_json_exits_zero_with_one_stderr_line(seen, tmp_path, capsys):
    assert _run(tmp_path, "{not json") == 0
    out = capsys.readouterr()
    assert seen == [] and not out.out
    assert out.err.startswith("memory: hook: ") and out.err.count("\n") == 1


def test_a_handler_exception_exits_zero_with_one_stderr_line(monkeypatch, tmp_path, capsys):
    def boom(_hook: HookInput) -> int:
        raise RuntimeError("broken")

    monkeypatch.setitem(registry.HANDLERS, "probe", boom)
    assert _run(tmp_path, "{}") == 0
    out = capsys.readouterr()
    assert not out.out
    assert "RuntimeError: broken" in out.err and out.err.count("\n") == 1


def test_the_dispatcher_never_returns_the_blocking_exit_code(monkeypatch, tmp_path):
    monkeypatch.setitem(registry.HANDLERS, "probe", lambda _hook: 2)
    assert _run(tmp_path, "{}") == 0


def test_a_handler_exit_code_other_than_2_passes_through(monkeypatch, tmp_path):
    monkeypatch.setitem(registry.HANDLERS, "probe", lambda _hook: 1)
    assert _run(tmp_path, "{}") == 1
