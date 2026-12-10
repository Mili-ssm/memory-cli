"""Fixtures shared by the Rust differential tests: the built `mem` binary and the frontmatter of the parity corpus."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest
from memory_cli.core import frontmatter
from parity import corpus
from parity.write_cli_world import LAUNCHER
from support import process_mode

MEM_NAME = "mem.exe" if os.name == "nt" else "mem"  # Windows starts a program by its suffix
_BINARY_ENV = os.environ.get(
    "MEM_RUST_BIN"
)  # read at import: the per-test environment drops `MEM_*`


@pytest.fixture(scope="session")
def mem_binary(tmp_path_factory) -> Path:
    if _BINARY_ENV:
        return Path(_BINARY_ENV)
    try:
        built = process_mode._build_rust_binary()
        # Each xdist worker builds; a build that relinks `target/fast/mem` unlinks it first, so a worker running
        # the shared path in that moment finds no binary. A private copy per worker cannot vanish.
        private = tmp_path_factory.mktemp("mem-binary") / built.name
        shutil.copy2(built, private)
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        pytest.skip(f"the Rust binary is not available: {exc}")
    return private


@pytest.fixture(scope="module")
def corpus_heads(tmp_path_factory) -> list[tuple[str, str]]:
    root = tmp_path_factory.mktemp("yaml-corpus") / "store"
    corpus.build(root)
    heads = []
    for path in sorted(root.rglob("*.md")):
        parts = frontmatter.split(path.read_bytes().decode("utf-8"))
        if parts is not None:
            heads.append((path.relative_to(root).as_posix(), parts.head))
    return heads


@pytest.fixture(scope="module")
def run_rust(mem_binary):
    def run(*args: object) -> Any:
        environment = {
            k: v for k, v in os.environ.items() if not k.startswith("MEM_")
        }  # TZ may change per test
        done = subprocess.run(
            [str(mem_binary), *map(str, args)],
            capture_output=True,
            env=environment,
            check=False,
            timeout=120,
        )
        assert done.returncode == 0, done.stderr.decode()
        return json.loads(done.stdout)

    return run


@pytest.fixture(scope="module")
def lone(mem_binary, tmp_path_factory) -> list[str]:
    """The binary with no `mem-py` beside it: a call it defers fails, so a passing case ran natively."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, folder / MEM_NAME)
    return [str(folder / MEM_NAME)]


@pytest.fixture(scope="module")
def beside(mem_binary, tmp_path_factory) -> list[str]:
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, folder / MEM_NAME)
    shutil.copy2(LAUNCHER, folder)
    return [str(folder / MEM_NAME)]
