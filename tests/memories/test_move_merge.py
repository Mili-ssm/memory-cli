"""A moved source merged with a confirm of the same file on another machine never ends active with `moved_to`."""

import datetime

import yaml
from memory_cli.memories import parse
from memory_cli.memories.merge3 import merge_texts

TODAY = datetime.date(2026, 12, 3)


def doc(**fm):
    meta = {
        "kind": "lesson",
        "claim": "Retries need keys.",
        "observed": 1,
        "status": "active",
        **fm,
    }
    return f"---\n{yaml.safe_dump(meta, sort_keys=False, width=10**6)}---\nBody.\n"


def test_a_moved_source_merged_with_a_confirm_stays_superseded():
    base = doc()
    moved = doc(status="superseded", superseded_by="m:h", moved_to="../m:h", moved_on="2026-12-03")
    confirmed = doc(observed=2, last_observed="2026-12-03")
    for ours, theirs in ((moved, confirmed), (confirmed, moved)):
        out = merge_texts(base, ours, theirs, TODAY, "project")
        if out is None:  # a conflict is an accepted outcome
            continue
        meta = parse._split(out)[0]
        assert meta["status"] == "superseded"
        assert meta["superseded_by"] == "m:h" and meta["moved_to"] == "../m:h"
