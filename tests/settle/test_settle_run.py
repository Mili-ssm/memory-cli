"""Background settling: `bin/mem-settle`, the write-path trigger, the hooks and the session start lines."""

import json
import os
import subprocess
import time

import pytest
from memory_cli import mem
from memory_cli.core import jobs
from memory_cli.entry import settle
from memory_cli.settle import state as settle_state
from memory_cli.settle import verdicts as settle_verdicts
from settle_world import (
    NEW,
    OLD,
    calls,
    on,
    put,
    remember,
    seed,
    settle_main,
    settle_process,
    settle_run,
    status,
    text_of,
    wait_status,
    world,
)
from support.markers import needs_uv
from support.paths import PLUGIN

__all__ = ["on", "world"]  # re-exported: pytest finds these fixtures in this module by their names

SESSION_ENV = PLUGIN / "hooks" / "session-env.sh"
SESSION_END = PLUGIN / "hooks" / "session-end.sh"
# Negative waits: how long to wait before concluding that a trigger did NOT start a detached run. Measured 2026-11-25
# (20 samples, shared uv cache, serial and under `-n auto` load): write or hook to first fake-claude call 0.33-0.40 s
# serial, 0.34-0.45 s under load. Kept at the original 1.5 s: a cold uv cache (a fresh clone or machine) adds about
# 0.35 s per launch plus a fetch, and a shorter window would let a late start pass unnoticed.
NEGATIVE_WINDOW = 1.5
RETURN_LIMIT = 5  # seconds a hook or write may take to return: the run must be detached
SECOND_CALL = 2


def slow_process(test):
    """A real process, a detached run or a negative wait: the slow tier, and it needs `uv`."""
    return pytest.mark.slow(needs_uv(test))


def test_a_run_with_pairs_starts_one_limited_session_and_applies_the_verdicts(world):
    seed(world)
    done = settle_run(world)
    assert done.returncode == 0 and not done.stdout and not done.stderr
    assert calls(world) == 1
    (args,) = world.claude.argvs
    assert (
        args[args.index("--model") + 1] == "haiku" and args[args.index("--effort") + 1] == "medium"
    )
    assert args[args.index("--max-budget-usd") + 1] == "0.2500"
    allowed = args[args.index("--allowedTools") + 1 : args.index("--disallowedTools")]
    assert not any("Bash" in t for t in allowed) and [t[:5] for t in allowed] == [
        "Read(",
        "Write",
        "Edit(",
    ]
    s = status(world)
    assert (
        s["state"] == "ok"
        and s["pairs"] == 1
        and s["cost"] == pytest.approx(0.03)
        and "1 applied" in s["summary"]
    )
    assert "status: superseded" in (world.folder / "old-one.md").read_text()
    assert "status: active" in (world.folder / "new-one.md").read_text()


def test_a_run_without_pairs_starts_no_session(world):
    seed(world, new=False)
    put(world.folder, "other-one", "Zebra migration windows differ per region.", "2026-11-16")
    done = settle_run(world)
    assert done.returncode == 0 and calls(world) == 0
    assert status(world)["state"] == "ok" and status(world)["pairs"] == 0


def test_nothing_new_starts_nothing_and_leaves_no_status(world):
    seed(world, new=False)
    assert (
        settle_run(world).returncode == 0
        and calls(world) == 0
        and not (world.state / "status.json").exists()
    )


@pytest.mark.parametrize(
    "mode,why",
    [("nofile", "no verdicts file"), ("badjson", "not valid JSON"), ("error", "session failed")],
)
def test_a_bad_session_is_a_failure_that_applies_nothing_and_shows_at_session_start(
    world, capsys, mode, why
):
    seed(world)
    settle_run(world, mode=mode)
    s = status(world)
    assert s["state"] == "failed" and why in s["reason"] and s["failure"]["reason"] == s["reason"]
    assert "status: superseded" not in (world.folder / "old-one.md").read_text()
    line = [
        ln
        for ln in text_of(world, capsys).splitlines()
        if ln.startswith("Automatic settling failed")
    ]
    assert len(line) == 1 and why in line[0] and "mem-settle ack" in line[0]
    assert settle_main("ack", "--store", str(world.store)).returncode == 0
    assert "Automatic settling failed" not in text_of(world, capsys)


def test_a_failed_run_is_not_retried_within_the_minutes(world):
    seed(world)
    settle_run(world, "--minutes", "30", mode="nofile")
    settle_run(world, "--minutes", "30")
    assert calls(world) == 1 and status(world)["state"] == "failed"
    settle_run(world, "--minutes", "0")  # session end asks with 0 minutes: a failure still waits
    assert calls(world) == 1 and status(world)["state"] == "failed"
    old = status(world)
    old["finished"] -= 3600
    (world.state / "status.json").write_text(json.dumps(old))
    settle_run(world, "--minutes", "0")
    assert calls(world) == SECOND_CALL and status(world)["state"] == "ok"


def test_a_held_lock_makes_a_second_run_exit_silently(world):
    seed(world)
    fd = jobs.take_run_lock(world.state)
    assert fd is not None
    try:
        done = settle_run(world)
        assert done.returncode == 0 and not done.stdout and not done.stderr and calls(world) == 0
    finally:
        os.close(fd)


def test_dry_run_starts_and_changes_nothing(world):
    seed(world)
    done = settle_main("run", "--dry-run", "--store", str(world.store), "--minutes", "0")
    assert (
        "would start" in done.stdout
        and calls(world) == 0
        and not (world.state / "status.json").exists()
    )


def test_the_runner_flag_does_not_leak_into_later_tests(world):
    done = settle_main("run", "--dry-run", "--runner", "codex", "--store", str(world.store))
    assert done.returncode == 0
    assert "MEM_RUNNER" not in os.environ


@slow_process
def test_self_check_passes_in_process(monkeypatch, capsys):
    """`--self-check` points the process environment at a temporary folder; the monkeypatch puts it back."""
    for name in ("MEM_DATA", "XDG_DATA_HOME", "MEM_PROJECT", "XDG_CONFIG_HOME", "MEM_MEMORIES"):
        monkeypatch.setenv(name, "x")
    assert settle.main(["--self-check"]) == 0
    assert "self-check passed" in capsys.readouterr().out


@slow_process
def test_the_launcher_runs_every_command_as_a_process(world):
    """`run`, `--dry-run`, `status`, `ack` and `--self-check` through `bin/mem-settle`: the exit codes and the output of a real process."""
    seed(world)
    store = ["--store", str(world.store)]
    dry = settle_process(world, "run", "--dry-run", *store, "--minutes", "0")
    assert dry.returncode == 0 and "would start" in dry.stdout and calls(world) == 0
    done = settle_process(world, "run", *store, "--claude", str(world.fake))
    assert done.returncode == 0 and not done.stdout and not done.stderr and calls(world) == 1
    shown = settle_process(world, "status", *store)
    assert shown.returncode == 0 and "state ok" in shown.stdout
    acked = settle_process(world, "ack", *store)
    assert acked.returncode == 0 and "acknowledged" in acked.stdout
    checked = settle_process(world, "--self-check")
    assert checked.returncode == 0 and "self-check passed" in checked.stdout


def test_the_session_start_text_has_one_settled_line_until_ack_or_undo(world, capsys):
    seed(world)
    settle_run(world)
    line = [ln for ln in text_of(world, capsys).splitlines() if "settled since" in ln]
    assert (
        len(line) == 1
        and "1 superseded" in line[0]
        and "mem settle undo <n>" in line[0]
        and "mem settle ack" in line[0]
    )
    assert mem.main(["--root", str(world.store), "settle", "ack"]) == 0
    assert "settled since" not in text_of(world, capsys)


# ---- the trigger in the write path ----


@slow_process
def test_a_global_write_starts_the_run_when_the_variables_are_set(world, on):
    seed(world, new=False)
    started = time.time()
    assert remember(world) == 0 and time.time() - started < RETURN_LIMIT
    assert wait_status(world) and status(world)["state"] == "ok" and calls(world) == 1


@slow_process
def test_a_memory_edit_starts_the_run_too(world, on, capsys):
    seed(world, new=False)
    put(world.folder, "new-one", "A different claim about zebra windows.", "2026-11-16")
    assert (
        mem.main(["--root", str(world.store), "settle", "ack"]) == 0
    )  # state exists; new-one is unjudged
    settle_verdicts.save_state(
        world.folder, {**settle_verdicts.load_state(world.folder), "judged": ["old-one"]}
    )
    assert (
        mem.main([
            "--root",
            str(world.store),
            "memory",
            "edit",
            "m:new-one",
            "--global",
            "--claim",
            NEW,
        ])
        == 0
    )
    assert wait_status(world) and calls(world) == 1


@slow_process
def test_no_variable_no_trigger(world, monkeypatch):
    seed(world, new=False)
    for name in (settle_state.ENV_FLAG, settle_state.ENV_MINUTES, settle_state.ENV_CLAUDE):
        monkeypatch.delenv(name, raising=False)
    assert remember(world) == 0
    time.sleep(NEGATIVE_WINDOW)
    assert calls(world) == 0 and not (world.state / "status.json").exists()


@slow_process
def test_a_pipeline_write_does_not_trigger(world, on):
    seed(world, new=False)
    assert remember(world, "--origin", "pipeline") == 0
    time.sleep(NEGATIVE_WINDOW)
    assert calls(world) == 0 and not (world.state / "status.json").exists()


@slow_process
def test_a_project_write_does_not_trigger(world, on, tmp_path, monkeypatch):
    seed(world, new=False)
    project = tmp_path / "proj"
    project.mkdir()
    subprocess.run(["git", "-C", str(project), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(project))
    assert (
        mem.main(["--root", str(world.store), "remember", "--kind", "lesson", "--claim", NEW]) == 0
    )
    time.sleep(NEGATIVE_WINDOW)
    assert calls(world) == 0 and not (world.state / "status.json").exists()


def test_a_broken_trigger_never_fails_the_write(world, on, monkeypatch):
    seed(world, new=False)

    def boom(*a, **k):
        raise OSError("no process")

    monkeypatch.setattr(settle_state.subprocess, "Popen", boom)
    assert remember(world) == 0
    monkeypatch.setattr(settle_verdicts, "due", lambda *a, **k: 1 / 0)
    assert remember(world, claim="Another unrelated claim about zebras.") == 0


@slow_process
def test_a_recent_apply_keeps_the_trigger_quiet(world, on):
    seed(world, new=False)
    state = settle_verdicts.load_state(world.folder)
    settle_verdicts.save_state(world.folder, {**state, "last_apply": time.time()})
    assert remember(world) == 0
    time.sleep(NEGATIVE_WINDOW)
    assert calls(world) == 0


# ---- the hooks ----


def hook_env(w, **extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith("CLAUDE_")}
    return {
        **env,
        "CLAUDE_PLUGIN_OPTION_STORE": str(w.store),
        "CLAUDE_CODE_EXECPATH": str(w.fake),
        **extra,
    }


@slow_process
def test_session_start_hook_exports_the_variables_and_initializes_the_state_only_when_on(world):
    put(world.folder, "old-one", OLD, "2026-11-01")
    off = world.tmp / "env-off"
    subprocess.run(
        [str(SESSION_ENV)],
        env=hook_env(world, CLAUDE_ENV_FILE=str(off)),
        input="{}",
        text=True,
        timeout=20,
        check=False,
    )
    assert "MEM_SETTLE" not in (off.read_text() if off.exists() else "")
    assert not (world.folder / settle_verdicts.STATE_NAME).exists()
    on_file = world.tmp / "env-on"
    done = subprocess.run(
        [str(SESSION_ENV)],
        env=hook_env(
            world,
            CLAUDE_ENV_FILE=str(on_file),
            CLAUDE_PLUGIN_OPTION_AUTO_SETTLE="true",
            CLAUDE_PLUGIN_OPTION_AUTO_SETTLE_MINUTES="12",
        ),
        input="{}",
        text=True,
        capture_output=True,
        timeout=20,
        check=False,
    )
    text = on_file.read_text()
    assert done.returncode == 0 and not done.stdout and "export MEM_SETTLE_AUTO=1" in text
    assert "MEM_SETTLE_MINUTES=12" in text and f"MEM_SETTLE_CLAUDE={world.fake}" in text
    assert (
        "old-one" in json.loads((world.folder / settle_verdicts.STATE_NAME).read_text())["judged"]
    )


@slow_process
def test_session_end_hook_starts_the_run_only_when_the_option_is_true(world):
    seed(world)
    for value in ("false", ""):
        done = subprocess.run(
            [str(SESSION_END)],
            env=hook_env(world, CLAUDE_PLUGIN_OPTION_AUTO_SETTLE=value),
            input="{}",
            text=True,
            capture_output=True,
            timeout=20,
            check=False,
        )
        assert done.returncode == 0 and not done.stdout and not done.stderr
    time.sleep(NEGATIVE_WINDOW)
    assert calls(world) == 0
    started = time.time()
    done = subprocess.run(
        [str(SESSION_END)],
        env=hook_env(world, CLAUDE_PLUGIN_OPTION_AUTO_SETTLE="true"),
        input="{}",
        text=True,
        capture_output=True,
        timeout=20,
        check=False,
    )
    assert done.returncode == 0 and time.time() - started < RETURN_LIMIT
    assert wait_status(world) and status(world)["state"] == "ok" and calls(world) == 1
