"""A moved source merged with a confirm of the same file on another machine never ends active with `moved_to`."""

import datetime

import pytest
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


MOVED = doc(status="superseded", superseded_by="m:h", moved_to="../m:h", moved_on="2026-12-03")


def assert_stays_moved(out):
    meta = parse._split(out)[0]
    assert meta["status"] == "superseded"
    assert meta["superseded_by"] == "m:h" and meta["moved_to"] == "../m:h"


@pytest.mark.parametrize(
    "change", [doc(observed=2, last_observed="2026-12-03"), doc().replace("Body.", "New.")]
)
def test_a_move_against_a_change_of_the_same_file_is_a_conflict_in_both_orders(change):
    """No realistic pair merges cleanly: the move and a confirm (or an edit) both touch the status family or the
    body, so the merge declines (None) and the files stay for the owner, never an active record with `moved_to`."""
    for ours, theirs in ((MOVED, change), (change, MOVED)):
        assert merge_texts(doc(), ours, theirs, TODAY, "project") is None


@pytest.mark.parametrize("theirs", [MOVED, doc()])
def test_the_same_move_on_both_sides_or_one_side_alone_merges_and_stays_moved(theirs):
    for ours, other in ((MOVED, theirs), (theirs, MOVED)):
        out = merge_texts(doc(), ours, other, TODAY, "project")
        assert out is not None
        assert_stays_moved(out)
