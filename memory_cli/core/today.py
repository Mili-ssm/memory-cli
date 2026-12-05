"""`MEM_TODAY=YYYY-MM-DD`: a test-only override of the day the engine reads as "today".

The engine asks `datetime.date.today()` in many places, so the override replaces `datetime.date` once, at process
start (`launcher.main`, `python -m memory_cli`). Unset or empty, nothing changes; a value that is not an ISO date is
ignored. It exists so the suite's clock pin reaches a `mem` started as a process (the parity oracle, ADR 0059)."""

import datetime
import os
from collections.abc import Mapping

_REAL_DATE = datetime.date


def pin_from_env(env: Mapping[str, str] | None = None) -> None:
    value = (os.environ if env is None else env).get("MEM_TODAY", "")
    try:
        day = _REAL_DATE.fromisoformat(value)
    except ValueError:
        return
    if datetime.date is not _REAL_DATE:  # already pinned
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
