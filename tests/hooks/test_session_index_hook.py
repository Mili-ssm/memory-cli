"""`mem hook session-index`: ports of the `session_index` cases of `plugins/memory/tests/hooks/test_plugin_shell.py`,
`test_rules_hooks.py`, `test_hooks_store_env.py` (the CLI status line), `tests/codex/` and the `index-*` and
`limit-session-index-*` cases of `golden/golden_cases.py` (each test is named after the plugin test it mirrors)."""

import io
import json
import os
import subprocess
import threading

import pytest
from memory_cli.commands import hooks as engine
from memory_cli.core.platform import processes
from memory_cli.hooks import dispatch, find_claude, session_index
from memory_cli.mem import main
from memory_cli.session import index_rules

STATUS = "memory: the memory CLI is not installed, so memory commands and capture are off."
FAKE_TEXT = "memory: 3 notes\n- rule one\n"
RULES_CLAUDE = (
    "memory: the mem command searches notes and memories (skill: memory).\n"
    '- Before you act on this project, change something or research a topic: mem search "<topic in English>". '
    "It returns decisions, constraints and pitfalls recorded earlier that the files do not show.\n"
    "- To remember: preferences and personal matters -> auto memory; what a later session would need (a decision, "
    "constraint, pitfall or finding) -> mem remember, in English, with --global if it holds in any project and names "
    "no business; the project's current situation -> both.\n"
    "- Resuming earlier work, or asked where things stand: dispatch memory:memory-status-checker before reading "
    "plans or the backlog yourself.\n"
)
RULES_CODEX = (
    RULES_CLAUDE
    .replace("preferences and personal matters -> auto memory; what", "what")
    .replace(
        "; the project's current situation -> both.",
        "; the project's current situation -> mem remember too.",
    )
    .replace(
        "dispatch memory:memory-status-checker before reading plans or the backlog yourself.",
        "read the project's state memories with `mem memories --kind state` before reading plans or the backlog yourself.",
    )
)
EXPORTED = ("MEM_STORE", "MEM_MEMORIES", "MEM_LOADED_RULES", "MEM_RULES_LAYOUT", "MEM_HOST")
OPTIONS = (
    "MEM_STORE",
    "MEM_MEMORIES",
    "MEM_LOADED_RULES",
    "MEM_RULES_LAYOUT",
    "MEM_HOST",
    "CLAUDE_CODE_EXECPATH",
    "XDG_STATE_HOME",
    "LOCALAPPDATA",
    "CLAUDE_PLUGIN_OPTION_STORE",
    "CLAUDE_PLUGIN_OPTION_MEMORIES",
    "CLAUDE_PLUGIN_OPTION_LOADED_RULES",
    "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT",
    "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE",
    "CLAUDE_PLUGIN_OPTION_RUNNER",
)


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    # the handler sets variables in the process (as the bash exported them): a copy, restored with the test
    monkeypatch.setattr(os, "environ", os.environ.copy())
    for name in OPTIONS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "d"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "c"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))
    monkeypatch.setenv("PATH", str(tmp_path / "nobin"))


@pytest.fixture
def project(tmp_path):
    path = tmp_path / "proj"
    path.mkdir()
    return path


@pytest.fixture
def stdin(tmp_path):
    opened = []

    def feed(text):
        path = tmp_path / f"stdin{len(opened)}"
        path.write_text(text, encoding="utf-8", newline="\n")
        opened.append(os.open(path, os.O_RDONLY))
        return opened[-1]

    yield feed
    for fd in opened:
        os.close(fd)


@pytest.fixture
def engine_text(monkeypatch):
    """The engine answers `FAKE_TEXT` and records the options it saw."""
    seen = []

    def answer(root, data, **kwargs):
        seen.append({k: os.environ[k] for k in EXPORTED if k in os.environ} | {"data": data})
        return FAKE_TEXT.rstrip("\n")

    monkeypatch.setattr(engine, "session_start", answer)
    return seen


@pytest.fixture
def run(stdin, capsys, project):
    """`run(*argv, payload=..., deadline=...)`: one hook call through the dispatcher; its stdout."""

    def call(*argv, payload=None, deadline=2):
        payload = {"cwd": str(project), "source": "startup"} if payload is None else payload
        text = payload if isinstance(payload, str) else json.dumps(payload)
        assert dispatch.run(["session-index", *argv], stdin_fd=stdin(text), deadline=deadline) == 0
        out = capsys.readouterr()
        assert not out.err
        return out.out

    return call


def write_status(tmp_path, text=STATUS + "\n"):
    (tmp_path / "d").mkdir(exist_ok=True)
    (tmp_path / "d" / "cli-status").write_text(text, encoding="utf-8")


def test_session_index_prints_what_mem_session_index_prints(
    tmp_path, run, capsys, project, monkeypatch
):
    out = run()
    monkeypatch.setattr("sys.stdin", io.StringIO(json.dumps({"cwd": str(project)})))
    assert main(["session-index", "--hook"]) == 0
    expected = capsys.readouterr().out
    assert out == expected and out.startswith("memory: the mem command") and out.endswith("\n")
    lines = [
        json.loads(x) for x in (tmp_path / "d" / "hooks" / "log.jsonl").read_text().splitlines()
    ]
    assert [x["source"] for x in lines] == ["startup", None]


def test_the_status_line_comes_first(tmp_path, run, engine_text):
    write_status(tmp_path, STATUS + "\nsecond line\n")
    assert run() == STATUS + "\n" + FAKE_TEXT


@pytest.mark.parametrize("content", [None, "", "\nafter an empty first line\n"])
def test_no_status_line_without_a_file_or_a_first_line(tmp_path, run, engine_text, content):
    if content is not None:
        write_status(tmp_path, content)
    assert run() == FAKE_TEXT


def test_status_prints_only_the_status_line(tmp_path, run, engine_text):
    write_status(tmp_path)
    assert run("status") == STATUS + "\n"
    assert engine_text == []


def test_status_without_a_status_file_is_silent(run, engine_text):
    assert not run("status", payload="")
    assert engine_text == []


def test_the_host_option_does_not_reach_the_positional_arguments(tmp_path, run, engine_text):
    write_status(tmp_path)
    out = run("--host", "codex", "status")
    assert out == STATUS + "\n" and engine_text == []


@pytest.mark.parametrize(("host", "rules"), [("claude", RULES_CLAUDE), ("codex", RULES_CODEX)])
def test_the_fallback_is_the_engines_rules_text_with_its_status_line(
    tmp_path, run, monkeypatch, host, rules
):
    def broken(root, data, **kwargs):
        raise RuntimeError("no answer")

    monkeypatch.setattr(engine, "session_start", broken)
    write_status(tmp_path)
    monkeypatch.setenv("MEM_HOST", host)
    assert run() == STATUS + "\n" + rules
    assert rules.rstrip("\n") == session_index.fallback(host)
    assert session_index.fallback("claude").startswith(index_rules.INDEX_RULES)


def test_a_hanging_index_gives_the_fallback_within_the_limit(run, monkeypatch):
    release = threading.Event()
    monkeypatch.setattr(
        engine, "session_start", lambda root, data, **kwargs: release.wait(30) and "late"
    )
    monkeypatch.setattr(session_index, "TIME_LIMIT", 0.3)
    try:
        out = run()  # returns while the engine thread still waits: only the limit can end the call
        assert not release.is_set() and out == RULES_CLAUDE
    finally:
        release.set()


@pytest.mark.parametrize(("waited", "left"), [(0.0, 4.0), (1.5, 2.5), (3.9, 0.1), (6.0, 0.0)])
def test_the_4_second_limit_counts_from_the_hook_start_including_the_stdin_wait(
    limit_given_to_worker, monkeypatch, waited, left
):
    """The worker gets the limit minus the stdin wait: counted from the handler's start it would get all of it."""
    monkeypatch.setattr(engine, "session_start", lambda root, data, **kwargs: FAKE_TEXT)
    assert limit_given_to_worker("session-index", session_index, waited) == pytest.approx(left)


def test_an_empty_engine_answer_gives_the_fallback(run, monkeypatch):
    monkeypatch.setattr(engine, "session_start", lambda root, data, **kwargs: "")
    assert run() == RULES_CLAUDE


def test_options_reach_the_engine_as_variables(run, project, engine_text, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/the/store")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/the/memories")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_LOADED_RULES", "false")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", "digest")
    run()
    assert engine_text[0] == {
        "MEM_STORE": "/the/store",
        "MEM_MEMORIES": "/the/memories",
        "MEM_LOADED_RULES": "off",
        "MEM_RULES_LAYOUT": "digest",
        "data": {"cwd": str(project), "source": "startup"},
    }


def test_loaded_rules_true_and_an_unknown_layout_are_defaults(run, engine_text, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_LOADED_RULES", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", "tree")
    run()
    assert set(engine_text[0]) == {"data"}


def test_the_default_store_is_handed_to_the_engine(tmp_path, run, engine_text):
    store = tmp_path / "share" / "agent-memory" / "store"
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("")
    run()
    assert engine_text[0]["MEM_STORE"] == str(store)


def test_codex_options_come_from_config_files(tmp_path, run, engine_text, monkeypatch):
    config = tmp_path / "c" / "agent-memory"
    config.mkdir(parents=True)
    for name, value in {
        "loaded_rules": "false\n",
        "rules_layout": "grouped\n",
        "memories": f"{tmp_path}/m\n",
        "auto_capture": "false\n",
    }.items():
        (config / name).write_text(value)
    monkeypatch.setenv(
        "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", ""
    )  # a set variable beats the file only when not empty
    sweeps = []
    monkeypatch.setattr(processes, "popen_detached", lambda cmd, **kw: sweeps.append(cmd))
    out = run("--host", "codex")
    assert out == FAKE_TEXT
    seen = engine_text[0]
    assert seen["MEM_LOADED_RULES"] == "off" and seen["MEM_RULES_LAYOUT"] == "grouped"
    assert seen["MEM_MEMORIES"] == f"{tmp_path}/m" and seen["MEM_HOST"] == "codex"
    assert sweeps == []


def spy_popen(monkeypatch):
    calls = []

    def popen(cmd, **kwargs):
        stdin = kwargs["stdin"]  # the hook closes its file at once: read what it handed over now
        written = [stdin.read()] if hasattr(stdin, "read") else []
        calls.append((cmd, kwargs, written))
        return object()

    monkeypatch.setattr(processes, "popen_detached", popen)
    return calls


def test_auto_capture_starts_a_sweep(tmp_path, run, engine_text, monkeypatch):
    claude = tmp_path / "bin" / "claude"
    claude.parent.mkdir()
    claude.write_text("")
    claude.chmod(0o755)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RUNNER", "haiku")
    monkeypatch.setenv("CLAUDE_CODE_EXECPATH", str(claude))
    calls = spy_popen(monkeypatch)
    raw = json.dumps({"cwd": str(project), "source": "startup"})
    assert run(payload=raw) == FAKE_TEXT
    ((cmd, kwargs, written),) = calls
    assert cmd[-3:] == ["sweep", "--claude", str(claude)] and cmd[-5:-3] == ["--bin", "mem-capture"]
    assert kwargs["env"]["MEM_RUNNER_OPTION"] == "haiku"
    assert hasattr(kwargs["stdin"], "read") and kwargs["stdout"] == subprocess.DEVNULL
    assert written == [raw.encode()]


def test_auto_capture_without_claude_has_no_claude_argument(run, engine_text, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    calls = spy_popen(monkeypatch)
    run()
    ((cmd, kwargs, _),) = calls
    assert cmd[-1] == "sweep" and not kwargs["env"]["MEM_RUNNER_OPTION"]


def test_the_sweep_inherits_the_exported_options(run, engine_text, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_LOADED_RULES", "false")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/the/store")
    calls = spy_popen(monkeypatch)
    run()
    env = calls[0][1]["env"]
    assert env["MEM_LOADED_RULES"] == "off" and env["MEM_STORE"] == "/the/store"


@pytest.mark.parametrize("value", ["1", "false", "TRUE", ""])
def test_auto_capture_other_value_is_off(run, engine_text, monkeypatch, value):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", value)
    calls = spy_popen(monkeypatch)
    assert run() == FAKE_TEXT
    assert calls == []


def test_a_sweep_that_cannot_start_does_not_fail_the_hook(run, engine_text, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")

    def refuse(cmd, **kwargs):
        raise FileNotFoundError(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
    assert run() == FAKE_TEXT


def test_an_unexpected_error_before_the_index_still_prints_the_text(run, engine_text, monkeypatch):
    """Bash guarded each step: an error that is not an OSError while starting the sweep keeps the session text."""
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")

    def broken(cmd, **kwargs):
        raise ValueError(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", broken)
    assert run() == FAKE_TEXT


@pytest.mark.parametrize(
    ("line", "kept"),
    [
        ("{dir}\tfail\t-\n", False),
        ("{dir}\tok\t0.8.0\n", True),
        ("{dir}\tbad\t-\n", True),
        ("fail\n", True),
    ],
)
def test_a_cached_failed_check_is_dropped(tmp_path, run, engine_text, line, kept):
    check = tmp_path / "d" / "cli-check"
    check.parent.mkdir()
    check.write_text(line.format(dir=tmp_path / "bin"))
    run()
    assert check.exists() is kept


def test_a_hook_that_the_engine_ran_in_the_codex_host_reads_a_codex_fallback(run, monkeypatch):
    monkeypatch.setattr(engine, "session_start", lambda root, data, **kwargs: "")
    assert run("--host", "codex") == RULES_CODEX


def test_input_that_is_not_json_is_treated_as_an_empty_object(run, engine_text):
    assert run(payload="not json") == FAKE_TEXT
    assert engine_text[0]["data"] == {}


# find-claude.sh


def test_find_claude_prefers_the_execpath_variable():
    assert (
        find_claude.find_claude({"CLAUDE_CODE_EXECPATH": "/x/claude", "PATH": "/bin"})
        == "/x/claude"
    )


def test_find_claude_takes_a_claude_parent_process(monkeypatch):
    monkeypatch.setattr(find_claude, "LINUX", True)
    monkeypatch.setattr(os, "getppid", lambda: 42)
    monkeypatch.setattr(os, "readlink", lambda path: "/opt/bin/claude.exe")
    assert find_claude.find_claude({}) == "/opt/bin/claude.exe"


def test_find_claude_ignores_another_parent_and_searches_the_path(tmp_path, monkeypatch):
    monkeypatch.setattr(find_claude, "LINUX", True)
    monkeypatch.setattr(os, "readlink", lambda path: "/usr/bin/bash")
    folder = tmp_path / "bin"
    folder.mkdir()
    found = folder / ("claude.exe" if find_claude.executables.on_windows() else "claude")
    found.write_text("")
    found.chmod(0o755)
    assert find_claude.find_claude({"PATH": f"{tmp_path / 'none'}{os.pathsep}{folder}"}) == str(
        found
    )


def test_find_claude_is_empty_when_there_is_none(monkeypatch):
    monkeypatch.setattr(os, "readlink", lambda path: (_ for _ in ()).throw(OSError("gone")))
    assert not find_claude.find_claude({"PATH": ""})


def test_find_claude_does_not_read_the_parent_off_linux(tmp_path, monkeypatch):
    monkeypatch.setattr(find_claude, "LINUX", False)

    def never(path):
        raise AssertionError("no /proc here")

    monkeypatch.setattr(os, "readlink", never)
    assert not find_claude.find_claude({"PATH": str(tmp_path)})
