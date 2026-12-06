"""`MEM_TODAY=YYYY-MM-DD` with `MEM_TEST_CLOCK=1`: a test-only override of the day the engine reads as "today".

The engine asks `datetime.date.today()` in many places, so the override replaces `datetime.date` once, at process
start (`protocol.require`, which every entry point calls). It is honored only with `MEM_TEST_CLOCK=1`, so a stray
`MEM_TODAY` in a user's environment does nothing; `MEM_SANDBOX=1` cannot be the gate, because it changes what the
engine does (no links, no network). Unset, nothing changes; a gated value that is not an ISO date exits 2 with a
message. The engine never pickles dates, so the replaced class is safe; code that did would find `datetime.date`
no longer importable by its pickled name. It exists so the suite's clock pin reaches a `mem` started as a process
(the parity oracle, ADR 0059)."""

import datetime
import os
import sys
import time
from collections.abc import Mapping

_REAL_DATE = datetime.date


def _day(env: Mapping[str, str]) -> datetime.date | None:
    value = env.get("MEM_TODAY", "")
    if not value or env.get("MEM_TEST_CLOCK") != "1":
        return None
    try:
        return _REAL_DATE.fromisoformat(value)
    except ValueError:
        print(f"memory: MEM_TODAY must be YYYY-MM-DD, got {value!r}", file=sys.stderr)
        raise SystemExit(2) from None


def pin_from_env(env: Mapping[str, str] | None = None) -> None:
    day = _day(os.environ if env is None else env)
    if day is None or datetime.date is not _REAL_DATE:  # unset, or already pinned
        return
    # PyYAML registers its date representer for the class `datetime.date` is at its first import: load it first
    import yaml  # ruff: ignore[import-outside-top-level, unused-import]

    class SameAsRealDate(type(_REAL_DATE)):
        """`isinstance(real_date, datetime.date)` stays true once `datetime.date` is replaced."""

        def __instancecheck__(cls, instance):
            return isinstance(instance, _REAL_DATE)

    class Pinned(_REAL_DATE, metaclass=SameAsRealDate):
        """Every instance is a real `date`: exact-type users (PyYAML's representers) reject a subclass."""

        def __new__(cls, *args, **kwargs):
            return _REAL_DATE(*args, **kwargs)

        @classmethod
        def today(cls):
            return day

    datetime.date = Pinned  # type: ignore[misc]


def now(env: Mapping[str, str] | None = None) -> float:
    """`time.time()`, or the seconds `MEM_TEST_NOW` names when `MEM_TEST_CLOCK=1` gates it: the same test-only pin for
    the instant the session start notices compare with (the Rust port reads it too)."""
    env = os.environ if env is None else env
    pinned = env.get("MEM_TEST_NOW", "")
    if env.get("MEM_TEST_CLOCK") == "1":
        try:
            return float(pinned)
        except ValueError:
            pass
    return time.time()


def utc_stamp(env: Mapping[str, str] | None = None) -> str:
    """The UTC wall clock as `%Y-%m-%dT%H:%M:%SZ`, the `t` of the log lines; `now` pins it (`MEM_TEST_NOW`)."""
    moment = datetime.datetime.fromtimestamp(now(env), datetime.UTC)
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")
