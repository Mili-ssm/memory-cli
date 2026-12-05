"""`support.launch.inprocess_mem` answers as `mem_child.mem` does (the real `bin/mem` process), and leaves nothing behind."""

import os
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.core.mem_child import (
    mem as process_mem,
)  # bound at import, before `world` swaps the module attribute
from settle_world import seed, world
from support.launch import inprocess_mem
from support.markers import needs_uv

# `process_mem` is bound at import, before `world` swaps the module attribute
USAGE_ERROR = 2
__all__ = ["world"]  # re-exported: pytest finds the fixture in this module by its name


@pytest.mark.slow
@needs_uv
@pytest.mark.parametrize(
    "args", [("settle", "pending", "--json"), ("settle", "due", "--minutes", "0")]
)
def test_it_matches_a_real_mem_process_on_a_read_only_command(world, args):
    seed(world)
    env = dict(os.environ)
    real = process_mem(world.store, env, *args)
    fast = inprocess_mem(world.store, env, *args)
    assert (
        real.returncode == 0 and real.stdout
    )  # a successful read, so the pair is not trivially equal
    assert (fast.returncode, fast.stdout, fast.stderr) == (
        real.returncode,
        real.stdout,
        real.stderr,
    )


@pytest.mark.inprocess_only
def test_the_environment_and_folder_come_back_after_an_error(world, monkeypatch):
    def boom(_argv):
        raise KeyboardInterrupt  # not an `Exception`: it escapes, as it stops a process

    monkeypatch.setattr(mem, "main", boom)
    before, cwd = dict(os.environ), Path.cwd()
    with pytest.raises(KeyboardInterrupt):
        inprocess_mem(world.store, {"ONLY": "this"}, "show")
    assert dict(os.environ) == before and Path.cwd() == cwd


@pytest.mark.inprocess_only
def test_a_system_exit_is_the_return_code(world, monkeypatch):
    monkeypatch.setattr(mem, "main", lambda _argv: (_ for _ in ()).throw(SystemExit(USAGE_ERROR)))
    assert inprocess_mem(world.store, {}, "show").returncode == USAGE_ERROR


@pytest.mark.inprocess_only
def test_a_system_exit_with_a_message_prints_it_and_returns_one(world, monkeypatch):
    monkeypatch.setattr(mem, "main", lambda _argv: (_ for _ in ()).throw(SystemExit("bad news")))
    done = inprocess_mem(world.store, {}, "show")
    assert done.returncode == 1 and done.stderr == "bad news\n"


@pytest.mark.inprocess_only
def test_a_missing_store_leaves_the_environment_and_folder_unchanged(world, tmp_path):
    before, cwd = dict(os.environ), Path.cwd()
    with pytest.raises(FileNotFoundError):
        inprocess_mem(tmp_path / "missing", {"ONLY": "this"}, "show")
    assert dict(os.environ) == before and Path.cwd() == cwd


@pytest.mark.inprocess_only
def test_an_exception_prints_its_traceback_and_returns_one(world, monkeypatch):
    def boom(_argv):
        raise RuntimeError("kaboom")

    monkeypatch.setattr(mem, "main", boom)
    before, cwd = dict(os.environ), Path.cwd()
    done = inprocess_mem(world.store, {"ONLY": "this"}, "show")
    assert (
        done.returncode == 1
        and "Traceback" in done.stderr
        and "RuntimeError: kaboom" in done.stderr
    )
    assert dict(os.environ) == before and Path.cwd() == cwd
