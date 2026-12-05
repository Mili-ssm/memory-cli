"""mem-capture: memory capture from session transcripts, by hand (`run`) or from a hook (`auto`, `sweep`).

This module holds the argument parser, the command dispatch and the launch; the logic is in the `capture` package
(`prompt`, `window`, `apply`, `auto`, `sweep`).

`run` reduces the transcript to an extract (`capture.extract`), gives it with the claims already recorded in the project's
memory to ONE headless session that has no Bash and no hooks, and keeps the candidates that `capture.validate` accepts
in a local JSON file. It writes nothing to the memory store and no hook runs it: it is started by hand.

With `--write`, code (never the model) then applies each kept candidate to the PROJECT's memory through `bin/mem`, so
every check that command makes at writing applies unchanged; nothing else runs it.

`auto --trigger {pre-compact,session-end}` is what a hook starts, detached and with its output discarded, when the plugin
option `auto_capture` is exactly `true`: it reads the hook JSON from standard input and the session from its saved
offset, in up to MAX_WINDOWS windows, and records what the windows hold in the project's memory (`run --write` per
window). It always exits 0 and prints nothing: it leaves `<data folder>/capture/status.json`, `log.jsonl` (counts only)
and `runs/<stamp>/`. `ack` clears the failure it left.

Usage: mem-capture run --transcript PATH --out FILE [--project DIR] [--since-line N] [--forward] [--model NAME] [--budget USD]
                       [--claude PATH] [--no-rules] [--keep-work] [--write]
       mem-capture auto --trigger {pre-compact,session-end} [--claude PATH] < hook.json
       mem-capture ack
"""

from __future__ import annotations

import argparse
import math
import os
import sys
from pathlib import Path

from memory_cli.capture import state as cs
from memory_cli.capture.auto import DEFAULT_BUDGET, AutoRun, auto, data_dir
from memory_cli.capture.sweep import sweep
from memory_cli.capture.window import Window, run_window_of
from memory_cli.core import codex_pass, jobs, protocol
from memory_cli.core import runner as runners
from memory_cli.core.platform import executables, locks

DEFAULT_MODEL = "haiku"


def budget_arg(value: str) -> float:
    try:
        number = float(value)
    except ValueError:
        raise argparse.ArgumentTypeError(f"not a number: {value!r}") from None
    if not math.isfinite(number) or number <= 0:
        raise argparse.ArgumentTypeError(f"must be a positive number: {value!r}")
    return number


def cmd_run(args: argparse.Namespace) -> int:
    return run_window_of(
        Window(
            Path(args.transcript),
            Path(args.out),
            args.project,
            args.since_line,
            args.model or DEFAULT_MODEL,
            args.budget,
            args.claude,
            args.forward,
            args.write,
            args.no_rules,
            args.keep_work,
        )
    )[1]


def cmd_sweep(args: argparse.Namespace) -> int:
    sweep(args.claude)
    return 0


def cmd_ack() -> int:
    return jobs.ack(cs.capture_dir(data_dir()))


def cmd_auto(args: argparse.Namespace) -> int:
    auto(args.trigger, args.claude)
    return 0


def cmd_exclude(args: argparse.Namespace) -> int:
    """Wait for in-flight capture and record an exclusion under the same lock."""
    data = data_dir()
    job = AutoRun("exclude", Path(args.transcript), Path.cwd(), None)
    try:
        if not job.take_lock(cs.LOCK_WAIT_SECONDS):
            print(
                "mem-capture: capture lock timed out; exclusion was not recorded", file=sys.stderr
            )
            return 1
        cs.exclude(data, Path(args.transcript))
    except (OSError, TypeError, ValueError) as exc:
        print(f"mem-capture: could not record exclusion: {exc}", file=sys.stderr)
        return 1
    finally:
        if job.lock is not None:
            locks.release(job.lock)
    print("Automatic capture excluded for this transcript.")
    return 0


def main(argv: list[str] | None = None) -> int:
    protocol.require()
    parser = argparse.ArgumentParser(
        prog="mem-capture", description=(__doc__ or "").splitlines()[0]
    )
    commands = parser.add_subparsers(dest="command", required=True)
    exclude = commands.add_parser(
        "exclude",
        help="permanently exclude a transcript from automatic capture",
        description="Exclude this transcript from future automatic capture, including earlier unread text. "
        "Waits for an in-flight capture to finish before returning. Previously recorded memories remain. "
        "Use the same transcript path as the host hook. Manual runs are unaffected.",
    )
    exclude.add_argument("--transcript", required=True, help="the session transcript path")
    exclude.set_defaults(func=cmd_exclude)
    run = commands.add_parser("run", help="read one transcript and keep the validated candidates")
    run.add_argument("--transcript", required=True, help="the session transcript (JSONL)")
    run.add_argument("--out", required=True, help="the result file (mode 0600)")
    run.add_argument(
        "--project",
        default=None,
        help="project folder whose memories are the claims already recorded "
        "(default: the current directory)",
    )
    run.add_argument(
        "--since-line", type=int, default=0, help="read the transcript after this line"
    )
    run.add_argument(
        "--forward",
        action="store_true",
        help="read a window from --since-line forward, not the newest lines",
    )
    run.add_argument("--model", help=f"model of the session (default {DEFAULT_MODEL})")
    run.add_argument(
        "--budget",
        type=budget_arg,
        default=DEFAULT_BUDGET,
        help=f"USD for the session (default {DEFAULT_BUDGET})",
    )
    run.add_argument(
        "--claude",
        default=os.environ.get("CLAUDE_CODE_EXECPATH")
        or executables.resolve("claude", allow_script=True),
    )
    runners.add_flag(run)
    run.add_argument(
        "--no-rules",
        action="store_true",
        help="leave rules.txt empty (the instruction files are not given)",
    )
    run.add_argument(
        "--write",
        action="store_true",
        help="record the kept candidates in the project's memory (via bin/mem)",
    )
    run.add_argument(
        "--keep-work", action="store_true", help="keep the work folder (it holds session text)"
    )
    run.set_defaults(func=cmd_run)
    auto_cmd = commands.add_parser(
        "auto", help="what a hook starts: read a session from its saved offset, in the background"
    )
    auto_cmd.add_argument("--trigger", required=True, choices=["pre-compact", "session-end"])
    auto_cmd.add_argument(
        "--claude",
        default=os.environ.get("CLAUDE_CODE_EXECPATH")
        or executables.resolve("claude", allow_script=True),
    )
    runners.add_flag(auto_cmd)
    auto_cmd.set_defaults(func=cmd_auto)
    sweep_cmd = commands.add_parser(
        "sweep", help="what the session start launches: read sessions of the folder left open"
    )
    sweep_cmd.add_argument(
        "--claude",
        default=os.environ.get("CLAUDE_CODE_EXECPATH")
        or executables.resolve("claude", allow_script=True),
    )
    runners.add_flag(sweep_cmd)
    sweep_cmd.set_defaults(func=cmd_sweep)
    ack = commands.add_parser(
        "ack", help="clear the failure line left by a failed automatic capture"
    )
    ack.set_defaults(func=lambda _args: cmd_ack())
    args = parser.parse_args(argv)
    if (
        args.command not in {"ack", "exclude"}
        and (refused := codex_pass.refuse_codex("mem-capture", getattr(args, "runner", None)))
        is not None
    ):
        return refused
    return args.func(args)
