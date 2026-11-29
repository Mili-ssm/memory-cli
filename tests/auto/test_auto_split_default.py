"""The shipped `mem-auto` runs the split phase (enabled after the stage 5 paid trial); other test files turn it off."""

import importlib


def test_split_phase_is_on_by_default():
    auto = importlib.import_module("memory_cli.entry.auto")
    assert auto.SPLIT_ENABLED is True
    assert auto.active_phases()[-1].name == auto.SPLIT
