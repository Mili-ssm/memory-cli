"""`mem hook session-start-sync`: ports of `plugins/memory/tests/hooks/test_session_start_sync.py` and the `sync-*`
cases of `golden/golden_cases.py` (each test is named after the plugin test it mirrors). A spy replaces the detached
start, so nothing touches git or the network."""

import os
import subprocess

import pytest
from memory_cli.core.platform import processes
from memory_cli.hooks import dispatch

COMMAND = ["history", "commit", "--hook", "--detached", "--point", "start"]
OPTIONS = (
    "MEM_STORE",
    "MEM_MEMORIES",
    "MEM_SANDBOX",
    "MEM_HOST",
    "CLAUDE_PLUGIN_OPTION_STORE",
    "CLAUDE_PLUGIN_OPTION_MEMORIES",
)


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    monkeypatch.setattr(os, "environ", os.environ.copy())  # the handler exports into the process
    for name in OPTIONS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "d"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "c"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))


@pytest.fixture
def started(monkeypatch):
    calls = []
    monkeypatch.setattr(processes, "popen_detached", lambda cmd, **kw: calls.append((cmd, kw)))
    return calls


@pytest.fixture
def run(tmp_path, capsys):
    def call(*argv, text='{"source":"startup"}'):
        path = tmp_path / "stdin"
        path.write_text(text, encoding="utf-8")
        fd = os.open(path, os.O_RDONLY)
        try:
            assert dispatch.run(["session-start-sync", *argv], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capsys.readouterr()
        assert not out.out and not out.err  # silent, always
        return out

    return call


def test_starts_the_exact_command_silently(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    run()
    ((cmd, kwargs),) = started
    assert cmd[-6:] == COMMAND and "--bin" not in cmd
    assert kwargs["stdin"] == subprocess.DEVNULL and kwargs["stdout"] == subprocess.DEVNULL
    assert kwargs["env"]["MEM_STORE"] == "/s"


def test_a_marked_default_store_counts_as_configured(tmp_path, run, started):
    store = tmp_path / "share" / "agent-memory" / "store"
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("")
    run()
    assert started[0][1]["env"]["MEM_STORE"] == str(store)


def test_config_file_store(tmp_path, run, started):
    (tmp_path / "c" / "agent-memory").mkdir(parents=True)
    (tmp_path / "c" / "agent-memory" / "store").write_text(f"{tmp_path}/named\n")
    run()
    assert started[0][1]["env"]["MEM_STORE"] == f"{tmp_path}/named"


def test_memories_option_is_handed_on(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    run()
    assert started[0][1]["env"]["MEM_MEMORIES"] == "/m"


@pytest.mark.parametrize("sandbox", [None, "0", "true"])
def test_codex_store_comes_from_the_config_file(tmp_path, run, started, monkeypatch, sandbox):
    (tmp_path / "c" / "agent-memory").mkdir(parents=True)
    (tmp_path / "c" / "agent-memory" / "store").write_text("/codex/store\n")
    if sandbox:
        monkeypatch.setenv("MEM_SANDBOX", sandbox)  # only exactly 1 is the sandbox
    run("--host", "codex")
    assert started[0][1]["env"]["MEM_STORE"] == "/codex/store"
    assert started[0][1]["env"]["MEM_HOST"] == "codex"


@pytest.mark.parametrize("extra", [{}, {"CLAUDE_PLUGIN_OPTION_STORE": "/s", "MEM_SANDBOX": "1"}])
def test_nothing_starts_without_a_store_or_in_the_sandbox(run, started, monkeypatch, extra):
    for name, value in extra.items():
        monkeypatch.setenv(name, value)
    run()
    assert started == []


def test_input_that_is_not_json_still_starts_the_command(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    run(text="not json")
    assert len(started) == 1


def test_a_start_that_fails_is_silent(run, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")

    def refuse(cmd, **kwargs):
        raise FileNotFoundError(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
    run()
