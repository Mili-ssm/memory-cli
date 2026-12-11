#!/usr/bin/env python3
"""Reports how much of the suite the Rust binary answers alone (`MEM_IMPL=rust-only`, `tests/support/process_mode.py`).

Run the suite with `--junitxml=OUT.xml`, then `python3 scripts/port_coverage.py OUT.xml [--passing PASSING.txt]`.
Prints the totals and the failures grouped by the `mem` command they invoked (the first call in the failure text;
else the test file), largest group first. `--passing` writes the sorted node ids of the passing tests,
one per line: the list a ratchet gate compares between runs (a test on it must keep passing).
Standard library only."""

import argparse
import re
import sys
import xml.etree.ElementTree as ET
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

# The argv of the run a failure shows: `mem.main(['init', ...])` as pytest prints a call, or `args=['init', ...]` in a
# `CompletedProcess` repr. The first one is the call the test stopped at.
COMMAND = re.compile(r"""(?:main\(|args=)\[\s*['"]([a-z][a-z0-9-]*)['"]""")


@dataclass(frozen=True)
class Case:
    node_id: str
    outcome: str  # passed | failed | skipped
    text: str  # failure message and traceback, empty otherwise


def node_id(classname: str, name: str) -> str:
    """The pytest node id of a junit case: dotted `classname` back to `path::Class::`, then the name."""
    parts = classname.split(".")
    split = next((i for i, p in enumerate(parts) if p.startswith("Test")), len(parts))
    path = "/".join(parts[:split]) + ".py"
    return "::".join([path, *parts[split:], name])


def parse(xml_text: str) -> list[Case]:
    cases = []
    for case in ET.fromstring(xml_text).iter("testcase"):
        failure = case.find("failure")
        error = case.find("error")
        bad = failure if failure is not None else error
        outcome = (
            "failed"
            if bad is not None
            else "skipped"
            if case.find("skipped") is not None
            else "passed"
        )
        text = "" if bad is None else (bad.get("message") or "") + "\n" + (bad.text or "")
        cases.append(Case(node_id(case.get("classname", ""), case.get("name", "")), outcome, text))
    return cases


def group_of(case: Case) -> str:
    """The `mem` command a failed test ran when its text shows one, else the test file."""
    if found := COMMAND.search(case.text):
        return f"mem {found[1]}"
    return case.node_id.split("::")[0]


def report(cases: list[Case]) -> str:
    counts = Counter(c.outcome for c in cases)
    total = len(cases)
    ran = counts["passed"] + counts["failed"]
    percent = 100 * counts["passed"] / ran if ran else 0.0
    lines = [
        f"total {total}  passed {counts['passed']}  failed {counts['failed']}  skipped {counts['skipped']}",
        f"passed {percent:.1f}% of the {ran} that ran",
        "",
        "failures by command (else test file):",
    ]
    groups = Counter(group_of(c) for c in cases if c.outcome == "failed")
    ranked = sorted(groups.items(), key=lambda item: (-item[1], item[0]))
    lines += [f"{count:6d}  {name}" for name, count in ranked]
    return "\n".join(lines) + "\n"


def passing(cases: list[Case]) -> list[str]:
    return sorted(c.node_id for c in cases if c.outcome == "passed")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Report how much of the suite the Rust binary answers alone."
    )
    parser.add_argument("junit", type=Path, help="the pytest --junitxml file")
    parser.add_argument("--passing", type=Path, help="write the sorted passing node ids here")
    args = parser.parse_args(argv)
    cases = parse(args.junit.read_text(encoding="utf-8"))
    sys.stdout.write(report(cases))
    if args.passing:
        args.passing.write_text("".join(f"{n}\n" for n in passing(cases)), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
