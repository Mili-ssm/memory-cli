"""The manual mark `valid_until_set`: the parser, the standing rule and the merge driver (D6, D8)."""

import dataclasses
import datetime
from pathlib import Path

import pytest
import yaml
from memory_cli.memories import parse, records
from memory_cli.memories.merge3 import merge_texts
from memory_cli.memories.model import Memory

TODAY = datetime.date(2026, 12, 3)
MANUAL = "manual"


def doc(body="Body.\n", **fm):
    meta = {
        "kind": "lesson",
        "claim": "Retries need keys.",
        "observed": 1,
        "status": "active",
        **fm,
    }
    head = yaml.safe_dump(meta, sort_keys=False, allow_unicode=True, width=10**6)
    return f"---\n{head}---\n{body}"


def merged(base, ours, theirs, scope="project"):
    out = merge_texts(base, ours, theirs, TODAY, scope)
    assert out is not None
    return parse._split(out)[0]


def transcript(**extra):
    return doc(origin="transcript", weight="medium", **extra)


def test_an_unknown_mark_value_is_reported_by_the_parser(tmp_path):
    path = tmp_path / "m.md"
    path.write_text(doc(valid_until="2027-01-01", valid_until_set="auto"), encoding="utf-8")
    m = parse._parse(path, "project")
    assert m.error is not None and "valid_until_set" in m.error


def test_the_mark_reads_without_a_date(tmp_path):
    path = tmp_path / "m.md"
    path.write_text(doc(valid_until_set=MANUAL), encoding="utf-8")
    m = parse._parse(path, "project")
    assert m.error is None and m.valid_until is None and m.valid_until_set == MANUAL


def _record():
    return Memory(
        "project",
        Path("m.md"),
        "m",
        "lesson",
        "c",
        None,
        1,
        "active",
        None,
        None,
        ["session a", "session b"],
        "",
        None,
        origin="transcript",
        weight="medium",
    )


def test_standing_leaves_a_marked_date_alone_established_or_not():
    base = _record()
    marked = dataclasses.replace(base, valid_until=TODAY, valid_until_set=MANUAL)
    assert records.standing(marked) == "established"
    assert "valid_until" not in records.standing_changes(None, marked, TODAY)
    unconfirmed = dataclasses.replace(marked, sources=["session a"])
    assert records.standing(unconfirmed) == "unconfirmed"
    assert "valid_until" not in records.standing_changes(None, unconfirmed, TODAY)
    assert records.standing_changes(None, base, TODAY)["valid_until"] is None


def test_a_manual_date_beats_a_renewal_on_the_other_side():
    base = doc(valid_until="2026-12-10")
    ours = doc(valid_until="2027-03-01", valid_until_set=MANUAL)
    theirs = doc(valid_until="2027-01-15", observed=2)
    for fm in (merged(base, ours, theirs), merged(base, theirs, ours)):
        assert fm["valid_until"] == "2027-03-01" and fm["valid_until_set"] == MANUAL


def test_no_date_chosen_by_hand_survives_a_renewal_on_the_other_side():
    base = doc(valid_until="2026-12-10")
    ours = doc(valid_until_set=MANUAL)
    theirs = doc(valid_until="2027-01-15", observed=2)
    for fm in (merged(base, ours, theirs), merged(base, theirs, ours)):
        assert "valid_until" not in fm and fm["valid_until_set"] == MANUAL


def test_both_marked_the_cleared_one_wins_else_the_later():
    base = doc(valid_until="2026-12-10", valid_until_set=MANUAL)
    cleared = doc(valid_until_set=MANUAL)
    later = doc(valid_until="2027-02-01", valid_until_set=MANUAL)
    earlier = doc(valid_until="2027-01-01", valid_until_set=MANUAL)
    fm = merged(base, cleared, later)
    assert "valid_until" not in fm and fm["valid_until_set"] == MANUAL
    fm = merged(base, earlier, later)
    assert fm["valid_until"] == "2027-02-01" and fm["valid_until_set"] == MANUAL


def test_a_side_that_removed_the_mark_beats_one_that_only_observed():
    base = doc(valid_until="2026-12-10", valid_until_set=MANUAL)
    ours = doc(valid_until="2027-03-01")  # --for default
    theirs = doc(valid_until="2026-12-10", valid_until_set=MANUAL, observed=2)
    fm = merged(base, ours, theirs)
    assert "valid_until_set" not in fm and fm["valid_until"] == "2027-03-01"


def test_a_mark_added_on_a_date_equal_to_the_base_is_a_change_of_the_pair():
    base = doc()  # no date, no mark
    ours = doc(valid_until="2027-01-15", valid_until_set=MANUAL)
    theirs = doc(valid_until_set=MANUAL)
    for fm in (merged(base, ours, theirs), merged(base, theirs, ours)):
        assert "valid_until" not in fm and fm["valid_until_set"] == MANUAL


def test_both_marked_with_one_date_equal_to_the_base_takes_the_later():
    base = doc(valid_until="2027-01-01")
    ours = doc(valid_until="2026-12-10", valid_until_set=MANUAL)
    theirs = doc(valid_until="2027-01-01", valid_until_set=MANUAL)
    for fm in (merged(base, ours, theirs), merged(base, theirs, ours)):
        assert fm["valid_until"] == "2027-01-01" and fm["valid_until_set"] == MANUAL


def test_only_the_mark_added_survives_an_observation_on_the_other_side():
    base = doc()
    ours = doc(valid_until_set=MANUAL)  # --for none
    theirs = doc(observed=2)
    for fm in (merged(base, ours, theirs), merged(base, theirs, ours)):
        assert "valid_until" not in fm and fm["valid_until_set"] == MANUAL
        assert fm["observed"] == 2


def test_one_side_shortening_a_manual_date_wins_over_an_untouched_side():
    base = doc(valid_until="2027-01-01", valid_until_set=MANUAL)
    ours = doc(valid_until="2026-12-10", valid_until_set=MANUAL)
    for fm in (merged(base, ours, base), merged(base, base, ours)):
        assert fm["valid_until"] == "2026-12-10" and fm["valid_until_set"] == MANUAL


def test_neither_marked_keeps_the_existing_rule():
    base = doc(valid_until="2026-12-01")
    fm = merged(base, doc(valid_until="2026-12-10"), doc(valid_until="2026-12-30"))
    assert fm["valid_until"] == "2026-12-30" and "valid_until_set" not in fm


def test_an_unknown_mark_value_on_a_side_is_a_conflict():
    base = doc()
    assert merge_texts(base, doc(valid_until_set="auto"), doc(observed=2), TODAY) is None


@pytest.mark.parametrize("marked", [True, False])
def test_an_established_union_keeps_a_marked_date_and_loses_an_unmarked_one(marked):
    mark = {"valid_until_set": MANUAL} if marked else {}
    base = transcript(sources=[], valid_until="2026-12-20", **mark)
    ours = transcript(sources=["session a"], valid_until="2026-12-20", **mark)
    theirs = transcript(sources=["session b"], valid_until="2026-12-20", **mark)
    fm = merged(base, ours, theirs)
    assert fm["sources"] == ["session a", "session b"]
    assert ("valid_until" in fm) is marked
