"""`mem hook session-end`: ports of the session-end cases of `plugins/memory/tests/hooks/test_plugin_shell.py`,
`test_auto_hooks.py`, `test_settle_hooks.py`, `test_hooks_store_env.py`, `tests/codex/test_codex_hooks.py` and the
`end-*` cases of `golden/golden_cases.py` (each test is named after the plugin test it mirrors). Spies replace the
detached starts and fake children replace the commit and the automatic runs, so nothing touches git or a model."""

import io
import os
import shutil
import subprocess
import sys
import time

import pytest
from memory_cli.core.platform import processes
from memory_cli.hooks import detached, dispatch, session_end
from support.executables import write_fake
from support.paths import ENGINE

OPTIONS = (
    "MEM_STORE",
    "MEM_MEMORIES",
    "MEM_HOST",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PLUGIN_OPTION_STORE",
    "CLAUDE_PLUGIN_OPTION_MEMORIES",
    "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE",
    "CLAUDE_PLUGIN_OPTION_AUTO_CURATION",
    "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE",
    "CLAUDE_PLUGIN_OPTION_RUNNER",
)
INPUT = '{"session_id": "s", "hook_event_name": "SessionEnd"}'
TAIL = ["hook", "session-end", "--tail"]
PATH = os.environ["PATH"]  # the fixture empties it for the in-process tests
GIT = shutil.which("git") or "git"


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    monkeypatch.setattr(os, "environ", os.environ.copy())  # the handler exports into the process
    for name in OPTIONS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "d"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "c"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))
    monkeypatch.setenv("PATH", str(tmp_path / "nobin"))


class _Child:
    def __init__(self):
        self.stdin = io.BytesIO()


@pytest.fixture
def started(monkeypatch):
    """The detached starts of the hook: (command, kwargs, what was written to the child's input)."""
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
    def call(*argv, text=INPUT, event_args=()):
        path = tmp_path / "stdin"
        path.write_text(text, encoding="utf-8", newline="\n")
        fd = os.open(path, os.O_RDONLY)
        try:
            assert dispatch.run(["session-end", *event_args, *argv], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capfd.readouterr()
        assert not out.out and not out.err  # silent, always
        return out

    return call


def handed_over(call):
    written = call[2]
    end = time.monotonic() + 5  # the input is handed over on a thread of its own
    while not written and time.monotonic() < end:
        time.sleep(0.01)
    return written


def scripts(calls):
    """What each start runs, as `mem-xxx args` (`mem args` for the engine itself)."""
    names = []
    for cmd, _, _ in calls:
        rest = cmd[cmd.index("memory_cli") + 1 :]
        names.append(" ".join(rest[1:] if rest[:1] == ["--bin"] else rest))
    return names


def make_claude(tmp_path, monkeypatch):
    claude = tmp_path / "bin" / "claude"
    claude.parent.mkdir()
    claude.write_text("")
    claude.chmod(0o755)
    monkeypatch.setenv("CLAUDE_CODE_EXECPATH", str(claude))
    return str(claude)


# --- the hook: what it starts, and how fast -------------------------------------------------------------------


def test_session_end_hook_commits_the_store(run, started, monkeypatch):
    """One detached tail carries the commit; the hook itself runs no git."""
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    run()
    ((cmd, kwargs, _),) = started
    assert cmd[-3:] == TAIL and "--bin" not in cmd
    assert kwargs["stdin"] == subprocess.DEVNULL and kwargs["stdout"] == subprocess.DEVNULL
    assert kwargs["env"]["MEM_STORE"] == "/s"


def test_session_end_gets_the_option(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/opt")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m")
    run()
    assert started[0][1]["env"]["MEM_STORE"] == "/opt"
    assert started[0][1]["env"]["MEM_MEMORIES"] == "/m"


def test_session_end_gets_a_marked_default_store(tmp_path, run, started):
    store = tmp_path / "share" / "agent-memory" / "store"
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("")
    run()
    assert started[0][1]["env"]["MEM_STORE"] == str(store)


def test_session_end_ignores_an_unmarked_default_folder(tmp_path, run, started):
    (tmp_path / "share" / "agent-memory" / "store").mkdir(parents=True)
    run()
    assert "MEM_STORE" not in started[0][1]["env"]


def test_session_end_uses_a_config_file_store(tmp_path, run, started):
    (tmp_path / "c" / "agent-memory").mkdir(parents=True)
    (tmp_path / "c" / "agent-memory" / "store").write_text(f"{tmp_path}/named\n")
    run()
    assert started[0][1]["env"]["MEM_STORE"] == f"{tmp_path}/named"


def test_end_no_store_commits_without_a_store_variable(run, started):
    run()
    assert scripts(started) == [" ".join(TAIL)] and "MEM_STORE" not in started[0][1]["env"]


@pytest.mark.parametrize(
    ("options", "flags"),
    [
        ({"CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true"}, ["--auto"]),
        ({"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true"}, ["--settle"]),
        (
            {
                "CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true",
                "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true",
            },
            ["--auto", "--settle"],
        ),
        ({"CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "yes"}, []),  # end-auto-options-other-value-is-off
        ({"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "TRUE"}, []),
        ({"CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "1", "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "1"}, []),
    ],
)
def test_session_end_hook_starts_the_run_detached_only_when_the_option_is_true(
    run, started, monkeypatch, options, flags
):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    for name, value in options.items():
        monkeypatch.setenv(name, value)
    run()
    ((cmd, _, _),) = started
    assert cmd[-3 - len(flags) :] == [*TAIL, *flags]


def test_end_auto_runs_need_a_store(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CURATION", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")
    run()
    assert started[0][0][-3:] == TAIL


def test_the_tail_carries_the_claude_path_and_the_runner(tmp_path, run, started, monkeypatch):
    claude = make_claude(tmp_path, monkeypatch)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_STORE", "/s")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CURATION", "true")
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RUNNER", "haiku")
    run()
    ((cmd, kwargs, _),) = started
    assert cmd[-6:] == [*TAIL, "--claude", claude, "--auto"]
    assert kwargs["env"]["MEM_RUNNER_OPTION"] == "haiku"


def test_hook_starts_capture_only_when_on(tmp_path, run, started, monkeypatch):
    claude = make_claude(tmp_path, monkeypatch)
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_RUNNER", "haiku")
    run()
    assert scripts(started) == [" ".join([*TAIL, "--claude", claude])]
    started.clear()
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    run(text=INPUT + "\n\n")
    capture, tail = started
    assert capture[0][-6:] == [
        "mem-capture",
        "auto",
        "--trigger",
        "session-end",
        "--claude",
        claude,
    ]
    assert capture[1]["env"]["MEM_RUNNER_OPTION"] == "haiku"
    assert capture[1]["stdin"] == subprocess.PIPE
    assert handed_over(capture) == [INPUT.encode() + b"\n"]  # the bash fed `<<<"$input"`
    assert tail[0][-5:] == [*TAIL, "--claude", claude]


def test_end_auto_capture_without_claude(run, started, monkeypatch):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    run(text="not json")  # input that is not JSON is handed over as it is
    capture, tail = started
    assert capture[0][-4:] == ["mem-capture", "auto", "--trigger", "session-end"]
    assert handed_over(capture) == [b"not json\n"]
    assert tail[0][-3:] == TAIL


@pytest.mark.parametrize("value", ["1", "false", "TRUE", ""])
def test_auto_capture_other_value_is_off(run, started, monkeypatch, value):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", value)
    run()
    assert scripts(started) == [" ".join(TAIL)]


def test_session_end_starts_capture_when_the_commit_hangs(run, started, monkeypatch):
    """The capture starts before the tail, and the hook itself never runs (or waits on) the commit."""
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")
    waits = []
    monkeypatch.setattr(detached, "run_bounded", lambda *args, **kwargs: waits.append(args))
    run()
    assert [c[0][-1] for c in started] == ["session-end", "--tail"]
    assert waits == []


@pytest.mark.parametrize("error", [FileNotFoundError, RuntimeError])
def test_a_start_that_fails_does_not_fail_the_hook(run, monkeypatch, error):
    monkeypatch.setenv("CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE", "true")

    def refuse(cmd, **kwargs):
        raise error(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
    run()


def test_session_end_and_pre_compact_read_option_files_on_codex(tmp_path, run, started):
    config = tmp_path / "c" / "agent-memory"
    config.mkdir(parents=True)
    (config / "store").write_text(f"{tmp_path}/named\n")
    (config / "auto_curation").write_text("true\n")
    (config / "auto_capture").write_text("true\n")
    run("--host", "codex")
    capture, tail = started
    assert capture[0][-4:] == ["mem-capture", "auto", "--trigger", "session-end"]
    assert tail[0][-4:] == [*TAIL, "--auto"]
    assert tail[1]["env"]["MEM_STORE"] == f"{tmp_path}/named"
    assert tail[1]["env"]["MEM_HOST"] == "codex"


def test_end_codex_no_options_commits(run, started):
    run("--host", "codex")
    assert scripts(started) == [" ".join(TAIL)]


def test_the_hook_reads_input_but_the_tail_does_not(run, started, monkeypatch):
    """`--tail` is started with its input closed: the dispatcher must not wait on it."""
    reads = []
    monkeypatch.setattr(
        dispatch.hook_input, "read_stdin", lambda *args, **kwargs: reads.append(1) or ""
    )
    run(event_args=("--tail",))
    assert reads == []
    run()
    assert reads == [1]


# --- the tail: commit, then the automatic runs together --------------------------------------------------------


class _Fake:
    """A started process: `wait` logs and returns, or times out when `hang`."""

    def __init__(self, log, name, hang=False):
        self.log, self.name, self.hang = log, name, hang
        self.killed = False

    def wait(self, timeout=None):
        self.log.append(f"wait {self.name}")
        if self.hang and timeout is not None and not self.killed:
            raise subprocess.TimeoutExpired(self.name, timeout)
        return 0


@pytest.fixture
def tail(monkeypatch, tmp_path):
    log = []
    children = []
    hang = set()
    fail = set()

    def popen(cmd, **kwargs):
        name = scripts([(cmd, 0, 0)])[0].split()[0]
        if name in fail:
            raise OSError(name)
        log.append(f"start {name}")
        child = _Fake(log, name, hang=name in hang)
        children.append(child)
        return child

    def kill(child, **kwargs):
        log.append(f"kill {child.name}")
        child.killed = True

    monkeypatch.setattr(processes, "popen_detached", popen)
    monkeypatch.setattr(processes, "kill_tree", kill)
    monkeypatch.setenv("MEM_STORE", "/s")
    return log, hang, fail


def run_tail(run, *flags):
    run(*flags, event_args=("--tail",))


def test_session_end_commits_before_auto_runs(run, tail):
    log, _, _ = tail
    run_tail(run, "--auto", "--settle")
    assert log == [
        "start history",
        "wait history",
        "start mem-auto",
        "start mem-settle",
        "wait mem-auto",
        "wait mem-settle",
    ]  # both runs started before either is awaited, as `&` then `wait`


def test_the_tail_commits_with_the_hook_flags_and_the_store(run, tail, monkeypatch):
    calls = []
    monkeypatch.setattr(
        processes, "popen_detached", lambda cmd, **kw: calls.append((cmd, kw)) or _Fake([], "x")
    )
    run_tail(run, "--claude", "/c", "--auto", "--settle")
    assert [" ".join(c[0][c[0].index("memory_cli") + 1 :]) for c in calls] == [
        "history commit --hook --detached",
        "--bin mem-auto run --store /s --claude /c",
        "--bin mem-settle run --store /s --minutes 0 --claude /c",
    ]
    assert all(c[1]["stdin"] == subprocess.DEVNULL for c in calls)
    assert all(c[1]["env"]["MEM_STORE"] == "/s" for c in calls)


def test_the_tail_without_flags_only_commits(run, tail):
    log, _, _ = tail
    run_tail(run)
    assert log == ["start history", "wait history"]


def test_session_end_hook_exits_0_when_git_hangs(run, tail, monkeypatch):
    """A commit over its bound is killed with its tree, and the automatic runs still start."""
    log, hang, _ = tail
    hang.add("history")
    monkeypatch.setattr(session_end, "COMMIT_LIMIT", 0.05)
    run_tail(run, "--auto", "--settle")
    assert log[:4] == ["start history", "wait history", "kill history", "wait history"]
    assert {"start mem-auto", "start mem-settle"} <= set(log)


def test_session_end_hook_exits_0_when_git_fails(run, tail):
    """A commit that cannot start, or an automatic run that cannot, is silent and the other run goes ahead."""
    log, _, fail = tail
    fail.update({"history", "mem-auto"})
    run_tail(run, "--auto", "--settle")
    assert log == ["start mem-settle", "wait mem-settle"]


def test_the_tail_never_raises(run, tail, monkeypatch):
    def broken(cmd, **kwargs):
        raise RuntimeError(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", broken)
    monkeypatch.setattr(os, "environ", {})
    run_tail(run, "--auto")


# --- a real process --------------------------------------------------------------------------------------------


def real_hook(tmp_path, git_source, **options):
    """A store, a fake `git` (Python source, an `.exe` on Windows) first on PATH and the hook's environment for a real
    `mem hook session-end` process."""
    store = tmp_path / "store"
    store.mkdir()
    subprocess.run([GIT, "-C", str(store), "init", "-q"], check=True)
    bindir = tmp_path / "fake"
    bindir.mkdir()
    write_fake(bindir, "git", git_source)
    env = {
        **os.environ,
        "PATH": f"{bindir}{os.pathsep}{PATH}",
        "HOME": str(tmp_path / "home"),
        "MEM_DATA": str(tmp_path / "d"),
        "XDG_CONFIG_HOME": str(tmp_path / "c"),
        "CLAUDE_PLUGIN_OPTION_STORE": str(store),
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_SYSTEM": os.devnull,
    }
    for name in OPTIONS[:2] + OPTIONS[4:]:
        if name != "CLAUDE_PLUGIN_OPTION_STORE":
            env.pop(name, None)
    env.update(options)
    began = time.monotonic()
    done = subprocess.run(
        [sys.executable, "-m", "memory_cli", "hook", "session-end"],
        cwd=ENGINE,
        input=INPUT.encode(),
        env=env,
        capture_output=True,
        check=False,
        timeout=30,
    )
    assert done.returncode == 0 and not done.stdout, done.stderr
    return time.monotonic() - began


def wait_lines(path, count, seconds=10):
    end = time.monotonic() + seconds
    lines: list[str] = []
    while time.monotonic() < end:
        lines = path.read_text().split() if path.exists() else []
        if len(lines) >= count:
            return lines
        time.sleep(0.05)
    return lines


@pytest.mark.slow
def test_session_end_returns_before_commit_finishes(tmp_path):
    """The hook returns at once while the tail's commit (a `git` that sleeps) is still running."""
    marker = tmp_path / "marker"
    elapsed = real_hook(
        tmp_path, f"import time\ntime.sleep(2)\nopen({str(marker)!r}, 'a').write('finished\\n')\n"
    )
    assert elapsed < 1 and not marker.exists()
    # written after the sleep: a commit killed with the hook would never leave it
    assert wait_lines(marker, 1, 10) == ["finished"]


@pytest.mark.slow
def test_session_end_commits_before_auto_runs_in_real_processes(tmp_path):
    """The automatic run starts only once the (slow) commit step has finished: a fake `git` and a fake `mem-auto`
    (a `sitecustomize` on PYTHONPATH that records the run and exits) write to one file."""
    order = tmp_path / "order"
    fake = tmp_path / "site"
    fake.mkdir()
    (fake / "sitecustomize.py").write_text(
        "import os, sys\n"
        "if sys.argv[1:3] == ['--bin', 'mem-auto'] or sys.argv[2:4] == ['--bin', 'mem-auto']:\n"
        f"    open({str(order)!r}, 'a').write('auto\\n')\n"
        "    os._exit(0)\n",
        encoding="utf-8",
    )
    real_hook(
        tmp_path,
        f"import time\ntime.sleep(0.3)\nopen({str(order)!r}, 'a').write('commit\\n')\n",  # every git call is slow
        CLAUDE_PLUGIN_OPTION_AUTO_CURATION="true",
        PYTHONPATH=str(fake),
    )
    lines = []
    end = time.monotonic() + 10
    while "auto" not in lines and time.monotonic() < end:
        time.sleep(0.05)
        lines = order.read_text().split() if order.exists() else []
    assert lines[-1:] == ["auto"] and set(lines[:-1]) == {"commit"} and len(lines) > 1
