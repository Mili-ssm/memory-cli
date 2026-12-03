import datetime

import pytest
import yaml
from memory_cli.memories import parse, write
from memory_cli.memories.merge3 import merge_texts

TODAY = datetime.date(2026, 12, 3)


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


def with_key(key, value):
    return doc(**{key: value})


def fm_of(text):
    return parse._split(text)[0]


def merged(base, ours, theirs):
    out = merge_texts(base, ours, theirs, TODAY)
    assert out is not None
    return fm_of(out), parse._split(out)[1]


def test_observed_adds_both_increments():
    fm, _ = merged(doc(observed=1), doc(observed=2), doc(observed=2))
    assert fm["observed"] == 3


def test_observed_without_base_is_max():
    fm, _ = merged(None, doc(observed=2), doc(observed=5))
    assert fm["observed"] == 5


@pytest.mark.parametrize("key", ["sources", "distinct_from"])
def test_lists_union_keeps_ours_then_theirs(key):
    fm, _ = merged(with_key(key, ["a"]), with_key(key, ["a", "b"]), with_key(key, ["a", "c"]))
    assert fm[key] == ["a", "b", "c"]


def test_list_entry_removed_on_one_side_is_removed():
    fm, _ = merged(doc(sources=["a", "b"]), doc(sources=["a"]), doc(sources=["a", "b", "c"]))
    assert fm["sources"] == ["a", "c"]
    fm, _ = merged(doc(sources=["a", "b"]), doc(sources=["a", "b", "c"]), doc(sources=["b"]))
    assert fm["sources"] == ["b", "c"]


def test_list_without_base_is_union():
    fm, _ = merged(None, doc(sources=["a"]), doc(sources=["b"]))
    assert fm["sources"] == ["a", "b"]


def test_versions_union_sorted_by_date():
    base = doc(versions=["2026-11-02 Old."])
    ours = doc(versions=["2026-11-02 Old.", "2026-11-20 Ours."])
    theirs = doc(versions=["2026-11-02 Old.", "2026-11-10 Theirs."])
    fm, _ = merged(base, ours, theirs)
    assert fm["versions"] == ["2026-11-02 Old.", "2026-11-10 Theirs.", "2026-11-20 Ours."]


def test_log_one_entry_per_session_and_outcome_earlier_day_kept():
    ours = doc(log=["2026-11-05 session a worked"], observed=2)
    theirs = doc(log=["2026-11-03 session a worked", "2026-11-04 session b failed"], observed=2)
    fm, _ = merged(doc(), ours, theirs)
    assert fm["log"] == ["2026-11-03 session a worked", "2026-11-04 session b failed"]


def test_created_is_the_earlier_date():
    fm, _ = merged(None, doc(created="2026-11-05"), doc(created="2026-11-02"))
    assert fm["created"] == "2026-11-02"


@pytest.mark.parametrize(
    "key",
    ["last_observed", "reviewed", "reworded", "reword_failed", "owner_confirmed", "refuted"],
)
def test_later_date_and_present_beats_absent(key):
    base = doc()
    fm, _ = merged(base, doc(**{key: "2026-11-05"}), doc(**{key: "2026-11-09"}))
    assert fm[key] == "2026-11-09"
    fm, _ = merged(base, doc(**{key: "2026-11-05"}), doc(observed=2))
    assert fm[key] == "2026-11-05"


def test_released_is_the_later_date():
    fm, _ = merged(doc(), doc(released="2026-11-01"), doc(released="2026-11-02"))
    assert fm["released"] == "2026-11-02"


def test_valid_until_changed_on_one_side_takes_that_side():
    base = doc(valid_until="2026-12-01")
    fm, _ = merged(base, doc(valid_until="2026-12-20"), doc(valid_until="2026-12-01", observed=2))
    assert fm["valid_until"] == "2026-12-20"


def test_valid_until_cleared_on_one_and_extended_on_the_other_is_absent():
    base = doc(valid_until="2026-12-01")
    fm, _ = merged(base, doc(), doc(valid_until="2026-12-30"))
    assert "valid_until" not in fm


def test_valid_until_changed_on_both_takes_the_later():
    base = doc(valid_until="2026-12-01")
    fm, _ = merged(base, doc(valid_until="2026-12-10"), doc(valid_until="2026-12-30"))
    assert fm["valid_until"] == "2026-12-30"


def test_status_left_active_by_one_side_wins_when_the_other_equals_base():
    base, ours = doc(), doc(status="superseded")
    assert merge_texts(base, ours, base, TODAY) == ours
    assert merge_texts(base, base, ours, TODAY) == ours


def test_status_left_active_with_changes_on_the_other_side_conflicts():
    assert merge_texts(doc(), doc(status="superseded"), doc(sources=["x"]), TODAY) is None


def test_status_changed_on_both_to_different_values_conflicts():
    assert merge_texts(doc(), doc(status="refuted"), doc(status="superseded"), TODAY) is None


def test_status_changed_on_both_to_the_same_value_merges():
    fm, _ = merged(doc(), doc(status="refuted", sources=["a"]), doc(status="refuted"))
    assert fm["status"] == "refuted" and fm["sources"] == ["a"]


def test_other_key_changed_on_one_side_takes_that_side():
    fm, _ = merged(doc(), doc(), doc(topic="retry", observed=1, short="Retry with keys."))
    assert fm["topic"] == "retry" and fm["short"] == "Retry with keys."


def test_claim_reworded_differently_on_both_conflicts():
    assert merge_texts(doc(), doc(claim="A."), doc(claim="B."), TODAY) is None


def test_claim_reworded_equally_on_both_is_taken():
    fm, _ = merged(doc(), doc(claim="A.", observed=2), doc(claim="A."))
    assert fm["claim"] == "A."


def test_without_base_a_key_on_one_side_is_taken_and_a_different_one_conflicts():
    fm, _ = merged(None, doc(topic="a"), doc())
    assert fm["topic"] == "a"
    assert merge_texts(None, doc(topic="a"), doc(topic="b"), TODAY) is None


def test_bodies_that_both_append_keep_both_additions_in_order():
    base = doc(body="Body.\n")
    _, body = merged(base, doc(body="Body.\nOurs note.\n"), doc(body="Body.\nTheirs note.\n"))
    assert body == "Body.\nOurs note.\nTheirs note.\n"


def test_appended_note_without_final_newline_does_not_run_into_the_next():
    base = doc(body="Body.\n")
    _, body = merged(base, doc(body="Body.\nOurs."), doc(body="Body.\nTheirs.\n"))
    assert body == "Body.\nOurs.\nTheirs.\n"


def test_body_rewritten_on_both_conflicts_and_on_one_side_is_taken():
    base = doc(body="Body.\n")
    assert merge_texts(base, doc(body="A.\n"), doc(body="B.\n"), TODAY) is None
    _, body = merged(base, doc(body="A.\n"), doc(observed=2))
    assert body == "A.\n"


def test_unreadable_yaml_on_any_side_conflicts():
    broken = "---\nkind: [lesson\n---\nBody.\n"
    assert merge_texts(doc(), doc(observed=2), broken, TODAY) is None
    assert merge_texts(doc(), broken, doc(observed=2), TODAY) is None
    assert merge_texts(broken, doc(observed=2), doc(observed=3), TODAY) is None
    assert merge_texts(doc(), doc(observed=2), "no front matter\n", TODAY) is None


def test_ours_equal_theirs_returns_ours_byte_for_byte():
    ours = "---\nkind:   lesson\nclaim: x\n---\nodd   spacing\n"
    assert merge_texts(None, ours, ours, TODAY) == ours
    assert merge_texts(ours, ours, ours, TODAY) == ours


def test_union_that_establishes_a_transcript_record_clears_valid_until():
    base = doc(origin="transcript", weight="medium", sources=[], valid_until="2026-12-20")
    ours = doc(
        origin="transcript", weight="medium", sources=["session a"], valid_until="2026-12-20"
    )
    theirs = doc(
        origin="transcript", weight="medium", sources=["session b"], valid_until="2026-12-20"
    )
    fm, _ = merged(base, ours, theirs)
    assert fm["sources"] == ["session a", "session b"] and "valid_until" not in fm


def test_a_record_the_union_does_not_establish_keeps_its_end_date():
    base = doc(origin="transcript", weight="medium", valid_until="2026-12-20")
    ours = doc(
        origin="transcript", weight="medium", sources=["session a"], valid_until="2026-12-20"
    )
    theirs = doc(origin="transcript", weight="medium", valid_until="2026-12-20", observed=2)
    fm, _ = merged(base, ours, theirs)
    assert fm["valid_until"] == "2026-12-20"


def test_result_parses_keeps_unknown_keys_after_known_and_matches_the_writer(tmp_path):
    base = doc(sources=["a"], flavor="x")
    ours = doc(sources=["a", "b"], flavor="x", note_id=7)
    theirs = doc(sources=["a", "c"], flavor="x", observed=2, created="2026-11-02")
    out = merge_texts(base, ours, theirs, TODAY)
    assert out is not None
    meta, _ = parse._split(out)
    assert meta["flavor"] == "x" and meta["note_id"] == 7
    keys = list(meta)
    assert keys.index("flavor") > keys.index("sources")
    path = tmp_path / "m.md"
    path.write_text(out, encoding="utf-8")
    memory = parse._parse(path, "project")
    assert memory.error is None and memory.sources == ["a", "b", "c"] and memory.observed == 2
    # a local write of the merged record leaves the text as it is
    write.update(memory, TODAY)
    assert path.read_text(encoding="utf-8") == out
