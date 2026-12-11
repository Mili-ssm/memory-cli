#!/usr/bin/env python3
"""Renders the Rust-port coverage of a CI run as markdown: one row per OS and the largest failure groups.

`python3 scripts/port_summary.py --current Linux.json macOS.json ... [--base DIR_OR_JSON...]`, where each JSON is the
`scripts/port_coverage.py --json` summary of one OS and the OS is the file's stem. With `--base` (the same file names
from the base branch's run) the table adds the change in percentage points. An OS listed in `--expect` with no current
file is a row with a note, never an error: the ratchet guards regressions, this only informs. Standard library
only."""

import argparse
import json
import sys
from pathlib import Path

TOP_GROUPS = 15
DEFAULT_OSES = ["Linux", "macOS", "Windows"]


def load(paths: list[Path]) -> dict[str, dict]:
    """OS (file stem) -> summary; a directory contributes its `*.json` files."""
    files = [f for p in paths for f in (sorted(p.glob("*.json")) if p.is_dir() else [p])]
    return {f.stem: json.loads(f.read_text(encoding="utf-8")) for f in files}


def row(name: str, now: dict | None, before: dict | None) -> str:
    """One OS's table row. A partial shard set measures only part of the suite: its counts show, its % and change
    would mislead; a change against a partial base would too."""
    if now is None:
        return (
            f"| {name} | n/a | n/a | n/a | n/a | no summary (its ratchet shards did not upload, or merging"
            " them failed: see the Summarize step) |"
        )
    whole = now["complete"]
    share = f"{now['percent']:.1f}" if whole else "n/a"
    comparable = whole and before is not None and before["complete"]
    delta = f"{now['percent'] - before['percent']:+.1f}" if comparable and before else "n/a"
    note = "" if whole else now.get("warning") or "incomplete shard set"
    if whole and before is not None and not before["complete"]:
        note = "the base run's shard set is incomplete"
    return f"| {name} | {now['native']} | {now['passed']} | {share} | {delta} | {note} |"


def kind_table(current: dict[str, dict], present: list[str]) -> list[str]:
    """Failed tests by the kind of hand-over they saw; empty when no summary records kinds (an older run)."""
    kinds = [current[n].get("handover_kinds") for n in present]
    if not any(kinds):
        return []
    names = list(dict.fromkeys(k for found in kinds if found for k in found))
    lines = [
        "",
        "Failed tests by hand-over kind (unported = a behavior not ported):",
        "",
        "| kind | " + " | ".join(present) + " |",
        "|---|" + "---:|" * len(present),
    ]
    for kind in names:
        counts = " | ".join(str((found or {}).get(kind, 0)) for found in kinds)
        lines.append(f"| {kind} | {counts} |")
    return lines


def render(current: dict[str, dict], base: dict[str, dict], expect: list[str]) -> str:
    oses = list(dict.fromkeys([*expect, *sorted(current)]))
    lines = [
        "| OS | Rust-started tests | passed | % | Δ % vs base | note |",
        "|---|---:|---:|---:|---:|---|",
    ]
    lines += [row(name, current.get(name), base.get(name)) for name in oses]
    present = [n for n in oses if n in current]
    totals: dict[str, int] = {}
    for name in present:
        for group, count in current[name]["failures"].items():
            totals[group] = totals.get(group, 0) + count
    ranked = sorted(totals, key=lambda g: (-totals[g], g))[:TOP_GROUPS]
    lines += [
        "",
        f"Largest gaps (failed tests by `mem` command, else test file; top {TOP_GROUPS}):",
        "",
    ]
    lines.append("| group | " + " | ".join(present) + " |")
    lines.append("|---|" + "---:|" * len(present))
    for group in ranked:
        counts = " | ".join(str(current[n]["failures"].get(group, 0)) for n in present)
        lines.append(f"| {group} | {counts} |")
    lines += kind_table(current, present)
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Render the port coverage summaries as markdown.")
    parser.add_argument(
        "--current", type=Path, nargs="*", default=[], help="per-OS summary JSONs or directories"
    )
    parser.add_argument(
        "--base", type=Path, nargs="*", default=[], help="the base branch's summaries"
    )
    parser.add_argument(
        "--expect",
        nargs="*",
        default=DEFAULT_OSES,
        help="OS names that get a row even when missing",
    )
    args = parser.parse_args(argv)
    sys.stdout.write(render(load(args.current), load(args.base), args.expect))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
