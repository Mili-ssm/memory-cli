"""Fixtures shared by the Rust differential tests: the built `mem` binary and the frontmatter of the parity corpus."""

from __future__ import annotations

import functools
import json
import os
import re
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest
from memory_cli.core import frontmatter
from parity import corpus
from parity.write_cli_world import LAUNCHER, MEM_NAME
from support import process_mode

# What brings its own `mem-py` (the real launcher, a stub, or a laid-out install): such a module tests or compares
# through the hand-over, which `MEM_IMPL=rust-only` removes. Read from the module's code: a `mem-py` named in an
# assertion about a refusal is not one.
_OWN_LAUNCHER = re.compile(
    r"""\bLAUNCHER\b|sysconfig\.get_path\(["']scripts|/ ["']mem-py|\b(?:settle_run_world|install_world|build_install)\b"""
)
_BYPASS_FIXTURES = {"beside", "handed", "installed"}  # each lays out a launcher itself
HANDOVER_SKIP = (
    "MEM_IMPL=rust-only has no mem-py: this test uses the hand-over (the PR gate runs it)"
)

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


@functools.cache
def _brings_launcher(module_file: str) -> bool:
    return bool(_OWN_LAUNCHER.search(Path(module_file).read_text(encoding="utf-8")))


def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    """`MEM_IMPL=rust-only`: skip the tests that lay out their own launcher, once for the folder. They bypass
    `process_mode`, so their pass would count as native coverage when Python stood behind it."""
    if process_mode.handover_allowed():
        return
    here = Path(__file__).parent
    skip = pytest.mark.skip(reason=HANDOVER_SKIP)
    for item in items:
        if not item.path.is_relative_to(here):
            continue
        fixtures = set(getattr(item, "fixturenames", ()))
        if fixtures & _BYPASS_FIXTURES or _brings_launcher(str(item.path)):
            item.add_marker(skip)
