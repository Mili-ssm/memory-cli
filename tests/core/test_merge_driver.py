"""The git merge driver for memory files: `mem history merge-file` and its registration in a store."""

import os
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli.core import store_git
from support.store import put

REAL_RUN = subprocess.run
ATTRIBUTE_LINE = "memories/*.md merge=mem-memory"
CONFLICT = 1

pytestmark = pytest.mark.slow


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch, tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (tmp_path / "gitconfig").write_text("", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(tmp_path / "gitconfig"))
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", os.devnull)


def git(cwd, *args, check=True):
    return REAL_RUN(["git", "-C", str(cwd), *args], check=check, capture_output=True, text=True)


def _store(tmp_path: Path, name: str = "store") -> Path:
    store = tmp_path / name
    store.mkdir()
    put(store / "memories", "lesson", "Same claim", observed=1)
    store_git.init(store)
    store_git.ensure_merge_driver(store)
    git(store, "branch", "-M", "main")
    return store


def _commit_on(store: Path, branch: str, **fields) -> None:
    git(store, "checkout", "-q", "-b", branch, "main")
    claim = fields.pop("claim", "Same claim")
    day = "2026-11-1" + ("1" if branch == "a" else "2")  # equal sides never reach the driver
    put(store / "memories", "lesson", claim, extra=f"last_observed: '{day}'\n", **fields)
    git(store, "commit", "-qam", branch)


def _two_branches(store: Path, claim_a: str = "Same claim", claim_b: str = "Same claim") -> None:
    _commit_on(store, "a", claim=claim_a, observed=2)
    _commit_on(store, "b", claim=claim_b, observed=2)


def _merge_tree(store: Path):
    return git(store, "merge-tree", "--write-tree", "-X", "no-renames", "a", "b", check=False)


def test_merge_tree_runs_the_driver_and_adds_the_counters(tmp_path):
    store = _store(tmp_path)
    _two_branches(store)
    done = _merge_tree(store)
    assert done.returncode == 0
    tree = done.stdout.splitlines()[0]
    assert "observed: 3" in git(store, "show", f"{tree}:memories/lesson.md").stdout


def test_merge_tree_reports_a_conflict_for_a_claim_changed_on_both_sides(tmp_path):
    store = _store(tmp_path)
    _two_branches(store, "Claim of A", "Claim of B")
    assert _merge_tree(store).returncode == CONFLICT


def test_a_hand_merge_leaves_both_claims_between_markers(tmp_path):
    store = _store(tmp_path)
    _two_branches(store, "Claim of A", "Claim of B")
    git(store, "checkout", "-q", "a")
    assert git(store, "merge", "-X", "no-renames", "b", check=False).returncode == CONFLICT
    text = (store / "memories" / "lesson.md").read_text(encoding="utf-8")
    assert "<<<<<<<" in text
    assert "Claim of A" in text
    assert "Claim of B" in text
    assert ">>>>>>>" in text


def test_a_yaml_module_planted_in_the_store_is_not_imported(tmp_path):
    store = _store(tmp_path)
    (store / "yaml.py").write_text("raise SystemExit(99)\n", encoding="utf-8")
    git(store, "add", "yaml.py")
    git(store, "commit", "-qm", "plant")
    _two_branches(store)
    done = _merge_tree(store)
    assert done.returncode == 0


def test_a_store_path_with_a_space_still_runs_the_driver(tmp_path):
    store = _store(tmp_path, "my store")
    _two_branches(store)
    done = _merge_tree(store)
    assert done.returncode == 0
    tree = done.stdout.splitlines()[0]
    assert "observed: 3" in git(store, "show", f"{tree}:memories/lesson.md").stdout


def test_ensure_merge_driver_twice_keeps_one_attributes_line(tmp_path):
    store = _store(tmp_path)
    attributes = store / ".git" / "info" / "attributes"
    attributes.write_text(
        "*.bin -diff\n" + attributes.read_text(encoding="utf-8"), encoding="utf-8"
    )
    store_git.ensure_merge_driver(store)
    lines = attributes.read_text(encoding="utf-8").splitlines()
    assert lines.count(ATTRIBUTE_LINE) == 1
    assert "*.bin -diff" in lines


def test_a_stale_driver_path_is_replaced(tmp_path):
    store = _store(tmp_path)
    git(store, "config", "merge.mem-memory.driver", "/gone/python merge-file %O %A %B")
    store_git.ensure_merge_driver(store)
    driver = git(store, "config", "merge.mem-memory.driver").stdout
    assert "/gone/python" not in driver
    assert sys.executable in driver
    assert " -I -m memory_cli.mem history merge-file %O %A %B" in driver


def test_merge_file_command_needs_no_store_and_treats_an_empty_base_as_none(tmp_path):
    base, ours, theirs = (tmp_path / n for n in ("base", "ours", "theirs"))
    base.write_text("", encoding="utf-8")
    put(tmp_path, "o", "Same claim", observed=2)
    put(tmp_path, "t", "Same claim", observed=2)
    ours.write_text((tmp_path / "o.md").read_text(encoding="utf-8"), encoding="utf-8")
    theirs.write_text((tmp_path / "t.md").read_text(encoding="utf-8"), encoding="utf-8")
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env["MEM_SANDBOX"] = "1"
    done = REAL_RUN(
        [
            sys.executable,
            "-I",
            "-m",
            "memory_cli.mem",
            "history",
            "merge-file",
            str(base),
            str(ours),
            str(theirs),
        ],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    assert "observed: 2" in ours.read_text(encoding="utf-8")
