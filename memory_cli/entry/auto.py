"""mem-auto: one bounded curation run in the background, started by the SessionEnd hook when the plugin option
`auto_curation` is exactly `true`.

`run` (detached, no output): takes the store-wide run lock first and exits quietly when it is busy; checks the option
and that the records written since the last run's end (or the last curation pass, whichever is later) reach the
threshold (option `auto_curation_threshold`, default 10: global memories plus notes of the store, counted by
`mem curate --new-since`); writes status `running`; then the phases, in order, within the run's budget (option
`auto_curation_budget`, default 2 USD): `curate` (the curator in apply mode, where only `mem curate apply --safe`
changes anything, then `mem-synthesize` for the store topics with 8 notes or more and no synthesis) and `integrate`
(loose notes joined to their syntheses by `entry/integrate.py::run_locked` with the budget left; each committed group
is logged with its `mem-integrate --undo` route) and `split` (at most one verified split by
`entry/split_auto.py::run_locked` with the budget left, only while `SPLIT_ENABLED`; its committed group is logged with
its `mem synthesis split --undo` route). A session without a cost report or with unknown spend ends the run
before any further phase. Status, logs and transcripts: `<state folder>/auto/<id>/`, mode 0700, runs kept 30 days.
It never records `mem curate --done`.

Retry: an `integrate` or `split` phase that recorded a failure, or was not started for lack of budget, sets `retry` in the
status (a list of phase names; the mark is written when the phase starts, so a killed run leaves it); one that completes without failure (no candidates, only ambiguous ones or a checker abstention count) clears it. While `retry` is
set and the option is on, a trigger below the threshold runs only the marked phases (no curator, no synthesis) and
leaves the count window (`window`, else `finished`, else `started`) where it was; at the threshold every phase runs.
A phase not started because the run stopped is marked too. A retry-only run that ends with failures sets `retry_held`:
below the threshold the marks then wait (one retry per failure) for the next full run, which clears the hold.

Usage: mem-auto run [--store PATH] [--claude PATH] [--budget USD] [--threshold N] | status | ack | due | --self-check
"""

from __future__ import annotations

import argparse
import functools
import json
import logging
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

if TYPE_CHECKING:
    from collections.abc import Callable

from memory_cli.core import auto_state as au
from memory_cli.core import codex_pass, jobs, protocol, resources
from memory_cli.core import runner as runners
from memory_cli.entry import integrate, split_auto
from memory_cli.synthesize import pipeline as sp
from memory_cli.synthesize import run as synth_run
from memory_cli.synthesize import topics as synth_topics

logger = logging.getLogger(__name__)

OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION"
BUDGET_OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_BUDGET"
THRESHOLD_OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_THRESHOLD"
DEFAULT_BUDGET = 2.0  # USD per run
DEFAULT_THRESHOLD = 10  # new memories and notes that start a run
CURATE = "curate"
INTEGRATE = "integrate"
SPLIT = "split"
KEEP_SECONDS = 30 * 86400
DIR_MODE = 0o700
CHECK_BUDGET = 0.6
CHECK_THRESHOLD = 3
AGENT = "memory:memory-curator"
SESSION_VARS = (
    "CLAUDE_ENV_FILE",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
)


def budget_of(value: str | float | None) -> float:
    if value is None:
        return DEFAULT_BUDGET
    try:
        number = float(value)
    except ValueError:
        return DEFAULT_BUDGET
    return number if number > 0 else DEFAULT_BUDGET


def threshold_of(value: str | int | None) -> int:
    if value is None:
        return DEFAULT_THRESHOLD
    try:
        number = int(value)
    except ValueError:
        return DEFAULT_THRESHOLD
    return number if number > 0 else DEFAULT_THRESHOLD


def stamp(seconds: float | None) -> str:
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(seconds)) if seconds else "never"


class State:
    """The files of one store's automatic runs."""

    def __init__(self, store: Path):
        self.store = store
        self.dir = au.auto_dir(synth_run.state_dir(), store)

    def status(self) -> dict:
        return jobs.read_json(self.dir / jobs.STATUS_NAME)

    def save_status(self, **changes) -> dict:
        jobs.private_dir(self.dir)
        data = {**self.status(), **changes}
        jobs.write_json(self.dir / jobs.STATUS_NAME, data)
        return data


def window_start(status: dict) -> object:
    """Where the count window starts: `window` is set by a full run at its end and kept by retry-only runs; a full
    run clears it when it starts. From the end of the last run, not its start: its own attaches and merges are not
    new work (a killed run has no end)."""
    return status.get("window") or status.get("finished") or status.get("started")


def count_new(state: State, env: dict) -> int:
    """Records written since the last run ended (or the last curation pass, whichever is later)."""
    since = window_start(state.status())
    found = sp.mem(
        state.store,
        env,
        "curate",
        "--new-since",
        str(float(since) if isinstance(since, (int, float)) else 0),
    )
    if found.returncode or not found.stdout.strip().isdigit():
        raise RuntimeError(f"mem curate --new-since failed: {found.stderr.strip()[:150]}")
    return int(found.stdout.strip())


def topics_due(state: State, env: dict) -> list[str]:
    found = sp.mem(state.store, env, "curate", "--notes")
    if found.returncode:
        raise RuntimeError(f"mem curate --notes failed: {found.stderr.strip()[:150]}")
    return synth_run.topics_without_synthesis(found.stdout)


def prune(state: State, now: float) -> None:
    jobs.prune_runs_older(state.dir / "runs", now, KEEP_SECONDS)


class RunContext(NamedTuple):
    state: State
    claude: str
    budget: float
    root: Path
    log: Callable[[str], None]


class Phase(NamedTuple):
    name: str
    run: Callable[[RunContext, dict], None]


def _curate(ctx: RunContext, acct: dict) -> None:
    """The curator, then the synthesis of the topics due. A session without a cost report or with unknown spend sets
    `acct["stop"]`."""
    state, claude, run_budget, root, log = ctx
    env = synth_run.session_env(state.store)
    store = state.store
    settings = root / "settings.json"
    settings.write_text(
        json.dumps({
            "pluginConfigs": {"memory": {"options": {"store": str(store)}}},
            "disableAllHooks": True,
        }),
        encoding="utf-8",
    )  # no hook of the sessions may commit or start a run
    synth_run.history_commit(store, env, "mem-auto: before curation", log)
    work = root / "curator-work"
    work.mkdir(mode=DIR_MODE)
    done = sp.run_session(
        claude,
        "haiku",
        "apply",
        work,
        settings,
        env=env,
        log=root / "01-curator.jsonl",
        timeout=900,
        agent=AGENT,
        max_budget=run_budget,
        read_roots=sp.session_roots(store, env, work),
    )
    acct["cost"] += done["cost"]
    log(
        f"curator: has_result={done['has_result']} error={done['error']} cost={done['cost']:.3f} "
        f"answer={' '.join(done['answer'].split())[:300]}"
    )
    synth_run.history_commit(store, env, "mem-auto: after curation", log)
    if (
        not done["has_result"] or not done["cost_known"]
    ):  # unknown spend: the budget left cannot be computed
        acct["failures"].append(sp.NO_COST)
        acct["stop"] = True
        return
    if done["error"]:
        acct["failures"].append("curator session failed")
    _synthesize(ctx, acct, env)


def _synthesize(ctx: RunContext, acct: dict, env: dict) -> None:
    """The store topics due, within the budget left; whatever finished is counted."""
    state, claude, run_budget, root, log = ctx
    store = state.store
    topics = topics_due(state, env)
    log(f"topics due: {topics}")
    if topics:
        rows: list[dict] = []
        try:
            synth_topics.run(
                claude,
                store,
                topics,
                max(run_budget - acct["cost"], 0.0),
                False,
                out=lambda text: log(f"synthesize: {text}"),
                root=root / "synthesize",
                rows_out=rows,
            )
        finally:  # rows arrive one by one: whatever finished is counted even when the call raises
            for row in rows:
                acct["cost"] += row["cost"]
                if sp.NO_COST in row["status"]:
                    acct["stop"] = True
                # "ok, references not added: ..." is a written synthesis: `mem-synthesize --backfill` adds them later.
                if row["status"].split(",")[0] not in {
                    "ok",
                    "not started: budget",
                    "not started: unknown spend",
                }:
                    acct["failures"].append(f"topic {row['topic']}: {row['status']}")


def _overspent(cost: float, remaining: float, log, phase: str) -> bool:
    """A phase that spent more than the budget it was given: logged; the caller stops the run and keeps its mark."""
    over = cost > remaining + integrate.EPSILON
    if over:
        log(f"{phase}: spent more than the budget it was given")
    return over


def _integrate(ctx: RunContext, acct: dict) -> None:
    """Joins loose notes to their syntheses with the budget left. No budget left is no start: the phase stays marked
    for retry without a failure. A failure, or a halt on spend or on an unsettled intent, stops the run."""
    state, claude, run_budget, _, log = ctx
    remaining = run_budget - acct["cost"]
    if remaining <= integrate.EPSILON:
        log("integrate: not started: budget")
        acct["retry"].add(INTEGRATE)
        return
    acct["retry"].add(INTEGRATE)
    state.save_status(
        retry=sorted(acct["retry"])
    )  # a killed run leaves the phase marked: its intent is reconciled next
    job = integrate.run_locked(state.store, claude, remaining, stop_on_failure=True)
    record = job.record
    acct["cost"] += record.cost
    for text in record.failures:
        acct["failures"].append(f"integrate: {text}")
    for group in record.groups:
        log(
            f"integrate: group {group.group_id} ({', '.join(group.handles)}); "
            f"undo: mem-integrate --undo {record.run_id}"
        )
    log(f"integrate: cost={record.cost:.3f} failures={len(record.failures)}")
    over = _overspent(record.cost, remaining, log, INTEGRATE)
    if record.failures or over:
        acct["retry"].add(INTEGRATE)
    else:
        acct["retry"].discard(INTEGRATE)
    acct["stop"] = acct["stop"] or bool(
        record.failures or over or job.spend_halted or job.unresolved
    )


def _split(ctx: RunContext, acct: dict) -> None:
    """At most one verified split with the budget left, under the rules of `_integrate`: no budget is no start (marked
    for retry), a failure or unknown spend stops the run. No candidate, ambiguous candidates only and a checker
    abstention are clean completions."""
    state, claude, run_budget, _, log = ctx
    remaining = run_budget - acct["cost"]
    acct["retry"].add(SPLIT)
    if remaining <= integrate.EPSILON:
        log("split: not started: budget")
        return
    state.save_status(retry=sorted(acct["retry"]))  # a killed run leaves the phase marked
    result = split_auto.run_locked(state.store, claude, remaining)
    acct["cost"] += result.cost
    for text in result.failures:
        acct["failures"].append(f"split: {text}")
    if result.group:
        log(f"split: group {result.group}; undo: {result.undo}")
    log(f"split: cost={result.cost:.3f} failures={len(result.failures)}")
    if result.failures or not result.cost_known:
        acct["stop"] = True
    elif _overspent(result.cost, remaining, log, SPLIT):
        acct["stop"] = True  # the mark stays
    else:
        acct["retry"].discard(SPLIT)


SPLIT_ENABLED = True  # on after the paid trial (stage 5 plan, 2026-11-28); False removes the phase


def active_phases() -> tuple[Phase, ...]:
    """The phases in run order: `curate`, `integrate`, then `split` while `SPLIT_ENABLED`."""
    return PHASES + ((Phase(SPLIT, _split),) if SPLIT_ENABLED else ())


PHASES = (
    Phase(CURATE, _curate),
    Phase(INTEGRATE, _integrate),
)  # run in this order; `active_phases` adds `split`


def run_steps(ctx: RunContext, acct: dict, names: frozenset[str] | None = None) -> None:
    """The phases named (all by default), in order. `acct` (`cost`, `failures`, `retry`) is filled as work finishes, so
    an exception later still leaves what was spent. A stopping failure (`acct["stop"]`) ends the run: no further phase,
    and each phase left unstarted is marked for retry."""
    pending = [p for p in active_phases() if names is None or p.name in names]
    for index, phase in enumerate(pending):
        phase.run(ctx, acct)
        if acct["stop"]:
            acct["retry"].update(
                p.name for p in pending[index + 1 :]
            )  # not started: stays eligible
            return


def _append_log(log_file: Path, text: str) -> None:
    fd_log = os.open(log_file, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
    with os.fdopen(fd_log, "a", encoding="utf-8") as f:
        f.write(f"{time.strftime('%H:%M:%S')} {text}\n")


def _finish(state: State, acct: dict) -> None:
    """The end status, written while the lock is still held."""
    failures = acct["failures"]
    log_file = acct["log"]
    finished = time.time()
    reason = "; ".join(failures)
    if log_file is None:  # the run never started (the count failed): the count window must not move
        if failures:
            state.save_status(failure={"at": finished, "reason": reason, "log": ""})
        return
    state.save_status(
        state="failed" if failures else "ok",
        finished=finished,
        cost=acct["cost"],
        reason=reason,
        retry=sorted(acct["retry"]),
        retry_held=acct["retry_only"] and bool(failures),
        window=acct["window"] if acct["window"] is not None else finished,
        **(
            {"failure": {"at": finished, "reason": reason, "log": str(log_file)}}
            if failures
            else {}
        ),
    )


def _marked(state: State) -> frozenset[str]:
    """The phases the last run left marked for retry (only names this module knows)."""
    found = state.status().get("retry")
    known = {phase.name for phase in active_phases()}
    return frozenset(n for n in found if n in known) if isinstance(found, list) else frozenset()


def _held(state: State) -> bool:
    """A retry-only run ended with failures: the marks wait for the next full run (one retry per failure)."""
    return state.status().get("retry_held") is True


def _gates(
    state: State, budget_arg: str | float | None, threshold_arg: str | int | None
) -> tuple[float, frozenset[str] | None] | None:
    """(the run budget, the phases to run) when the option is on and a run is due, else None. The phases are None
    (all) when the new records reach the threshold, else only those marked for retry."""
    if os.environ.get(OPTION) != "true":
        return None
    budget = budget_of(budget_arg if budget_arg is not None else os.environ.get(BUDGET_OPTION))
    threshold = threshold_of(
        threshold_arg if threshold_arg is not None else os.environ.get(THRESHOLD_OPTION)
    )
    if count_new(state, synth_run.session_env(state.store)) >= threshold:
        return budget, None
    marked = _marked(state)
    return (budget, marked) if marked and not _held(state) else None


def _start(state: State, acct: dict, *, full: bool) -> tuple[Path, Path]:
    """The run folder and its log; writes status `running`. A full run clears the count window (a killed one counts
    from its start); a retry-only run keeps it, so its own start and end do not move the count."""
    now = time.time()
    previous = state.status()
    stale = jobs.failure(
        {
            "state": previous.get("state"),
            "started": previous.get("started"),
            "log": previous.get("log"),
        },
        now,
    )
    root = state.dir / "runs" / f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
    jobs.private_dir(root)
    prune(state, now)
    log_file = root / "log.txt"
    acct["log"] = log_file
    # a killed run leaves this `running` behind: shown as failed after an hour, and its failure kept here
    extra = {"failure": stale} if stale and not previous.get("failure") else {}
    window = {"window": None, "retry_held": False} if full else {}
    state.save_status(
        state="running",
        started=now,
        finished=None,
        cost=0.0,
        reason="",
        log=str(log_file),
        **window,
        **extra,
    )
    return root, log_file


def _execute(
    state: State,
    claude: str | None,
    budget_arg: str | float | None,
    threshold_arg: str | int | None,
    acct: dict,
) -> None:
    gate = _gates(state, budget_arg, threshold_arg)
    if gate is None:
        return
    budget, names = gate
    acct["retry"] = set(_marked(state))
    acct["window"] = None if names is None else window_start(state.status())
    acct["retry_only"] = names is not None
    root, log_file = _start(state, acct, full=names is None)
    log = functools.partial(_append_log, log_file)
    log(f"start: budget {budget:.2f}, phases: {', '.join(sorted(names)) if names else 'all'}")
    if not claude:
        acct["failures"].append("no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)")
    else:
        run_steps(RunContext(state, claude, budget, root, log), acct, names)
    if acct["cost"] > budget + 1e-9:
        acct["failures"].append(f"cost {acct['cost']:.2f} USD is over the budget {budget:.2f}")
    _finish(state, acct)


def cmd_run(
    store: Path, claude: str | None, budget_arg: str | float | None, threshold_arg: str | int | None
) -> int:
    state = State(store)
    fd = jobs.take_run_lock(state.dir)  # the first action: a busy lock means a run is going
    if fd is None:
        return 0
    acct: dict = {
        "cost": 0.0,
        "failures": [],
        "log": None,
        "stop": False,
        "retry": set(),
        "retry_only": False,
        "window": None,
    }
    try:
        _execute(state, claude, budget_arg, threshold_arg, acct)
    except (
        Exception
    ) as exc:  # anything after the lock ends as a `failed` status; a killed run is the stale case
        logger.debug("automatic curation run failed", exc_info=True)
        acct["failures"].append(f"{type(exc).__name__}: {exc}"[:150])
        try:
            _finish(state, acct)
        except Exception:
            logger.debug("the end status could not be written", exc_info=True)
    finally:
        os.close(fd)
    return 0


def cmd_due(store: Path, threshold_arg: str | None) -> int:
    state = State(store)
    threshold = threshold_of(threshold_arg or os.environ.get(THRESHOLD_OPTION))
    marked = _marked(state)
    try:
        count = count_new(state, synth_run.session_env(store))
    except RuntimeError as exc:
        print(f"would not start: {exc}")
        return 0
    why = (
        "the option auto_curation is not exactly true"
        if os.environ.get(OPTION) != "true"
        else "a run holds the lock"
        if au.run_lock_held(synth_run.state_dir(), store)
        else f"{count} is under the threshold"
        if count < threshold and not (marked and not _held(state))
        else ""
    )
    retry = f"; retry: {', '.join(sorted(marked))}" if marked else ""
    retry += " (held until the next full run)" if marked and _held(state) else ""
    print(
        f"new records since the last run or pass: {count}; threshold: {threshold}{retry}; "
        + (f"would not start: {why}" if why else "would start")
    )
    return 0


def cmd_status(store: Path) -> int:
    state = State(store)
    data = state.status()
    if not data:
        print("no automatic run yet")
        return 0
    now = time.time()
    shown = data.get("state", "?")
    if shown == "running" and now - float(data.get("started") or 0) > jobs.STALE_RUNNING_SECONDS:
        shown = "failed (a run that did not finish)"
    print(
        f"last run: {stamp(data.get('started'))}, state {shown}, cost {float(data.get('cost') or 0):.3f} USD"
    )
    if data.get("reason"):
        print(f"reason: {data['reason']}")
    if marked := _marked(state):
        when = "held until the next full run" if _held(state) else "runs alone at the next trigger"
        print(f"retry: {', '.join(sorted(marked))} ({when})")
    print(f"log: {data.get('log') or '(none)'}")
    found = jobs.failure(data, now)
    print(f"unacknowledged failure: {'yes (mem-auto ack clears it)' if found else 'no'}")
    return 0


def cmd_ack(store: Path) -> int:
    state = State(store)
    data = state.status()
    if data:
        changes: dict = {"failure": None}
        if jobs.failure({"state": data.get("state"), "started": data.get("started")}, time.time()):
            changes["state"] = "failed"  # a stale `running` is closed
        state.save_status(**changes)
    print("acknowledged: the failure line is cleared")
    return 0


def self_check() -> int:
    """No model: the lock, the folder mode, the options, and a run with the option unset (it starts nothing)."""
    assert budget_of("x") == DEFAULT_BUDGET
    assert math.isclose(budget_of("0.6"), CHECK_BUDGET)
    assert threshold_of("3") == CHECK_THRESHOLD
    assert threshold_of("0") == DEFAULT_THRESHOLD and threshold_of(None) == DEFAULT_THRESHOLD
    with tempfile.TemporaryDirectory(prefix="mem-auto-check-") as tmp_name:
        tmp = Path(tmp_name)
        for name, folder in (
            ("MEM_DATA", "data"),
            ("XDG_DATA_HOME", "share"),
            ("MEM_PROJECT", "project"),
            ("XDG_CONFIG_HOME", "cfg"),
        ):
            os.environ[name] = str(tmp / folder)
        os.environ.pop("MEM_MEMORIES", None)
        store = tmp / "store"
        init = subprocess.run(
            [*sp.MEM, "init", str(store)],
            env=resources.child_env(),
            capture_output=True,
            text=True,
            check=False,
        )
        assert init.returncode == 0, init.stderr
        state = State(store)
        held = jobs.take_run_lock(state.dir)
        assert held is not None and jobs.take_run_lock(state.dir) is None
        assert au.run_lock_held(Path(os.environ["MEM_DATA"]), store)
        os.close(held)
        assert not au.run_lock_held(Path(os.environ["MEM_DATA"]), store)
        assert (state.dir.stat().st_mode & 0o777) == DIR_MODE, oct(state.dir.stat().st_mode)
        os.environ.pop(OPTION, None)
        assert cmd_run(store, "/nonexistent", "2", 1) == 0 and not state.status().get("state"), (
            "ran with the option unset"
        )
        os.environ[OPTION] = "true"
        assert cmd_run(store, "/nonexistent", "2", 1000) == 0 and not state.status().get("state"), (
            "ran under the threshold"
        )
        assert count_new(state, synth_run.session_env(store)) == 0
    print("self-check passed")
    return 0


def _missing_store(store: Path | None, command: str) -> int:
    if command != "run":  # run is silent: it starts from a hook
        print(f"mem-auto: no store at {store}", file=sys.stderr)
    return 0 if command == "run" else 2


def _dispatch(args: argparse.Namespace, store: Path) -> int:
    if args.command == "run":
        for name in SESSION_VARS:  # left over from the session that started this process
            os.environ.pop(name, None)
        return cmd_run(store, args.claude, args.budget, args.threshold)
    return {
        "due": lambda: cmd_due(store, args.threshold),
        "status": lambda: cmd_status(store),
        "ack": lambda: cmd_ack(store),
    }[args.command]()


def main(argv: list[str] | None = None) -> int:
    protocol.require()
    parser = argparse.ArgumentParser(
        prog="mem-auto", description=(__doc__ or "mem-auto").splitlines()[0]
    )
    parser.add_argument("command", nargs="?", choices=["run", "status", "ack", "due"])
    parser.add_argument(
        "--store", type=Path, help="default: the store `mem` resolves (MEM_STORE, else the default)"
    )
    parser.add_argument(
        "--claude", default=os.environ.get("CLAUDE_CODE_EXECPATH") or shutil.which("claude")
    )
    runners.add_flag(parser)
    parser.add_argument(
        "--budget",
        help=f"USD per run (default: the option auto_curation_budget, else {DEFAULT_BUDGET})",
    )
    parser.add_argument(
        "--threshold",
        help=f"new records that start a run (default: the option auto_curation_threshold, else {DEFAULT_THRESHOLD})",
    )
    parser.add_argument(
        "--self-check",
        action="store_true",
        help="no model: prove the lock, the folder mode and the gates",
    )
    args = parser.parse_args(argv)
    if args.self_check:
        return self_check()
    if not args.command:
        parser.error("a command is required")
    if args.command == "run" and (
        refused := codex_pass.refuse_codex("mem-auto (the curator)", args.runner)
    ):
        return refused  # before the store check: a run that starts from a hook is silent otherwise
    store = args.store.expanduser().resolve() if args.store else synth_run.default_store()
    if store is None or not (store / "mem-store.yaml").is_file():
        return _missing_store(store, args.command)
    return _dispatch(args, store)
