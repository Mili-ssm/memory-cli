import datetime
from pathlib import Path

import pytest
from memory_cli.memories import lifetimes, model, stages
from memory_cli.memories.matching import match_memories, tokenize

TODAY = datetime.date(2026, 12, 3)
DAY = datetime.timedelta(days=1)
BUILTIN = lifetimes.Lifetimes.builtin()  # forget_after 60


def memory(handle="a", claim="Alpha beta gamma", **fields):
    base = {
        "scope": "project",
        "path": Path(f"{handle}.md"),
        "handle": handle,
        "kind": "lesson",
        "claim": claim,
        "created": TODAY - 100 * DAY,
        "observed": 1,
        "status": "active",
        "context": None,
        "valid_until": None,
        "sources": [],
        "body": "",
        "error": None,
    }
    return model.Memory(**{**base, **fields})


def settings(forget_after):
    return lifetimes.Lifetimes({**BUILTIN.days, "forget_after": forget_after}, BUILTIN.sources)


@pytest.mark.parametrize(
    ("ended_days_ago", "expected"),
    [
        (None, "live"),
        (-5, "live"),
        (0, "live"),  # a date equal to today is live
        (1, "cold"),
        (60, "cold"),  # day forget_after is still cold
        (61, "forgotten"),
        (400, "forgotten"),
    ],
)
def test_stage_of_an_active_memory_by_its_end_date(ended_days_ago, expected):
    until = None if ended_days_ago is None else TODAY - ended_days_ago * DAY
    assert stages.stage(memory(valid_until=until), TODAY, BUILTIN) == expected


def test_forget_after_none_keeps_a_memory_cold_for_ever():
    old = memory(valid_until=TODAY - 5000 * DAY)
    assert stages.stage(old, TODAY, settings(None)) == "cold"


def test_status_forgotten_is_forgotten_whatever_the_date():
    assert stages.stage(memory(status="forgotten"), TODAY, BUILTIN) == "forgotten"
    assert stages.stage(memory(status="forgotten", valid_until=TODAY), TODAY, BUILTIN) == (
        "forgotten"
    )


@pytest.mark.parametrize(
    "fields", [{"status": "refuted"}, {"status": "superseded"}, {"error": "bad yaml"}]
)
def test_refuted_superseded_and_unreadable_records_have_no_stage(fields):
    assert stages.stage(memory(**fields), TODAY, BUILTIN) is None


def test_a_settings_change_moves_the_stage_with_the_record_unchanged():
    old = memory(valid_until=TODAY - 20 * DAY)
    assert stages.stage(old, TODAY, settings(30)) == "cold"
    assert stages.stage(old, TODAY, settings(10)) == "forgotten"


def test_match_lists_live_then_cold_and_hides_forgotten():
    cold = memory("cold", "Alpha beta gamma cold", valid_until=TODAY - 5 * DAY)
    gone = memory("gone", "Alpha beta gamma gone", valid_until=TODAY - 90 * DAY)
    live = memory("live", "Alpha beta", observed=1)
    got = match_memories(
        [cold, gone, live], ["alpha", "beta"], TODAY, tokenize=tokenize, lifetimes=BUILTIN
    )
    assert [m.handle for m in got] == ["live", "cold"]  # cold ranks lower though it matches more


def test_match_cold_shares_the_limit():
    mems = [memory(f"c{i}", f"Alpha beta {i}", valid_until=TODAY - DAY) for i in range(3)]
    mems.append(memory("live", "Alpha beta live"))
    got = match_memories(
        mems, ["alpha", "beta"], TODAY, tokenize=tokenize, lifetimes=BUILTIN, limit=2
    )
    assert len(got) == 2 and got[0].handle == "live"


def test_match_without_lifetimes_is_live_only():
    cold = memory("cold", "Alpha beta", valid_until=TODAY - DAY)
    assert match_memories([cold], ["alpha", "beta"], TODAY, tokenize=tokenize) == []
