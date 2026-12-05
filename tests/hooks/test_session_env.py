"""`mem hook session-env`: ports of the session-env cases of `plugins/memory/tests/hooks/` (`test_hooks_store_env.py`,
`test_plugin_shell.py`, `test_runner_hooks.py`, `test_rules_hooks.py`, `test_settle_hooks.py`) and of the `env-*` and
`limit-session-env-*` golden cases; each test is named after the plugin test it mirrors. A spy replaces the `mem`
subprocess, except in the one test that kills a real hanging process."""

import os
import subprocess
import sys
import time
import types

import pytest
from memory_cli.core import resources
from memory_cli.core.platform import processes
from memory_cli.hooks import dispatch, env_file, registry, session_env
from support.liveness import alive
from support.waiting import wait_until

OPTIONS = (
    "CLAUDE_CODE_EXECPATH",
    "MEM_HOST",
    "LOCALAPPDATA",
    *(n for n in os.environ if n.startswith("CLAUDE_PLUGIN_OPTION_")),
)


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    for name in OPTIONS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "cfg"))
    monkeypatch.setenv("PATH", str(tmp_path / "nobin"))
    monkeypatch.setenv("CLAUDE_ENV_FILE", str(tmp_path / "envfile"))
    (tmp_path / "envfile").write_text("")


class _Child:
    def __init__(self, hang):
        self.hang = hang
        self.waited: list[float | None] = []

    def wait(self, timeout: float = 0):
        self.waited.append(timeout)
        if self.hang and len(self.waited) == 1:
            raise subprocess.TimeoutExpired("mem", timeout)
        return 0


@pytest.fixture
def spy(tmp_path, monkeypatch):
    """Spy on the `mem` subprocesses: `calls` holds (args, kwargs, child); `init` makes the default store."""
    state = types.SimpleNamespace(
        calls=[], killed=[], hang=False, init_makes_store=True, init_fails=False
    )

    def popen(cmd, **kwargs):
        if state.init_fails and cmd[-1] == "init":
            raise FileNotFoundError(cmd[0])
        child = _Child(state.hang)
        state.calls.append((cmd[len(resources.mem_command()) :], kwargs, child))
        if cmd[-1] == "init" and state.init_makes_store:
            store = tmp_path / "share" / "agent-memory" / "store"
            store.mkdir(parents=True)
            (store / "mem-store.yaml").write_text("")
        return child

    monkeypatch.setattr(processes, "popen_detached", popen)
    monkeypatch.setattr(processes, "kill_tree", state.killed.append)
    return state


@pytest.fixture
def run(tmp_path, capfd):
    def call(text="{}"):
        path = tmp_path / "stdin"
        path.write_text(text, encoding="utf-8", newline="\n")
        fd = os.open(path, os.O_RDONLY)
        try:
            assert dispatch.run(["session-env"], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capfd.readouterr()
        assert not out.out and not out.err
        return (
            (tmp_path / "envfile").read_text().splitlines()
            if (tmp_path / "envfile").exists()
            else []
        )

    return call


def _cfg(tmp_path):
    cfg = tmp_path / "cfg" / "agent-memory"
    cfg.mkdir(parents=True, exist_ok=True)
    return cfg


def _default_store(tmp_path, marked):
    store = tmp_path / "share" / "agent-memory" / "store"
    store.mkdir(parents=True)
    if marked:
        (store / "mem-store.yaml").write_text("")
    return store


def test_session_env_is_a_listed_hook_event():
    assert "session-env" in registry.events() and "session-env" in registry.RAW_INPUT


def test_session_env_option_set(tmp_path, run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/a path/store")
    assert run() == ["export MEM_STORE=/a\\ path/store"]
    assert (_cfg(tmp_path) / "store").read_text() == "/a path/store\n"
    assert spy.calls == []  # an option names the store: no init


def test_session_env_option_cleared_keeps_a_file_it_has_no_record_of(tmp_path, run, spy):
    (_cfg(tmp_path) / "store").write_text("/old\n")
    assert run() == ["export MEM_STORE=/old"]  # the kept file names the store
    assert (_cfg(tmp_path) / "store").read_text() == "/old\n"
    assert spy.calls == []


def test_session_env_hands_over_a_marked_default_store(tmp_path, run, spy):
    store = _default_store(tmp_path, marked=True)
    assert run() == [f"export MEM_STORE={env_file.bash_quote(str(store))}"]
    assert spy.calls == []


def test_session_env_ignores_an_unmarked_default_folder(tmp_path, run, spy):
    _default_store(tmp_path, marked=False)
    spy.init_makes_store = False
    assert run() == []
    assert [c[0] for c in spy.calls] == [
        ["init"]
    ]  # an init cut short is finished at the next start


def test_session_env_runs_no_init_without_a_data_folder(run, spy, monkeypatch):
    monkeypatch.delenv("HOME")
    monkeypatch.delenv("XDG_DATA_HOME")
    assert run() == []
    assert spy.calls == []


def test_hook_makes_the_default_store_once(tmp_path, run, spy):
    store = tmp_path / "share" / "agent-memory" / "store"
    line = f"export MEM_STORE={env_file.bash_quote(str(store))}"  # Windows backslashes are escaped, as by `%q`
    assert run() == [line]
    assert run() == [line] * 2  # the env file is appended to
    assert [c[0] for c in spy.calls] == [["init"]]
    _, kwargs, child = spy.calls[0]
    assert kwargs["stdin"] == kwargs["stdout"] == kwargs["stderr"] == subprocess.DEVNULL
    assert child.waited == [session_env.INIT_LIMIT]


def test_hook_is_silent_when_init_fails(run, spy):
    spy.init_fails = True
    assert run() == []


def test_hook_is_silent_when_init_leaves_no_store(run, spy):
    spy.init_makes_store = False
    assert run() == []


def test_session_env_keeps_a_hand_written_store_file(tmp_path, run, spy):
    (_cfg(tmp_path) / "store").write_text("/by/hand\n")
    _default_store(tmp_path, marked=True)
    assert run() == ["export MEM_STORE=/by/hand"]  # the file beats the marked default store
    assert (_cfg(tmp_path) / "store").read_text() == "/by/hand\n"


def test_session_env_removes_the_file_it_wrote_when_the_option_is_cleared(
    tmp_path, run, spy, monkeypatch
):
    cfg = _cfg(tmp_path)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/opt")
    run()
    assert (cfg / "store.hook").read_text() == "/opt\n"
    monkeypatch.delenv("CLAUDE_PLUGIN_OPTION_STORE")
    _default_store(tmp_path, marked=True)
    assert (
        run()[-1]
        == f"export MEM_STORE={env_file.bash_quote(str(tmp_path / 'share' / 'agent-memory' / 'store'))}"
    )  # the default store, not /opt
    assert not (cfg / "store").exists() and not (cfg / "store.hook").exists()


def test_session_env_clearing_the_option_removes_a_stale_record_only(tmp_path, run, spy):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n")
    (cfg / "store.hook").write_text("/opt\n")
    run()
    assert (cfg / "store").read_text() == "/by/hand\n"
    assert not (cfg / "store.hook").exists()


def test_session_env_option_set_keeps_a_different_hand_written_file(
    tmp_path, run, spy, monkeypatch
):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/opt")
    assert run() == ["export MEM_STORE=/opt"]
    assert (cfg / "store").read_text() == "/by/hand\n" and not (cfg / "store.hook").exists()


def test_session_env_option_set_with_no_file_writes_file_and_record(
    tmp_path, run, spy, monkeypatch
):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/opt")
    run()
    assert (_cfg(tmp_path) / "store").read_text() == "/opt\n"
    assert (_cfg(tmp_path) / "store.hook").read_text() == "/opt\n"


def test_session_env_updates_a_file_it_wrote_when_the_option_changes(
    tmp_path, run, spy, monkeypatch
):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/one")
    run()
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/two")
    run()
    assert (_cfg(tmp_path) / "store").read_text() == "/two\n"
    assert (_cfg(tmp_path) / "store.hook").read_text() == "/two\n"


def test_session_env_memories_file_follows_the_same_rules(tmp_path, run, spy, monkeypatch):
    cfg = _cfg(tmp_path)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/a path/mem")
    assert run() == ["export MEM_STORE=/s", "export MEM_MEMORIES=/a\\ path/mem"]
    assert (cfg / "memories").read_text() == "/a path/mem\n"
    monkeypatch.delenv("CLAUDE_PLUGIN_OPTION_MEMORIES")
    run()
    assert not (cfg / "memories").exists() and not (cfg / "memories.hook").exists()
    (cfg / "memories").write_text("/by/hand\n")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    run()
    assert (cfg / "memories").read_text() == "/by/hand\n"


def test_hook_writes_config_and_env(tmp_path, run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/it's here")
    assert run(text="not json") == ["export MEM_STORE=/it\\'s\\ here"]  # input that is not JSON
    assert (_cfg(tmp_path) / "store").read_text() == "/it's here\n"


def test_hook_is_silent_when_the_env_file_cannot_be_written(tmp_path, run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_ENV_FILE", str(tmp_path / "missing" / "env"))
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    run()
    assert (_cfg(tmp_path) / "store").read_text() == "/s\n"  # the config file is still written


def test_session_env_without_an_env_file_writes_nothing_there(tmp_path, run, spy, monkeypatch):
    monkeypatch.delenv("CLAUDE_ENV_FILE")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    run()
    assert (_cfg(tmp_path) / "store").read_text() == "/s\n"


def test_the_memories_option_alone_is_exported(tmp_path, run, spy, monkeypatch):
    store = tmp_path / "share" / "agent-memory" / "store"
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    assert run() == [
        f"export MEM_STORE={env_file.bash_quote(str(store))}",
        "export MEM_MEMORIES=/m",
    ]


def test_the_options_are_independent(tmp_path, run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    run()
    monkeypatch.delenv("CLAUDE_PLUGIN_OPTION_STORE")
    _default_store(tmp_path, marked=True)
    run()
    cfg = _cfg(tmp_path)
    assert not (cfg / "store").exists() and (cfg / "memories").read_text() == "/m\n"


def test_session_env_exports_the_runner_option_for_shell_commands_and_never_as_mem_runner(
    run, spy, monkeypatch
):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RUNNER", "haiku")
    lines = run()
    assert "export MEM_RUNNER_OPTION=haiku" in lines
    assert not any(line.startswith("export MEM_RUNNER=") for line in lines)


def test_session_env_without_the_option_exports_no_runner(run, spy):
    assert not any("MEM_RUNNER" in line for line in run())


@pytest.mark.parametrize(
    ("layout", "exported"),
    [("grouped", "grouped"), ("digest", "digest"), ("tree", None), ("", None)],
)
def test_session_env_exports_the_layout(run, spy, monkeypatch, layout, exported):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", layout)
    lines = run()
    assert (
        ("export MEM_RULES_LAYOUT=" + exported in lines)
        if exported
        else all("MEM_RULES_LAYOUT" not in line for line in lines)
    )


@pytest.mark.parametrize("depth", ["memory", "contrast", "deep", "shallow", ""])
def test_session_env_exports_the_research_depth_that_is_known(run, spy, monkeypatch, depth):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH", depth)
    known = depth in {"memory", "contrast", "deep"}
    assert (f"export MEM_RESEARCH_DEPTH={depth}" in run()) is known


def test_the_exports_keep_the_order_of_the_bash_hook(tmp_path, run, spy, monkeypatch):
    for name, value in {
        "STORE": "/s",
        "MEMORIES": "/m",
        "RUNNER": "sonnet",
        "RESEARCH_DEPTH": "deep",
        "RULES_LAYOUT": "digest",
        "AUTO_SETTLE": "true",
    }.items():
        monkeypatch.setenv(f"CLAUDE_PLUGIN_OPTION_{name}", value)
    monkeypatch.setenv("CLAUDE_CODE_EXECPATH", "/bin/claude")
    assert run() == [
        "export MEM_STORE=/s",
        "export MEM_MEMORIES=/m",
        "export MEM_RUNNER_OPTION=sonnet",
        "export MEM_CLAUDE=/bin/claude",
        "export MEM_RESEARCH_DEPTH=deep",
        "export MEM_RULES_LAYOUT=digest",
        "export MEM_SETTLE_AUTO=1",
        "export MEM_SETTLE_MINUTES=30",
        "export MEM_SETTLE_CLAUDE=/bin/claude",
    ]


def test_session_start_exports_the_settle_variables_and_logs(run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE_MINUTES", "15")
    assert {"export MEM_SETTLE_AUTO=1", "export MEM_SETTLE_MINUTES=15"} <= set(run())
    ((args, kwargs, child),) = spy.calls
    assert args == ["settle", "log"] and kwargs["stdin"] == subprocess.DEVNULL
    assert kwargs["env"]["MEM_STORE"] == "/s" and kwargs["env"]["MEM_MEMORIES"] == "/m"
    assert child.waited == [session_env.SETTLE_LIMIT]


def test_settle_log_gets_the_config_file_store_then_the_default_one(
    tmp_path, run, spy, monkeypatch
):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    (_cfg(tmp_path) / "store").write_text("/named\n")
    run()
    assert spy.calls[-1][1]["env"]["MEM_STORE"] == "/named"
    assert spy.calls[-1][1]["env"]["MEM_MEMORIES"] == ""  # ruff: ignore[compare-to-empty-string]
    (_cfg(tmp_path) / "store").unlink()
    run()
    default = str(tmp_path / "share" / "agent-memory" / "store")
    assert [c[0] for c in spy.calls] == [["settle", "log"], ["init"], ["settle", "log"]]
    assert spy.calls[-1][1]["env"]["MEM_STORE"] == default


def test_settle_default_minutes_and_no_store_means_no_log(run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    spy.init_makes_store = False
    assert run() == ["export MEM_SETTLE_AUTO=1", "export MEM_SETTLE_MINUTES=30"]
    assert [c[0] for c in spy.calls] == [["init"]]


@pytest.mark.parametrize("value", ["yes", "1", "TRUE", "false", ""])
def test_settle_other_value_is_off(run, spy, monkeypatch, value):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", value)
    assert run() == ["export MEM_STORE=/s"] and spy.calls == []


def test_session_env_fits_its_5_second_hook_time_out(tmp_path, run, spy, monkeypatch):
    """An init that uses its whole bound leaves the settle log what is left of 4 s."""
    assert (session_env.INIT_LIMIT, session_env.BUDGET, session_env.SETTLE_LIMIT) == (3, 4, 2)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    clock = iter([100.0, 103.4])  # the handler starts; the settle step runs 3.4 s later
    monkeypatch.setattr(session_env, "time", types.SimpleNamespace(monotonic=lambda: next(clock)))
    run()
    assert [(c[0], c[2].waited) for c in spy.calls] == [
        (["init"], [3.0]),
        (["settle", "log"], [1]),  # whole seconds: 4 - int(3.4)
    ]


def test_settle_log_waits_for_the_next_start_when_no_second_is_left(run, spy, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    clock = iter([0.0, 4.0])
    monkeypatch.setattr(session_env, "time", types.SimpleNamespace(monotonic=lambda: next(clock)))
    assert "export MEM_SETTLE_AUTO=1" in run() and spy.calls == []


def test_an_init_that_hangs_is_killed_and_the_hook_goes_on(tmp_path, run, spy, monkeypatch):
    spy.hang = True
    spy.init_makes_store = False
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    assert run() == [
        "export MEM_MEMORIES=/m",
        "export MEM_SETTLE_AUTO=1",
        "export MEM_SETTLE_MINUTES=30",
    ]
    assert len(spy.killed) == 1


@pytest.mark.slow
def test_an_init_that_sleeps_past_a_shortened_limit_is_killed(tmp_path, run, monkeypatch):
    """A real process that sleeps is killed at the bound and the hook returns."""
    pidfile = tmp_path / "pid"
    script = f"import os, pathlib, time; pathlib.Path({str(pidfile)!r}).write_text(str(os.getpid())); time.sleep(60)"
    monkeypatch.setattr(resources, "mem_command", lambda entry=None: [sys.executable, "-c", script])
    monkeypatch.setattr(session_env, "INIT_LIMIT", 1.0)
    started = time.monotonic()
    assert run() == []
    # time is the contract here: a hook that waited for the 60 s child would blow this generous bound
    assert time.monotonic() - started < 30
    pid = wait_until(
        lambda: pidfile.exists() and int(pidfile.read_text() or 0), message="the init never started"
    )
    wait_until(
        lambda: not alive(pid), message="the init was left running"
    )  # killed, not left to finish
