#!/usr/bin/env python3
"""The ratchet gate: a test that passes on the base branch in `MEM_IMPL=rust-only` mode must keep passing.

`python3 scripts/ratchet.py --baseline PASSING.txt... --junit OUT.xml... [--flaky tests/ratchet-flaky.txt]
[--regressions-out IDS.txt] [--no-fail]`

- baseline: the passing node ids of the base branch (`scripts/port_coverage.py --passing`), one file per shard of one
  OS; several files are unioned. No file, or only empty ones, means there is no baseline: the gate passes with a notice.
- junit: this run's `--junitxml` files (this shard; the rerun of the regressions too, a test passes when any file says so).
- regression = (baseline ∩ ids this run collected) - passed - flaky; a skipped test is not passed, so a test green on
  the base that is skipped here is one. A baseline id this run did not collect (another shard, a renamed or deleted
  test) is not one, except in one case: a *collection error* in any junit (a module that no longer imports, so its
  tests are no longer collected) fails the gate on its own (exit 1, the module named). The summary also lists baseline
  ids missing from a test file this run did collect (renamed or removed tests, or a silently lost parametrization):
  reported, not failed. Newly green = passed here, not in the baseline.
- flaky: a text file, one node id per line; `# reason` allowed (a whole-line comment, or after the id behind two spaces).
Exit 1 with the regression ids when there are any (`--no-fail`: exit 0 despite regressions, never despite collection
errors, for the step that only collects them for one rerun). The summary goes to `$GITHUB_STEP_SUMMARY` when set, else stdout. Standard library only."""

import argparse
import os
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

import port_coverage

LIST_LIMIT = 50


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


def collection_errors(xml_text: str) -> list[str]:
    """Names of the modules pytest could not collect: it records each as a `<testcase classname="">` holding an
    `<error message="collection failure">`."""
    root = ET.fromstring(xml_text)
    return sorted(
        case.get("name", "?")
        for case in root.iter("testcase")
        if not case.get("classname")
        and any(
            e.get("message", "").startswith("collection failure") for e in case.findall("error")
        )
    )


def lost_from_collected_files(baseline: set[str], collected: set[str]) -> list[str]:
    """Baseline ids not collected although their test file was (shards split by file, so the rest of the file ran
    here): a renamed or removed test, or a parametrization that vanished."""
    files = {n.split("::")[0] for n in collected}
    return sorted(n for n in baseline - collected if n.split("::")[0] in files)


def summary(
    baseline: set[str],
    cases: list[port_coverage.Case],
    regressed: list[str],
    flaky: set[str],
    broken: list[str],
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
    if broken:
        lines += [
            "",
            "Collection errors (the module no longer imports, so its tests did not run):",
            *(f"- `{n}`" for n in broken),
        ]
    lost = lost_from_collected_files(baseline, collected)
    if lost:
        lines += [
            "",
            f"{len(lost)} baseline ids missing from test files that did run (renamed, removed or lost parameters):",
            *(f"- `{n}`" for n in lost[:LIST_LIMIT]),
        ]
        if len(lost) > LIST_LIMIT:
            lines.append(f"- ... and {len(lost) - LIST_LIMIT} more")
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

    texts = [path.read_text(encoding="utf-8") for path in args.junit]
    runs = [port_coverage.parse(text) for text in texts]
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

    broken = sorted({name for text in texts for name in collection_errors(text)})
    text = summary(baseline, cases, regressed, flaky, broken)
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as out:
            out.write(text)
    sys.stdout.write(text)
    if args.regressions_out:
        args.regressions_out.write_text("".join(f"{n}\n" for n in regressed), encoding="utf-8")
    return 1 if broken or (regressed and not args.no_fail) else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
