"""The git merge driver for memory files: `mem history merge-file` and its registration in a store."""

import argparse
import os
import shlex
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli.commands import admin
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import sync as history_sync
from support.executables import write_fake, write_wrapper
from support.isolation import child_basics
from support.store import put

REAL_RUN = subprocess.run
ATTRIBUTE_LINE = "memories/*.md merge=mem-memory"
PROJECTS_LINE = "projects/*/*.md merge=mem-memory"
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
    history_commit.init(store)
    history_sync.ensure_merge_driver(store)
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


def test_a_store_path_with_a_space_still_merges(tmp_path):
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
    history_sync.ensure_merge_driver(store)
    lines = attributes.read_text(encoding="utf-8").splitlines()
    assert lines.count(ATTRIBUTE_LINE) == 1
    assert "*.bin -diff" in lines


def test_a_stale_driver_path_is_replaced(tmp_path):
    store = _store(tmp_path)
    git(store, "config", "merge.mem-memory.driver", "/gone/python merge-file %O %A %B")
    history_sync.ensure_merge_driver(store)
    driver = git(store, "config", "merge.mem-memory.driver").stdout
    assert "/gone/python" not in driver
    assert sys.executable in driver
    assert " -I -m memory_cli.mem history merge-file %O %A %B %P" in driver


def test_merge_file_command_needs_no_store_and_treats_an_empty_base_as_none(tmp_path):
    base, ours, theirs = (tmp_path / n for n in ("base", "ours", "theirs"))
    base.write_text("", encoding="utf-8")
    put(tmp_path, "o", "Same claim", observed=2)
    put(tmp_path, "t", "Same claim", observed=2)
    ours.write_text((tmp_path / "o.md").read_text(encoding="utf-8"), encoding="utf-8")
    theirs.write_text((tmp_path / "t.md").read_text(encoding="utf-8"), encoding="utf-8")
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")} | child_basics()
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


def _run_driver(tmp_path, base, ours, theirs):
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")} | child_basics()
    env["MEM_SANDBOX"] = "1"
    return REAL_RUN(
        [sys.executable, "-I", "-m", "memory_cli.mem", "history", "merge-file", base, ours, theirs],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_any_exception_of_the_merge_falls_back_to_markers(tmp_path, monkeypatch, capsys):
    base, ours, theirs = (tmp_path / n for n in ("base", "ours", "theirs"))
    for path, observed in ((base, 1), (ours, 2), (theirs, 3)):
        put(tmp_path, path.name, "Same claim", observed=observed)
        path.write_text(
            (tmp_path / f"{path.name}.md").read_text(encoding="utf-8"), encoding="utf-8"
        )

    def broken(*args, **kwargs):
        raise RuntimeError("boom")

    monkeypatch.setattr(admin.merge3, "merge_texts", broken)
    monkeypatch.setattr(subprocess, "run", REAL_RUN)
    namespace = argparse.Namespace(base=str(base), ours=str(ours), theirs=str(theirs))
    assert admin._merge_file(namespace) != 0
    text = ours.read_text(encoding="utf-8")
    assert "<<<<<<<" in text and "observed: 2" in text and "observed: 3" in text
    assert "RuntimeError: boom" in capsys.readouterr().err


def test_a_missing_theirs_fails_with_a_reason_and_leaves_ours(tmp_path):
    base, ours = tmp_path / "base", tmp_path / "ours"
    base.write_text("x\n", encoding="utf-8")
    ours.write_text("y\n", encoding="utf-8")
    done = _run_driver(tmp_path, str(base), str(ours), str(tmp_path / "gone"))
    assert done.returncode != 0
    assert ours.read_text(encoding="utf-8") == "y\n"
    assert done.stderr.strip()
    assert "gone" in done.stderr


@pytest.mark.parametrize("interpreter", ["/my dir/python", "/dir%Oq/python", "/100%/py thon"])
def test_the_driver_line_survives_spaces_and_percent_signs(interpreter):
    line = history_sync.merge_driver_line(interpreter)
    expanded = (
        line
        .replace("%%", "\0")
        .replace("%O", "BASE")
        .replace("%A", "OURS")
        .replace("%B", "THEIRS")
        .replace("%P", "PATH")
    )
    words = shlex.split(expanded.replace("\0", "%"))
    assert words == [
        interpreter,
        "-I",
        "-m",
        "memory_cli.mem",
        "history",
        "merge-file",
        "BASE",
        "OURS",
        "THEIRS",
        "PATH",
    ]


def test_a_percent_in_the_interpreter_path_reaches_git_intact(tmp_path):
    store = _store(tmp_path)
    folder = tmp_path / "dir%Oq"
    folder.mkdir()
    # a wrapper: a symlink would lose the virtualenv that holds memory_cli
    link = write_wrapper(folder, "python", [sys.executable], "")
    git(store, "config", "merge.mem-memory.driver", history_sync.merge_driver_line(str(link)))
    _two_branches(store)
    done = _merge_tree(store)
    assert done.returncode == 0
    tree = done.stdout.splitlines()[0]
    assert "observed: 3" in git(store, "show", f"{tree}:memories/lesson.md").stdout


def test_ensure_merge_driver_writes_attributes_through_replace_file(tmp_path, monkeypatch):
    store = _store(tmp_path)
    (store / ".git" / "info" / "attributes").write_text("*.bin -diff\n", encoding="utf-8")
    seen = []
    monkeypatch.setattr(history_sync.safe_io, "replace_file", lambda p, d: seen.append((p, d)))
    history_sync.ensure_merge_driver(store)
    assert len(seen) == 1
    assert seen[0][0] == store / ".git" / "info" / "attributes"


def test_attributes_hold_both_lines_and_an_old_file_is_rewritten_once(tmp_path):
    store = _store(tmp_path)
    attributes = store / ".git" / "info" / "attributes"
    assert attributes.read_text(encoding="utf-8").splitlines() == [ATTRIBUTE_LINE, PROJECTS_LINE]
    assert history_sync.covers_projects(store)
    attributes.write_text(ATTRIBUTE_LINE + "\n", encoding="utf-8")
    assert not history_sync.covers_projects(store)
    history_sync.ensure_merge_driver(store)
    assert history_sync.covers_projects(store)
    assert attributes.read_text(encoding="utf-8").splitlines() == [ATTRIBUTE_LINE, PROJECTS_LINE]


def test_a_file_holding_both_lines_is_not_rewritten(tmp_path, monkeypatch):
    store = _store(tmp_path)
    seen = []
    monkeypatch.setattr(history_sync.safe_io, "replace_file", lambda p, d: seen.append(p))
    history_sync.ensure_merge_driver(store)
    assert seen == []


def test_merge_tree_merges_a_project_memory_and_passes_its_path(tmp_path):
    store = _store(tmp_path)
    put(store / "projects" / "x", "lesson", "Same claim", observed=1)
    git(store, "add", "-A")
    git(store, "commit", "-qm", "project")
    git(store, "branch", "-M", "main")
    for branch, day in (("a", "11"), ("b", "12")):
        git(store, "checkout", "-q", "-b", branch, "main")
        put(
            store / "projects" / "x",
            "lesson",
            "Same claim",
            observed=2,
            extra=f"last_observed: '2026-11-{day}'\n",
        )
        git(store, "commit", "-qam", branch)
    done = _merge_tree(store)
    assert done.returncode == 0, done.stdout
    tree = done.stdout.splitlines()[0]
    assert "observed: 3" in git(store, "show", f"{tree}:projects/x/lesson.md").stdout


def test_the_path_argument_picks_the_scope_and_may_be_absent(tmp_path, monkeypatch):
    scopes = []
    monkeypatch.setattr(
        admin.merge3,
        "merge_texts",
        lambda b, o, t, today, scope: scopes.append(scope) or "merged\n",
    )
    for name in ("base", "ours", "theirs"):
        (tmp_path / name).write_text("x\n", encoding="utf-8")
    for path in (None, "memories/a.md", "projects/x/a.md", "projects/x/syntheses/a.md"):
        namespace = argparse.Namespace(
            base=str(tmp_path / "base"),
            ours=str(tmp_path / "ours"),
            theirs=str(tmp_path / "theirs"),
            path=path,
        )
        assert admin._merge_file(namespace) == 0
    assert scopes == ["global", "global", "project", "project"]


def test_a_three_argument_call_still_works(tmp_path):
    base, ours, theirs = (tmp_path / n for n in ("base", "ours", "theirs"))
    base.write_text("", encoding="utf-8")
    put(tmp_path, "o", "Same claim", observed=2)
    ours.write_text((tmp_path / "o.md").read_text(encoding="utf-8"), encoding="utf-8")
    theirs.write_text((tmp_path / "o.md").read_text(encoding="utf-8"), encoding="utf-8")
    assert _run_driver(tmp_path, str(base), str(ours), str(theirs)).returncode == 0


def test_git_passes_the_work_tree_path_to_the_driver_under_merge_tree(tmp_path):
    store = _store(tmp_path)
    log = tmp_path / "args.log"
    spy = write_fake(
        tmp_path,
        "spy",
        "import sys\n"
        f'open({str(log)!r}, "a").write((sys.argv[-1] if len(sys.argv) > 1 else "") + "\\n")\n'
        "sys.exit(1)\n",
    )
    # the line the engine writes, with the spy as interpreter: its last argument is what `%P` expanded to
    git(store, "config", "merge.mem-memory.driver", history_sync.merge_driver_line(str(spy)))
    put(store / "projects" / "x", "lesson", "Same claim", observed=1)
    git(store, "add", "-A")
    git(store, "commit", "-qm", "project")
    git(store, "branch", "-M", "main")
    for branch, day in (("a", "11"), ("b", "12")):
        git(store, "checkout", "-q", "-b", branch, "main")
        for folder in (store / "projects" / "x", store / "memories"):
            put(
                folder,
                "lesson",
                "Same claim",
                observed=2,
                extra=f"last_observed: '2026-11-{day}'\n",
            )
        git(store, "commit", "-qam", branch)
    _merge_tree(store)
    assert sorted(log.read_text(encoding="utf-8").split()) == [
        "memories/lesson.md",
        "projects/x/lesson.md",
    ]
