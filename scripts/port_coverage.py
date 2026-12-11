#!/usr/bin/env python3
"""Reports how much of the suite the Rust binary answers alone (`MEM_IMPL=rust-only`, `tests/support/process_mode.py`).

Run the suite with `--junitxml=OUT.xml` (one file per CI shard), then
`python3 scripts/port_coverage.py OUT.xml... [--passing PASSING.txt]`. The harness (`tests/conftest.py`) writes the mode
and the shard once per report and, per test, how many Rust binaries and Python `mem-*` entries it started through
`process_mode`. Prints the whole-suite totals, then the headline: of the tests that started the Rust binary at least
once, the share that passed (a test that never started it proves nothing about the port). Failures are grouped by the
`mem` command they invoked (the first call in the failure text; else the test file), largest group first, and also
by the kind of hand-over the test saw (`mem: hand-over (KIND)` on stderr, recorded as `handover_kinds`): a failed
test counts once, under `unported` if it saw one, else `unclassified`, else `byte-exact`, else `none`. A report whose
mode is not `rust-only` is refused, and a shard set that is not complete is warned about. `--passing` writes the sorted
node ids of the passing tests, one per line: the list a ratchet gate compares between runs (a test on it must keep
passing). Standard library only."""

import argparse
import json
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
    rust_starts: int = 0  # Rust binaries the test started through `process_mode`
    python_starts: int = 0  # Python `mem-*` entries it started
    handovers: frozenset[str] = (
        frozenset()
    )  # kinds of hand-over the binary reported (no `mem-py` laid out)


@dataclass(frozen=True)
class Run:
    cases: list[Case]
    mode: str | None  # `MEM_IMPL` of the run, None when the report does not say
    shard: str | None  # "k/N"


def node_id(classname: str, name: str) -> str:
    """The pytest node id of a junit case: dotted `classname` back to `path::Class::name`. The module is the part
    that names a test file (`test_*` or `*_test`); the parts after it are classes, whatever they are called."""
    parts = classname.split(".")
    split = next(
        (i for i, p in enumerate(parts) if p.startswith("test_") or p.endswith("_test")),
        len(parts) - 1,
    )
    path = "/".join(parts[: split + 1]) + ".py"
    return "::".join([path, *parts[split + 1 :], name])


def _properties(element: ET.Element) -> dict[str, str]:
    """Name -> value of an element's `<properties>`; the harness may repeat one (each phase report copies them)."""
    return {p.get("name", ""): p.get("value", "") for p in element.findall("properties/property")}


def parse(xml_text: str) -> Run:
    root = ET.fromstring(xml_text)
    suite_properties: dict[str, str] = {}
    for suite in [root, *root.iter("testsuite")]:
        suite_properties.update(_properties(suite))
    cases = []
    for case in root.iter("testcase"):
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
        own = _properties(case)
        cases.append(
            Case(
                node_id(case.get("classname", ""), case.get("name", "")),
                outcome,
                text,
                int(own.get("rust_starts", 0)),
                int(own.get("python_starts", 0)),
                frozenset(k for k in own.get("handover_kinds", "").split(",") if k),
            )
        )
    return Run(cases, suite_properties.get("mem_impl"), suite_properties.get("shard"))


def group_of(case: Case) -> str:
    """The `mem` command a failed test ran when its text shows one, else the test file."""
    if found := COMMAND.search(case.text):
        return f"mem {found[1]}"
    return case.node_id.split("::")[0]


# Most telling first: a test that hit an unported behavior is a functional gap whatever else it saw.
KIND_ORDER = ("unported", "unclassified", "byte-exact")
NO_KIND = "none"


def kind_of(case: Case) -> str:
    """The hand-over kind a test counts under (`NO_KIND` when it saw no hand-over line)."""
    return next((k for k in KIND_ORDER if k in case.handovers), NO_KIND)


def percent(part: int, whole: int) -> float:
    return 100 * part / whole if whole else 0.0


def failure_groups(cases: list[Case]) -> Counter[str]:
    return Counter(group_of(c) for c in cases if c.outcome == "failed")


def failure_kinds(cases: list[Case]) -> dict[str, int]:
    """Failed tests by hand-over kind, every kind present (zero when none)."""
    counts = Counter(kind_of(c) for c in cases if c.outcome == "failed")
    return {kind: counts[kind] for kind in (*KIND_ORDER, NO_KIND)}


def summary(cases: list[Case], warning: str | None) -> dict[str, object]:
    """The headline figures as data: Rust-started tests, how many passed, and the failures by group."""
    native = [c for c in cases if c.rust_starts and c.outcome != "skipped"]
    passed = sum(c.outcome == "passed" for c in native)
    return {
        "native": len(native),
        "passed": passed,
        "percent": round(percent(passed, len(native)), 2),
        "complete": warning is None,
        "warning": warning,
        "failures": dict(sorted(failure_groups(cases).items())),
        "handover_kinds": failure_kinds(cases),
    }


def report(cases: list[Case]) -> str:
    counts = Counter(c.outcome for c in cases)
    ran = counts["passed"] + counts["failed"]
    native = [c for c in cases if c.rust_starts and c.outcome != "skipped"]
    native_passed = sum(c.outcome == "passed" for c in native)
    behind = sum(1 for c in native if c.python_starts)
    headline = (
        f"HEADLINE: {percent(native_passed, len(native)):.1f}% of the {len(native)} tests that started the Rust binary"
        f" passed ({native_passed} passed, {len(native) - native_passed} failed;"
        f" {behind} of them also started a Python mem-* entry)"
    )
    lines = [
        headline,
        "",
        "whole suite:",
        f"total {len(cases)}  passed {counts['passed']}  failed {counts['failed']}  skipped {counts['skipped']}",
        f"passed {percent(counts['passed'], ran):.1f}% of the {ran} that ran, whether or not they started the binary",
        "",
        "failures by hand-over kind:",
        *[f"{count:6d}  {kind}" for kind, count in failure_kinds(cases).items()],
        "",
        "failures by command (else test file):",
    ]
    groups = failure_groups(cases)
    ranked = sorted(groups.items(), key=lambda item: (-item[1], item[0]))
    lines += [f"{count:6d}  {name}" for name, count in ranked]
    return "\n".join(lines) + "\n"


def shard_warning(shards: list[str | None]) -> str | None:
    """None when the reports are exactly shards 1..N of one N, else what is wrong."""
    parsed = []
    for shard in shards:
        k, _, n = (shard or "").partition("/")
        if not (k.isdigit() and n.isdigit()):
            return f"a report names no shard ({shard!r})"
        parsed.append((int(k), int(n)))
    totals = {n for _, n in parsed}
    if len(totals) != 1:
        return f"the reports disagree on the shard count: {sorted(totals)}"
    total = totals.pop()
    missing = sorted(set(range(1, total + 1)) - {k for k, _ in parsed})
    if missing or len(parsed) != total:
        return f"the shard set is incomplete: have {sorted(k for k, _ in parsed)} of {total}"
    return None


def passing(cases: list[Case]) -> list[str]:
    return sorted(c.node_id for c in cases if c.outcome == "passed")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Report how much of the suite the Rust binary answers alone."
    )
    parser.add_argument("junit", type=Path, nargs="+", help="the pytest --junitxml files (shards)")
    parser.add_argument("--passing", type=Path, help="write the sorted passing node ids here")
    parser.add_argument(
        "--json", type=Path, help="write the machine summary of the merged reports here"
    )
    args = parser.parse_args(argv)
    runs = [parse(path.read_text(encoding="utf-8")) for path in args.junit]
    for path, run in zip(args.junit, runs, strict=True):
        if run.mode != "rust-only":
            sys.stderr.write(
                f"error: {path} was recorded with MEM_IMPL={run.mode or '(unrecorded)'}, not rust-only\n"
            )
            return 2
    warning = shard_warning([run.shard for run in runs])
    if warning:
        sys.stderr.write(f"warning: {warning}\n")
    merged = {c.node_id: c for run in runs for c in run.cases}
    cases = list(merged.values())
    sys.stdout.write(report(cases))
    if args.json:
        args.json.write_text(json.dumps(summary(cases, warning), indent=2) + "\n", encoding="utf-8")
    if args.passing:
        args.passing.write_text("".join(f"{n}\n" for n in passing(cases)), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
