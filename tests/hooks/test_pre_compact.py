"""`mem hook pre-compact`: ports of the pre-compact cases of `plugins/memory/tests/hooks/test_plugin_shell.py`,
`tests/codex/test_codex_hooks.py` and the `precompact-*` and `limit-pre-compact-*` cases of `golden/golden_cases.py`
(each test is named after the plugin test it mirrors). A spy replaces the detached start."""

import io
import os
import subprocess
import time

import pytest
from memory_cli.core.platform import processes
from memory_cli.hooks import dispatch, pre_compact
from memory_cli.session import handoff

OPTIONS = (
    "MEM_HOST",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE",
    "CLAUDE_PLUGIN_OPTION_RUNNER",
)


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    monkeypatch.setattr(
        os, "environ", os.environ.copy()
    )  # Codex options are exported into the process
    for name in OPTIONS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "c"))
    monkeypatch.setenv("PATH", str(tmp_path / "nobin"))


class _Child:
    def __init__(self):
        self.stdin = io.BytesIO()


@pytest.fixture
def started(monkeypatch):
    calls = []

    def popen(cmd, **kwargs):
        child = _Child()
        written = []
        child.stdin.close = lambda: written.append(child.stdin.getvalue())  # pyright: ignore[reportAttributeAccessIssue]
        calls.append((cmd, kwargs, written))
        return child

    monkeypatch.setattr(processes, "popen_detached", popen)
    return calls


@pytest.fixture
def run(tmp_path, capfd):
    def call(*argv, text='{"transcript_path": "/x.jsonl", "cwd": "/x"}'):
        path = tmp_path / "stdin"
        path.write_text(text, encoding="utf-8", newline="\n")
        fd = os.open(path, os.O_RDONLY)
        try:
            assert dispatch.run(["pre-compact", *argv], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capfd.readouterr()
        assert not out.err
        return out.out

    return call


def handed_over(call):
    written = call[2]
    end = time.monotonic() + 5  # the input is handed over on a thread of its own
    while not written and time.monotonic() < end:
        time.sleep(0.01)
    return written


def test_pre_compact_prints_the_handoff_instruction(run, started):
    assert run() == handoff.INSTRUCTION + "\n"
    assert started == []


def test_pre_compact_text_unchanged_with_capture_on(run, started, monkeypatch):
    off = run()
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    assert run() == off == handoff.INSTRUCTION + "\n"
    assert len(started) == 1


def test_pre_compact_prints_nothing_on_codex(tmp_path, run, started):
    (tmp_path / "c" / "agent-memory").mkdir(parents=True)
    (tmp_path / "c" / "agent-memory" / "auto_capture").write_text("true\n")
    assert not run("--host", "codex")
    ((cmd, kwargs, _),) = started
    assert cmd[-4:] == ["mem-capture", "auto", "--trigger", "pre-compact"]
    assert kwargs["env"]["MEM_HOST"] == "codex"


def test_hook_starts_capture_only_when_on(tmp_path, run, started, monkeypatch):
    claude = tmp_path / "bin" / "claude"
    claude.parent.mkdir()
    claude.write_text("")
    claude.chmod(0o755)
    monkeypatch.setenv("CLAUDE_CODE_EXECPATH", str(claude))
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RUNNER", "haiku")
    run()
    assert started == []
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    payload = '{"transcript_path": "/x.jsonl", "cwd": "/x"}'
    run(text=payload + "\n\n")
    ((cmd, kwargs, _),) = started
    assert cmd[-6:] == ["mem-capture", "auto", "--trigger", "pre-compact", "--claude", str(claude)]
    assert kwargs["env"]["MEM_RUNNER_OPTION"] == "haiku"
    assert kwargs["stdin"] == subprocess.PIPE and kwargs["stdout"] == subprocess.DEVNULL
    assert handed_over(started[0]) == [payload.encode() + b"\n"]  # the bash fed `<<<"$input"`


def test_capture_without_claude_has_no_claude_argument(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    run(text="")
    ((cmd, kwargs, _),) = started
    assert cmd[-1] == "pre-compact" and not kwargs["env"]["MEM_RUNNER_OPTION"]
    assert handed_over(started[0]) == [b"\n"]


def test_claude_is_looked_up_only_when_capture_is_on(run, started, monkeypatch):
    lookups = []
    monkeypatch.setattr(pre_compact, "find_claude", lambda env: lookups.append(env) or "")
    run()
    assert lookups == []
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    run()
    assert len(lookups) == 1


@pytest.mark.parametrize("value", ["1", "false", "TRUE", ""])
def test_auto_capture_other_value_is_off(run, started, monkeypatch, value):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", value)
    assert run() == handoff.INSTRUCTION + "\n"
    assert started == []


def test_input_that_is_not_json_is_accepted(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    assert run(text="not json") == handoff.INSTRUCTION + "\n"
    assert handed_over(started[0]) == [b"not json\n"]


@pytest.mark.parametrize("error", [FileNotFoundError, RuntimeError])
def test_a_capture_that_cannot_start_does_not_fail_the_hook(run, monkeypatch, error):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")

    def refuse(cmd, **kwargs):
        raise error(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
    assert run() == handoff.INSTRUCTION + "\n"
