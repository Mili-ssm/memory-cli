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


def render(current: dict[str, dict], base: dict[str, dict], expect: list[str]) -> str:
    oses = list(dict.fromkeys([*expect, *sorted(current)]))
    lines = [
        "| OS | Rust-started tests | passed | % | Δ % vs base | note |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for name in oses:
        now = current.get(name)
        if now is None:
            lines.append(
                f"| {name} | n/a | n/a | n/a | n/a | no report (its ratchet shards did not upload) |"
            )
            continue
        before = base.get(name)
        delta = f"{now['percent'] - before['percent']:+.1f}" if before else "n/a"
        note = "" if now["complete"] else now.get("warning") or "incomplete shard set"
        lines.append(
            f"| {name} | {now['native']} | {now['passed']} | {now['percent']:.1f} | {delta} | {note} |"
        )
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
