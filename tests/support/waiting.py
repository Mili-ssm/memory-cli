"""One bounded poll for a condition that another process or thread makes true.

Tests wait on the condition, never on a fixed sleep: a fast machine does not pay the sleep and a loaded runner
(the Windows leg) gets the whole `timeout` before the test fails.
"""

import time
from collections.abc import Callable

import pytest


def wait_until[T](
    predicate: Callable[[], T],
    *,
    timeout: float = 10,
    interval: float = 0.02,
    message: str | None = None,
) -> T:
    """Polls `predicate` until it returns a truthy value and returns that value; fails the test at `timeout`.

    The predicate runs once more after the deadline, so a condition that became true during the last sleep passes.
    """
    deadline = time.monotonic() + timeout
    while True:
        value = predicate()
        if value:
            return value
        if time.monotonic() >= deadline:
            pytest.fail(
                message or f"condition not met within {timeout} s: {predicate!r}", pytrace=False
            )
        time.sleep(interval)
