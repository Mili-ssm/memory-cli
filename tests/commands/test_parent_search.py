"""`mem search` and `mem show` read the memories of parent folders: where they print, how they are marked and what
bounds their loading (ADR 0047, stage 1)."""

import datetime
import json
import subprocess
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.memories import parents as parents_module
from memory_cli.memories import records, visible

TODAY = datetime.date(2026, 12, 2)
CLAIM = "Retries need idempotency keys."
OWN = "Retries of own jobs need backoff."
GLOBAL = "Retries in global tools need jitter."
EXPECTED_PARENTS = 2


def write(folder: Path, scope: str, claim: str) -> records.Memory:
    folder.mkdir(parents=True, exist_ok=True)
    return records.write_memory(folder, scope, kind="lesson", claim=claim, body="", today=TODAY)


def run(capsys, *argv, root: Path | None = None):
    code = mem.main(["--root", str(root or Path.cwd() / "no-store"), *argv])
    out = capsys.readouterr()
    return code, out.out, out.err


class World:
    """home/org/ws (parent) holds home/org/ws/child (the project); home/org is a farther parent."""

    def __init__(self, home: Path) -> None:
        self.home = home
        self.org = home / "org"
        self.ws = self.org / "ws"
        self.child = self.ws / "child"
        self.gfolder = home / "global"
        self.child.mkdir(parents=True)
        self.own = write(self.child / ".memory", "project", OWN)
        self.near = write(self.ws / ".memory", "project", CLAIM)
        self.far = write(self.org / ".memory", "project", "Retries in the org need a budget.")
        self.glob = write(self.gfolder, "global", GLOBAL)


@pytest.fixture
def world(tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    w = World(home)
    monkeypatch.setenv("MEM_MEMORIES", str(w.gfolder))
    monkeypatch.setenv("MEM_PROJECT", str(w.child))
    monkeypatch.chdir(w.child)
    return w


def rows(out: str) -> list[str]:
    return out.splitlines()


def test_search_prints_own_then_parents_nearest_first_then_global(world, capsys):
    code, out, err = run(capsys, "search", "--scope", "memories", "retries")
    assert code == 0 and not err
    heads = [line for line in rows(out) if line.startswith("--")]
    assert heads == [
        "-- memories (project) --",
        "-- memories (parent: ws) --",
        "-- memories (parent: org) --",
        "-- memories (global) --",
    ]
    line = f"m:{world.near.handle}\t[memory: lesson, observed 1, created 2026-12-02]\t{CLAIM}"
    assert line in rows(out)


def test_without_parents_the_output_is_what_it_was(world, capsys):
    (world.child / ".memory" / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    code, out, err = run(capsys, "search", "--scope", "memories", "retries")
    assert code == 0 and not err
    assert out == (
        "-- memories (project) --\n"
        f"m:{world.own.handle}\t[memory: lesson, observed 1, created 2026-12-02]\t{OWN}\n"
        "-- memories (global) --\n"
        f"m:{world.glob.handle}\t[memory: lesson, observed 1, created 2026-12-02]\t{GLOBAL}\n"
    )
    _, shown, _ = run(capsys, "show", f"m:{world.own.handle}")
    assert shown.splitlines()[0] == f"== m:{world.own.handle} (project)"


# `roomy_parent_budget` patches the 0.25 s parent budget in this process only: a process (a Windows runner starts one
# slowly) drops a parent that does not load in time (seen failing in CI on Windows, `summary` only)
@pytest.mark.inprocess_only
@pytest.mark.parametrize("detail", ["paths", "titles", "facts", "snippet", "summary"])
def test_every_detail_level_prints_parent_rows(world, capsys, detail):
    _, out, _ = run(capsys, "search", "--scope", "memories", "--detail", detail, "retries")
    assert f"m:{world.near.handle}" in out and f"m:{world.far.handle}" in out


def test_scope_notes_has_no_parents_and_scope_all_has(world, hub_root, capsys):
    _, out, _ = run(capsys, "search", "--scope", "notes", "retries", root=hub_root)
    assert "m:" not in out
    _, out, _ = run(
        capsys, "search", "--scope", "all", "--detail", "titles", "retries", root=hub_root
    )
    _, out, _ = run(
        capsys, "search", "--scope", "all", "--detail", "titles", "retries", root=hub_root
    )


def test_three_hits_per_list(world, capsys):
    for i in range(5):
        write(world.ws / ".memory", "project", f"Retries variant number {i} of the parent.")
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    block = out.split("-- memories (parent: ws) --\n")[1].split("--")[0]
    assert len(rows(block)) == 3


def test_offset_and_narrowed_listings_have_no_memories(world, hub_root, capsys):
    assert (
        f"m:{world.near.handle}"
        in run(capsys, "search", "--detail", "titles", "retries", root=hub_root)[1]
    )
    for extra in (["--offset", "1"], ["--kind", "paper"]):
        _, out, _ = run(capsys, "search", "--detail", "titles", "retries", *extra, root=hub_root)
        assert "m:" not in out


@pytest.mark.inprocess_only
def test_the_search_logs_parent_handles_as_printed(world, capsys, monkeypatch):
    logged = []
    monkeypatch.setattr(
        "memory_cli.commands.read.common.log_usage", lambda _root, entry: logged.append(entry)
    )
    run(capsys, "search", "--scope", "memories", "retries")
    assert f"m:{world.near.handle}" in logged[0]["memories"]


def capture_log(monkeypatch):
    logged = []
    monkeypatch.setattr(
        "memory_cli.commands.read.common.log_usage", lambda _root, entry: logged.append(entry)
    )
    return logged


@pytest.mark.inprocess_only
def test_the_search_log_counts_parents_and_names_scopes_never_folders(world, capsys, monkeypatch):
    logged = capture_log(monkeypatch)
    run(capsys, "search", "--scope", "memories", "retries")
    (entry,) = logged
    handles = [f"m:{m.handle}" for m in (world.own, world.near, world.far, world.glob)]
    assert entry["memories"] == handles
    assert entry["scopes"] == ["project", "parent", "parent", "global"]
    assert entry["parents"] == EXPECTED_PARENTS
    assert "ws" not in json.dumps(entry["scopes"]) and "org" not in json.dumps(entry["scopes"])


@pytest.mark.inprocess_only
def test_the_search_log_counts_zero_parents_beside_the_old_keys(world, capsys, monkeypatch):
    (world.child / ".memory" / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    logged = capture_log(monkeypatch)
    run(capsys, "search", "--scope", "memories", "retries")
    assert logged[0]["parents"] == 0
    assert logged[0]["scopes"] == ["project", "global"]
    run(
        capsys, "search", "--scope", "memories", "zzzqqq"
    )  # nothing found: still counted, no memories
    assert logged[1]["parents"] == 0 and "memories" not in logged[1] and "scopes" not in logged[1]


@pytest.mark.inprocess_only
def test_the_show_log_lists_a_parent_handle(world, capsys, monkeypatch):
    logged = capture_log(monkeypatch)
    run(capsys, "show", f"m:{world.near.handle}")
    assert logged[0]["memories"] == [f"m:{world.near.handle}"]


def test_show_opens_the_project_then_the_nearest_parent_then_global(world, capsys):
    _, out, _ = run(capsys, "show", f"m:{world.near.handle}")
    assert out.splitlines()[0] == f"== m:{world.near.handle} (parent: ws)"
    twin = write(world.child / ".memory", "project", CLAIM)
    write(world.gfolder, "global", CLAIM)
    _, out, _ = run(capsys, "show", f"m:{twin.handle}")
    assert out.splitlines()[0] == f"== m:{twin.handle} (project)"
    (world.child / ".memory" / f"{twin.handle}.md").unlink()
    _, out, _ = run(capsys, "show", f"m:{twin.handle}")
    assert out.splitlines()[0] == f"== m:{twin.handle} (parent: ws)"


def test_show_without_a_parent_holding_it_falls_to_global(world, capsys):
    _, out, _ = run(capsys, "show", f"m:{world.glob.handle}")
    assert out.splitlines()[0] == f"== m:{world.glob.handle} (global)"


@pytest.mark.inprocess_only
def test_show_loads_each_scope_once(world, capsys, monkeypatch):
    calls = []
    real = records.load_memories

    def counted(folder, scope):
        calls.append(folder)
        return real(folder, scope)

    # each module binds its own name: patch every one that loads the memory files
    monkeypatch.setattr(records, "load_memories", counted)
    monkeypatch.setattr(visible, "load_memories", counted)
    run(capsys, "show", world.near.handle)  # a bare handle is tried as a memory, then shown
    assert len(calls) == len(set(calls)) == 2  # own project and global; the parents load apart


def test_labels_add_the_shortest_tail_only_to_equal_names(tmp_path):
    assert parents_module.parent_labels([tmp_path / "b" / "ws", tmp_path / "a" / "ws"]) == [
        "parent: b/ws",
        "parent: a/ws",
    ]
    assert parents_module.parent_labels([tmp_path / "p" / "ws", tmp_path / "p" / "other"]) == [
        "parent: ws",
        "parent: other",
    ]


def test_same_name_parents_print_distinct_labels(tmp_path, monkeypatch, capsys):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    outer = home / "a" / "ws"
    inner = outer / "mid" / "ws"
    project = inner / "child"
    project.mkdir(parents=True)
    write(project / ".memory", "project", OWN)
    write(inner / ".memory", "project", CLAIM)
    write(outer / ".memory", "project", "Retries in the outer ws need budgets.")
    monkeypatch.setenv("MEM_MEMORIES", str(home / "global"))
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.chdir(project)
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert "-- memories (parent: mid/ws) --" in out and "-- memories (parent: a/ws) --" in out


def git(folder: Path, *argv: str) -> None:
    subprocess.run(["git", "-C", str(folder), *argv], check=True, capture_output=True)


def test_a_record_git_tracks_in_a_parent_is_marked_everywhere(world, capsys):
    git(world.ws, "init", "-q")
    git(world.ws, "add", f".memory/{world.near.handle}.md")
    untracked = write(world.ws / ".memory", "project", "Retries of the parent stay local.")
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert (
        f"m:{world.near.handle}\t[memory: lesson, observed 1, created 2026-12-02, from repository]"
        in out
    )
    assert f"m:{untracked.handle}\t[memory: lesson, observed 1, created 2026-12-02]\t" in out
    _, out, _ = run(capsys, "search", "--scope", "memories", "--detail", "paths", "retries")
    assert f"m:{world.near.handle}\tfrom repository" in rows(out)
    assert f"m:{untracked.handle}" in rows(out)
    _, out, _ = run(capsys, "show", f"m:{world.near.handle}")
    assert "from repository" in rows(out)[1]
    _, out, _ = run(capsys, "show", f"m:{untracked.handle}")
    assert "from repository" not in out


def test_a_parent_asked_for_by_name_keeps_its_mark(world, capsys, monkeypatch):
    register(world, monkeypatch, wsname=world.ws)
    git(world.ws, "init", "-q")
    git(world.ws, "add", f".memory/{world.near.handle}.md")
    _, out, _ = run(capsys, "search", "--scope", "memories", "--project", "wsname", "retries")
    assert out.count(f"m:{world.near.handle}\t") == 1 and "from repository" in out
    _, out, _ = run(capsys, "show", f"m:{world.near.handle}", "--project", "wsname")
    assert "from repository" in rows(out)[1]


def test_a_parent_over_the_cap_asked_for_by_name_keeps_its_mark(world, capsys, monkeypatch):
    register(world, monkeypatch, wsname=world.ws)
    git(world.ws, "init", "-q")
    git(world.ws, "add", f".memory/{world.near.handle}.md")
    monkeypatch.setattr(parents_module, "MAX_PARENT_FILES", 0)
    _, out, err = run(
        capsys, "show", f"m:{world.near.handle}", f"m:{world.near.handle}", "--project", "wsname"
    )
    assert out.count("from repository") == EXPECTED_PARENTS and not err


def test_no_git_above_means_no_mark(world, capsys):
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert "from repository" not in out


def test_a_failing_git_counts_as_tracked(world, capsys):
    (world.ws / ".git").mkdir()  # present, not a repository: git fails
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert (
        f"m:{world.near.handle}\t[memory: lesson, observed 1, created 2026-12-02, from repository]"
        in out
    )
    _, out, _ = run(capsys, "search", "--scope", "memories", "--detail", "paths", "retries")
    assert f"m:{world.near.handle}\tfrom repository" in rows(out)


@pytest.mark.inprocess_only
def test_a_parent_over_the_file_cap_is_dropped_whole(world, capsys, monkeypatch):
    monkeypatch.setattr(parents_module, "MAX_PARENT_FILES", 2)
    write(world.ws / ".memory", "project", "Retries again in the parent.")
    write(world.ws / ".memory", "project", "Retries once more in the parent.")
    _, out, err = run(capsys, "search", "--scope", "memories", "retries")
    assert "(parent: ws)" not in out and "(parent: org)" in out
    assert err.count("\n") == 1 and str(world.ws) in err


@pytest.mark.inprocess_only
def test_a_parent_over_the_time_budget_is_dropped_whole(world, capsys, monkeypatch):
    monkeypatch.setattr(parents_module, "PARENT_BUDGET_SECONDS", -1.0)
    _, out, err = run(capsys, "search", "--scope", "memories", "retries")
    assert "(parent:" not in out
    assert str(world.ws) in err and str(world.org) in err and len(rows(err)) == 2


def test_a_background_run_loads_no_parent(world, capsys, monkeypatch):
    monkeypatch.setenv("MEM_SANDBOX", "1")
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert "(parent:" not in out
    code, _, err = run(capsys, "show", f"m:{world.near.handle}")
    assert code == 1 and "no memory" in err


def test_the_opt_out_loads_no_parent(world, capsys):
    (world.child / ".memory" / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    _, out, _ = run(capsys, "search", "--scope", "memories", "retries")
    assert "(parent:" not in out


def register(world, monkeypatch, **projects):
    data = world.home / "data"
    data.mkdir()
    (data / records.REGISTRY_FILE).write_text(
        json.dumps({name: {"path": str(path)} for name, path in projects.items()}),
        encoding="utf-8",
    )
    monkeypatch.setenv("MEM_DATA", str(data))


def test_a_named_project_is_not_repeated_as_a_parent(world, capsys, monkeypatch):
    register(world, monkeypatch, wsname=world.ws)
    _, out, _ = run(capsys, "search", "--scope", "memories", "--project", "wsname", "retries")
    assert out.count(f"m:{world.near.handle}") == 1
    assert "-- memories (project: wsname) --" in out
    assert "(parent: ws)" not in out and "(parent: org)" in out


def test_all_projects_do_not_repeat_the_parents(world, capsys, monkeypatch):
    register(world, monkeypatch, wsname=world.ws, orgname=world.org)
    _, out, _ = run(capsys, "search", "--scope", "memories", "--all-projects", "retries")
    assert out.count(f"m:{world.near.handle}") == 1 and out.count(f"m:{world.far.handle}") == 1
    assert "(parent:" not in out
