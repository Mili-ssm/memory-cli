"""Spend reported by a stream result must be distinguishable from unknown spend."""

import json

import pytest
from memory_cli.synthesize import pipeline


@pytest.mark.parametrize(
    "value", [None, True, False, -1, float("nan"), float("inf"), -float("inf"), "bad"]
)
def test_invalid_spend_is_unknown(value):
    result = pipeline.parse(json.dumps({"type": "result", "total_cost_usd": value}))
    assert result["cost_known"] is False
    assert result["cost"] == pytest.approx(0.0)


@pytest.mark.parametrize("stream", ["", '{"type":"result"}'])
def test_missing_spend_is_unknown(stream):
    assert pipeline.parse(stream)["cost_known"] is False


@pytest.mark.parametrize(
    "value",
    [0, 0.0, 1.25, "1.25"],
    ids=["int-0", "float-0", "float-1.25", "str-1.25"],
)
def test_nonnegative_finite_spend_is_known(value):
    result = pipeline.parse(json.dumps({"type": "result", "total_cost_usd": value}))
    assert result["cost_known"] is True
    assert result["cost"] == pytest.approx(float(value))
