"""`scripts/affected.py` picks the tests a change affects: no test may be unreachable, and the rules hold."""

import importlib.util
import sys

import pytest
from support.paths import ENGINE, PACKAGE

_spec = importlib.util.spec_from_file_location("affected", ENGINE / "scripts" / "affected.py")
assert _spec and _spec.loader
affected = importlib.util.module_from_spec(_spec)
sys.modules["affected"] = affected
_spec.loader.exec_module(affected)

CLOSURES = affected.test_closures()
ENGINE_PACKAGES = {p.name for p in PACKAGE.iterdir() if p.is_dir()} | {
    p.stem for p in (PACKAGE / "entry").glob("*.py")
}


def test_every_test_is_reachable_from_some_engine_change():
    """A test with no engine import in its closure, outside its package folder and the always-run folders, would never run on a pull request."""
    orphans = [
        test
        for test, reach in CLOSURES.items()
        if not reach
        and not test.startswith(affected.ALWAYS_RUN)
        and test.split("/")[1] not in ENGINE_PACKAGES
    ]
    assert not orphans, (
        f"never selected by an engine change (add to ALWAYS_RUN or name the package): {orphans}"
    )


def test_a_leaf_module_change_selects_its_importers_and_the_whole_tree_scans():
    selection = affected.select(["memory_cli/synthesize/topics.py"])
    assert isinstance(selection, list)
    assert "tests/synthesize/test_synth_session.py" in selection
    assert "tests/architecture/test_import_graph.py" in selection
    assert not any(t.startswith("tests/notes/") for t in selection)


def test_a_package_change_selects_every_test_of_that_package():
    selection = affected.select(["memory_cli/synthesize/topics.py"])
    assert {t for t in CLOSURES if t.startswith("tests/synthesize/")} <= set(selection)


def test_a_module_reached_only_through_mem_selects_the_tests_that_call_mem():
    """`memories.merge3` is imported by `mem.py`'s command modules, never by a test, and lives outside `tests/commands`."""
    selection = affected.select(["memory_cli/memories/merge3.py"])
    assert isinstance(selection, list)
    assert any(t.startswith("tests/commands/") for t in selection)
    assert selection != sorted(CLOSURES)  # the whole suite is not selected


def test_a_changed_test_selects_itself_only():
    assert affected.select(["tests/notes/test_check.py"]) == ["tests/notes/test_check.py"]


@pytest.mark.parametrize(
    "path",
    [
        "memory_cli/core/jobs.py",
        "memory_cli/mem.py",
        "memory_cli/launcher.py",
        "memory_cli/__main__.py",
        "memory_cli/templates/research.md",  # package data is not documentation
        "memory_cli/brand_new_file.txt",
        "tests/conftest.py",
        "tests/support/paths.py",
        "tests/pytest.ini",
        "pyproject.toml",
        "uv.lock",
        ".github/workflows/ci.yml",
        "scripts/affected.py",
        "unknown_top_level_file",
        "tests/fixtures/valid/anything.yaml",
        "tests/fixtures/valid/notes/anything.md",  # a markdown fixture is test data, not documentation
        "memory_cli/__init__.py",
    ],
)
def test_shared_or_unmapped_files_select_everything(path):
    assert affected.select([path]) == affected.ALL


@pytest.mark.parametrize("path", ["README.md", "CHANGELOG.md", "docs/plan.md", "docs/img.png"])
def test_documentation_selects_nothing(path):
    assert affected.select([path]) == []


def test_one_unmapped_file_among_mapped_ones_selects_everything():
    assert affected.select(["README.md", "memory_cli/notes/index.py", "Makefile"]) == affected.ALL


def test_a_deleted_engine_module_selects_everything():
    """With `--no-renames` a moved module shows its old path as deleted, so importers outside its folder run."""
    assert affected.select(["memory_cli/notes/gone_module.py"]) == affected.ALL


def test_git_diff_reports_renames_as_deletions():
    assert "--no-renames" in affected.diff_command("main...HEAD")


@pytest.mark.parametrize(
    ("path", "crates"),
    [
        ("rust/mem-core/src/yaml.rs", ["mem-core", "mem"]),  # `mem` depends on `mem-core`
        ("rust/mem/src/read/find.rs", ["mem"]),
        ("rust/mem/Cargo.toml", ["mem"]),
        ("rust/Cargo.toml", ["mem-core", "mem"]),  # lints and profiles reach every crate
        ("rust/Cargo.lock", ["mem-core", "mem"]),
        ("rust/.cargo/config.toml", ["mem-core", "mem"]),
    ],
)
def test_a_rust_change_selects_the_touched_crates_and_the_rust_mode_cli_tests(path, crates):
    assert affected.rust_plan([path]) == (crates, ["tests/parity", "tests/commands", "tests/mem"])
    selection = affected.select([path])
    assert isinstance(selection, list)
    assert selection
    assert all(t.startswith("tests/packaging") for t in selection)  # the wheel packs the binary


def test_a_rust_change_runs_no_python_engine_suite_and_other_changes_run_no_cargo():
    assert affected.rust_plan(["memory_cli/notes/index.py"]) == ([], [])
    assert affected.rust_plan(["README.md"]) == ([], [])


@pytest.mark.parametrize("path", ["rust/stray.txt", "rust/new-crate/src/lib.rs"])
def test_an_unmapped_file_under_rust_selects_everything(path):
    assert affected.select([path]) == affected.ALL


def test_rust_documentation_selects_no_tests():
    assert affected.select(["rust/README.md"]) == []
    assert affected.rust_plan(["rust/README.md"]) == ([], [])


def test_a_full_python_selection_still_prints_the_rust_plan(monkeypatch, capsys):
    """`rust/...` with `tests/conftest.py`: the Python part is ALL, the cargo tests and Rust-mode CLI tests still run."""
    changed = ["rust/mem/src/read/find.rs", "tests/conftest.py"]
    monkeypatch.setattr("sys.argv", ["affected.py", "--list-rust", *changed])
    assert affected.main() == 0
    assert capsys.readouterr().out.splitlines() == [
        affected.ALL,
        "cargo: mem",
        "rust-pytest: tests/parity tests/commands tests/mem",
    ]
