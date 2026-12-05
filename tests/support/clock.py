"""The day the in-process product code sees as "today".

The product reads `datetime.date.today()` in many places and the tests compare its dates with their own `TODAY`,
computed at import. A run that crosses midnight (or one that starts a minute before it) made the two disagree, so
`date.today()` is pinned for the whole session to the day the session started; `today_is` moves it for one test.
A spawned engine reads `MEM_TODAY` (`child_env`), so the process mode of the suite sees the same day.
"""

import ctypes
import datetime
import os
import sys
import time

_REAL_DATE = datetime.date
_day: datetime.date = _REAL_DATE.today()


class _SameAsRealDate(type(_REAL_DATE)):
    """Keeps `isinstance(real_date, datetime.date)` true once `datetime.date` is replaced by the pinned class."""

    def __instancecheck__(cls, instance):
        return isinstance(instance, _REAL_DATE)


class _PinnedDate(_REAL_DATE, metaclass=_SameAsRealDate):
    """Every instance it makes is a real `date`, because exact-type users (PyYAML's representers) reject a subclass."""

    def __new__(cls, *args, **kwargs):
        return _REAL_DATE(*args, **kwargs)

    @classmethod
    def today(cls):
        return _REAL_DATE(_day.year, _day.month, _day.day)


def pin_today() -> None:
    datetime.date = _PinnedDate  # type: ignore[misc]


def set_zone(value: str | None) -> None:
    """Make the process read `value` as `TZ` (None: unset it). `time.tzset` does not exist on Windows, where the C
    runtime is told to re-read `TZ` instead; use POSIX offset syntax (`KIT-14`), not an IANA name, which it ignores."""
    if value is None:
        os.environ.pop("TZ", None)
    else:
        os.environ["TZ"] = value
    if sys.platform == "win32":
        ctypes.CDLL("ucrtbase")._tzset()
    else:
        time.tzset()


def child_env(env: dict[str, str]) -> dict[str, str]:
    """`env` with `MEM_TODAY` set to the pinned day (and `MEM_TEST_CLOCK=1`, which gates it), for an engine started as a process."""
    return {**env, "MEM_TODAY": _day.isoformat(), "MEM_TEST_CLOCK": "1"}
