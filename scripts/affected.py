#!/usr/bin/env python3
"""Select the tests a change affects (owner decision 2026-12-05: pull requests run these, a release runs everything).

Input is a list of changed files: arguments, `--base REF` (`git diff REF...HEAD`), or neither (the branch's commits
since its merge-base with `origin/main` when that ref exists, plus uncommitted and untracked files). A test file is selected when the static import closure of the test, its sibling helpers, its
conftest files and `tests/support` contains a changed engine module. Every test of a feature package is also selected
when that package changes, because the tests that launch `mem` reach the engine through a subprocess the closure
cannot see. A test that imports `mem` also follows `mem`'s own imports, so a module reached only through `mem.py`
selects the tests that call `mem`. The architecture and packaging tests scan the whole tree, so they run with any engine change.

A change to shared infrastructure, or to a file this script cannot map, selects everything: it fails safe.
Output: `--list` prints test paths separated by spaces, `ALL`, or nothing; `--run` runs pytest on the selection.
Standard library only."""

import argparse
import ast
import functools
import subprocess
import sys
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "tests"))
from support.import_graph import (
    ROOT,
    engine_files,
    imported_engine_modules,
    module_name,
)

ALL = "ALL"
PACKAGE_DIR = REPO / ROOT
TESTS_DIR = REPO / "tests"
FULL_RUN_ENGINE = {
    "__init__.py",  # the package root maps to no module name
    "mem.py",
    "launcher.py",
    "__main__.py",
}  # `mem.py` reaches everything; the others start it
# Modules that import every command: a closure stops at them when it reaches them through another module, or every
# test would reach every module. A test that imports `mem` itself (directly or through a helper) is a seed and does
# follow `mem`'s edges, because it dispatches the commands it runs; `launcher` and `__main__` only start `mem`.
DISPATCHERS = {"mem", "launcher", "__main__"}
FOLLOWED_DISPATCHER = "mem"
FULL_RUN_EXACT = {
    "pyproject.toml",
    "uv.lock",
    "tests/conftest.py",
    "tests/pytest.ini",
    "scripts/affected.py",
}
FULL_RUN_PREFIXES = ("memory_cli/core/", ".github/", "tests/support/")
TEST_DEPTH = 3  # tests/<folder>/<file>.py
ALWAYS_RUN = (
    "tests/architecture",
    "tests/packaging",
)  # whole-tree scans: run with any engine change


def _is_docs(path: str) -> bool:
    if path.startswith((
        f"{ROOT}/",
        "tests/",
    )):  # package data and test fixtures are not documentation
        return False
    return path.endswith(".md") or path.startswith("docs/")


def _tree(path: Path) -> ast.Module:
    return ast.parse(path.read_text(encoding="utf-8"))


def _imported_names(tree: ast.Module) -> set[str]:
    names: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            names.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            names.add(node.module)
            names.update(f"{node.module}.{alias.name}" for alias in node.names)
    return names


def _local_imports(path: Path, tree: ast.Module) -> set[Path]:
    """Test-side files a test file imports: siblings, `support` modules, and its conftest files."""
    candidates = {
        (base / Path(*name.split("."))).with_suffix(".py")
        for name in _imported_names(tree)
        for base in (path.parent, TESTS_DIR)
    }
    candidates |= {p / "conftest.py" for p in path.parents if TESTS_DIR in {p, *p.parents}}
    return {c for c in candidates if c.is_file() and c != path}


def _engine_graph() -> tuple[dict[str, set[str]], set[str]]:
    files = engine_files(PACKAGE_DIR)
    modules = {module_name(f, PACKAGE_DIR) for f in files}
    graph = {
        module_name(f, PACKAGE_DIR): imported_engine_modules(
            _tree(f), module_name(f, PACKAGE_DIR), modules
        )
        for f in files
    }
    return graph, modules


def _reach(graph: dict[str, set[str]], seeds: set[str]) -> set[str]:
    seen: set[str] = set()
    todo = list(seeds)
    while todo:
        current = todo.pop()
        if current not in seen:
            seen.add(current)
            if current not in DISPATCHERS or (current in seeds and current == FOLLOWED_DISPATCHER):
                todo.extend(graph.get(current, ()))
    return seen


def _direct_imports(start: Path, trees: dict[Path, ast.Module], modules: set[str]) -> set[str]:
    """Engine modules imported by a test file and by every test-side file it reaches."""
    seeds: set[str] = set()
    seen: set[Path] = set()
    todo = [start]
    while todo:
        current = todo.pop()
        if current not in seen:
            seen.add(current)
            seeds |= imported_engine_modules(trees[current], "", modules)
            todo.extend(_local_imports(current, trees[current]))
    return seeds


@functools.cache
def test_closures() -> dict[str, set[str]]:
    """Per test file (repo-relative posix path): the engine modules its static import closure reaches."""
    graph, modules = _engine_graph()
    trees = {path: _tree(path) for path in TESTS_DIR.rglob("*.py")}
    return {
        path.relative_to(REPO).as_posix(): _reach(graph, _direct_imports(path, trees, modules))
        for path in trees
        if path.name.startswith("test_")
    }


def _owning_package(module: str) -> str:
    """`entry.settle` belongs to `settle`; `notes.index` to `notes`."""
    parts = module.split(".")
    return parts[1] if parts[0] == "entry" and len(parts) > 1 else parts[0]


def _under(closures: dict[str, set[str]], folder: str) -> set[str]:
    return {t for t in closures if t.startswith(f"{folder}/")}


def _engine_selection(path: str, closures: dict[str, set[str]]) -> set[str] | None:
    """Tests of one changed `memory_cli` file; None when it needs the full suite."""
    rel = path.removeprefix(f"{ROOT}/")
    if not path.endswith(".py") or rel in FULL_RUN_ENGINE or not (REPO / path).is_file():
        return None
    module = module_name(REPO / path, PACKAGE_DIR)
    reached = {t for t, reach in closures.items() if module in reach}
    return reached | _under(closures, f"tests/{_owning_package(module)}")


def _test_selection(path: str, closures: dict[str, set[str]]) -> set[str] | None:
    """Tests for one changed file under `tests/<folder>/`; None when it is not one."""
    posix = PurePosixPath(path)
    if not path.endswith(".py") or len(posix.parts) != TEST_DEPTH:
        return None
    if not (REPO / path).is_file():  # deleted: nothing left to run
        return set()
    if posix.name.startswith("test_"):
        return {path}
    return _under(closures, posix.parent.as_posix())  # a helper or conftest of one folder


def select(changed: list[str]) -> list[str] | str:
    """Test paths (sorted), or `ALL`; an empty list means nothing is affected."""
    closures = test_closures()
    selected: set[str] = set()
    engine_changed = False
    for raw in changed:
        path = PurePosixPath(raw).as_posix()
        if path in FULL_RUN_EXACT or path.startswith(FULL_RUN_PREFIXES):
            return ALL
        if _is_docs(path):
            continue
        found = (
            _engine_selection(path, closures)
            if path.startswith(f"{ROOT}/")
            else _test_selection(path, closures)
        )
        if found is None:
            return ALL
        engine_changed = engine_changed or path.startswith(f"{ROOT}/")
        selected |= found
    if engine_changed:
        selected |= {t for t in closures if t.startswith(ALWAYS_RUN)}
    return sorted(selected)


def diff_command(*revs: str) -> list[str]:
    """`--no-renames` reports a rename as a deletion of the old path (which selects ALL) plus the new one."""
    return ["git", "diff", "--name-only", "--no-renames", *revs]


def changed_files(base: str | None, files: list[str]) -> list[str]:
    if files:
        return files
    if base:
        return _git(diff_command(f"{base}...HEAD"))
    changed = set(_git(diff_command("HEAD"))) | set(
        _git(["git", "ls-files", "--others", "--exclude-standard"])
    )
    if _git_ok(["git", "rev-parse", "--verify", "-q", "origin/main"]):
        changed |= set(_git(diff_command("origin/main...HEAD")))
    return sorted(changed)


def _git_ok(cmd: list[str]) -> bool:
    return subprocess.run(cmd, cwd=REPO, check=False, capture_output=True).returncode == 0


def _git(cmd: list[str]) -> list[str]:
    out = subprocess.run(cmd, cwd=REPO, check=True, capture_output=True, text=True).stdout
    return [line for line in out.splitlines() if line]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="*", help="changed files (default: from git)")
    parser.add_argument("--base", help="compare with `git diff BASE...HEAD`")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--list", action="store_true", help="print the selection")
    mode.add_argument("--run", action="store_true", help="run pytest on the selection")
    args = parser.parse_args()
    selection = select(changed_files(args.base, args.files))
    if args.list:
        print(selection if isinstance(selection, str) else " ".join(selection))
        return 0
    if not selection:
        print("No test is affected by this change.")
        return 0
    targets = ["tests"] if selection == ALL else list(selection)
    cmd = [sys.executable, "-m", "pytest", *targets, "-q", "-n", "auto", "-p", "no:cacheprovider"]
    return subprocess.run(cmd, cwd=REPO, check=False).returncode


if __name__ == "__main__":
    sys.exit(main())
