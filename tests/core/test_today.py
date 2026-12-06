"""`MEM_TODAY` and `MEM_TEST_NOW` are test-only clocks: they need `MEM_TEST_CLOCK=1`, and a bad day says so."""

import datetime

import pytest
from memory_cli.core import today


def test_the_day_is_read_only_with_the_test_clock_flag():
    assert today._day({"MEM_TODAY": "2026-01-02"}) is None
    assert today._day({"MEM_TODAY": "2026-01-02", "MEM_TEST_CLOCK": "1"}) == datetime.date(
        2026, 1, 2
    )
    assert today._day({"MEM_TEST_CLOCK": "1"}) is None


def test_a_bad_day_exits_2_with_a_message(capsys):
    with pytest.raises(SystemExit) as stop:
        today._day({"MEM_TODAY": "tomorrow", "MEM_TEST_CLOCK": "1"})
    assert stop.value.code == 2
    assert "MEM_TODAY must be YYYY-MM-DD" in capsys.readouterr().err


def test_the_instant_is_pinned_only_with_the_test_clock_flag():
    assert today.now({"MEM_TEST_NOW": "5.5", "MEM_TEST_CLOCK": "1"}) == pytest.approx(5.5)
    assert today.now({"MEM_TEST_NOW": "5.5"}) > 1e9
    assert today.now({"MEM_TEST_NOW": "soon", "MEM_TEST_CLOCK": "1"}) > 1e9


def test_the_log_stamp_follows_the_pinned_instant_only_with_the_test_clock_flag():
    pinned = {"MEM_TEST_NOW": "1796544000", "MEM_TEST_CLOCK": "1"}
    assert today.utc_stamp(pinned) == "2026-12-06T08:00:00Z"
    assert today.utc_stamp({"MEM_TEST_NOW": "1796544000"}) != "2026-12-06T08:00:00Z"
    assert today.utc_stamp({}).endswith("Z")
