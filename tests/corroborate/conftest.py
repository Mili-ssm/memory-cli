"""The corroborate tests set the fake `claude`'s answer files through `monkeypatch`; none may outlive its test."""

import os

import pytest

FAKE_ANSWERS = ("FAKE_GROUPS", "FAKE_VERDICTS", "FAKE_FILL")


@pytest.fixture(autouse=True)
def no_fake_answer_leaked():
    assert not [n for n in FAKE_ANSWERS if n in os.environ], (
        "an earlier test leaked a FAKE_* answer"
    )
