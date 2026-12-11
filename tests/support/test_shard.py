"""The CI shards: every test file lands in exactly one shard, the same on every run, and the heavy files spread."""

import pytest
from support import shard


def test_a_shard_spec_is_validated():
    assert shard.parse("2/3") == (2, 3)
    for bad in ("0/3", "4/3", "x", "1"):
        with pytest.raises(ValueError):
            shard.parse(bad)


@pytest.mark.parametrize("count", [1, 2, 3, 5])
def test_every_file_lands_in_exactly_one_shard_and_the_split_is_stable(count):
    files = {*shard.WEIGHTS, "a/new_file.py", "b/other_new_file.py"}
    first = shard.assign(files, count)
    assert set(first) == files
    assert set(first.values()) <= set(range(1, count + 1))
    assert shard.assign(set(files), count) == first


def test_the_known_weights_balance_within_a_heavy_file():
    count = 3
    shard_of = shard.assign(set(shard.WEIGHTS), count)
    loads = [0] * count
    for name, k in shard_of.items():
        loads[k - 1] += shard.WEIGHTS[name]
    assert max(loads) - min(loads) <= max(shard.WEIGHTS.values())
