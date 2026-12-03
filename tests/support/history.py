"""Patch a name of the store history code in every module of `memory_cli.core.store_history` that reads it.

A module that imports `_git` or `_clock` by name reads its own copy, so a fake must replace each one."""

from memory_cli.core.store_history import commit, git_run, merge_apply, sync

# Modules that bind each patchable name by import, as the code reads it at call time.
READERS = {
    "_git": (git_run, merge_apply, commit, sync),
    "_clock": (git_run, sync),
    "_step_timeout": (git_run, sync),
}


def patch(monkeypatch, name: str, value) -> None:
    for module in READERS[name]:
        monkeypatch.setattr(module, name, value)
