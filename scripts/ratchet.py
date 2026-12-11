#!/usr/bin/env python3
"""The ratchet gate: a test that passes on the base branch in `MEM_IMPL=rust-only` mode must keep passing.

`python3 scripts/ratchet.py --baseline PASSING.txt... --junit OUT.xml... [--flaky tests/ratchet-flaky.txt]
[--regressions-out IDS.txt] [--no-fail]`

- baseline: the passing node ids of the base branch (`scripts/port_coverage.py --passing`), one file per shard of one
  OS; several files are unioned. No file, or only empty ones, means there is no baseline: the gate passes with a notice.
- junit: this run's `--junitxml` files (this shard; the rerun of the regressions too, a test passes when any file says so).
- regression = (baseline ∩ ids this run collected) - passed - flaky. A baseline id this run did not collect (another
  shard, a renamed or deleted test) is not one. Newly green = passed here, not in the baseline.
- flaky: a text file, one node id per line; `# reason` allowed (a whole-line comment, or after the id behind two spaces).
Exit 1 with the regression ids when there are any (`--no-fail`: exit 0, for the step that only collects them for one
rerun). The summary goes to `$GITHUB_STEP_SUMMARY` when set, else stdout. Standard library only."""

import argparse
import os
import sys
from pathlib import Path

import port_coverage


def read_baseline(path: Path) -> set[str]:
    """Node ids of a `port_coverage --passing` file: one per line, verbatim (an id may hold spaces and `#`)."""
    return {line for line in path.read_text(encoding="utf-8").splitlines() if line}


def read_flaky(path: Path) -> set[str]:
    """Node ids of the flaky list: one per line; a whole-line `# comment`, or a trailing `  # reason` (two spaces
    before the `#`, so an id that holds ` #` survives), is dropped."""
    ids = set()
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("  #", 1)[0].strip()
        if line and not line.startswith("#"):
            ids.add(line)
    return ids


def merge(runs: list[port_coverage.Run]) -> dict[str, port_coverage.Case]:
    """Case per node id. Inside a file the last report wins, as in `port_coverage` (a teardown error after a pass
    fails the test); across files a pass wins, so the rerun of a regression can overturn its failure."""
    merged: dict[str, port_coverage.Case] = {}
    for run in runs:
        own = {c.node_id: c for c in run.cases}
        for node, case in own.items():
            if case.outcome == "passed" or merged.get(node, case).outcome != "passed":
                merged[node] = case
    return merged


def regressions(
    baseline: set[str], collected: set[str], passed: set[str], flaky: set[str]
) -> list[str]:
    return sorted((baseline & collected) - passed - flaky)


def summary(
    baseline: set[str], cases: list[port_coverage.Case], regressed: list[str], flaky: set[str]
) -> str:
    passed = {c.node_id for c in cases if c.outcome == "passed"}
    collected = {c.node_id for c in cases}
    newly = len(passed - baseline)
    absent = len(baseline - collected)
    headline = port_coverage.report(cases).splitlines()[0]
    lines = [
        f"### Ratchet: +{newly} newly green, {len(regressed)} regressions",
        "",
        headline,
        (
            f"{len(baseline)} baseline ids; {absent} not collected by this run (other shards, renamed or deleted"
            f" tests); {len(baseline & collected & flaky - passed)} failing flaky ids excused"
        ),
    ]
    if regressed:
        lines += [
            "",
            "Regressions (passed on the base branch, not here):",
            *(f"- `{n}`" for n in regressed),
        ]
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:  # ruff: ignore[complex-structure]
    parser = argparse.ArgumentParser(
        description="Fail when a test green on the base branch is not green here."
    )
    parser.add_argument(
        "--baseline", type=Path, nargs="*", default=[], help="passing-id files of the base branch"
    )
    parser.add_argument(
        "--junit", type=Path, nargs="+", required=True, help="this run's --junitxml files"
    )
    parser.add_argument("--flaky", type=Path, help="known-flaky node ids, one per line")
    parser.add_argument(
        "--regressions-out", type=Path, help="write the regression ids here, one per line"
    )
    parser.add_argument("--no-fail", action="store_true", help="exit 0 even with regressions")
    args = parser.parse_args(argv)

    baseline: set[str] = set()
    for path in args.baseline:
        if path.is_file():
            baseline |= read_baseline(path)
    if not baseline:
        sys.stdout.write(
            "::notice::No ratchet baseline yet (no passing ids from the base branch): nothing to compare\n"
        )
        if args.regressions_out:
            args.regressions_out.write_text("", encoding="utf-8")
        return 0

    runs = [port_coverage.parse(path.read_text(encoding="utf-8")) for path in args.junit]
    for path, run in zip(args.junit, runs, strict=True):
        if run.mode != "rust-only":
            sys.stderr.write(
                f"error: {path} was recorded with MEM_IMPL={run.mode or '(unrecorded)'}, not rust-only\n"
            )
            return 2
    merged = merge(runs)
    cases = list(merged.values())
    flaky = read_flaky(args.flaky) if args.flaky and args.flaky.is_file() else set()
    passed = {c.node_id for c in cases if c.outcome == "passed"}
    regressed = regressions(baseline, set(merged), passed, flaky)

    text = summary(baseline, cases, regressed, flaky)
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as out:
            out.write(text)
    sys.stdout.write(text)
    if args.regressions_out:
        args.regressions_out.write_text("".join(f"{n}\n" for n in regressed), encoding="utf-8")
    return 1 if regressed and not args.no_fail else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
