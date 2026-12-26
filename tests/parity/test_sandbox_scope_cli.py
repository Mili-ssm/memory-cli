"""The read scope of a sandboxed session (`MEM_SANDBOX=1`), native against Python, for the read commands and the
handle-based writes (confirm, observe, forget, refute, restore, move, distinct, supersede, merge, triage, memory
edit). The writes run on their own machine (`sandbox_scope_world`) and are compared on exit code, output and every
file they write; a sandboxed session also writes no registry.

A sandboxed session reads only the project's own `.memory/`: no linked store folder (`locations.linked`), no parents
(`parents.find_parents`), no children (`children.find_children`). The machine here has every one of them, so the
narrowing changes what a command prints: a control case proves the same call without the sandbox shows the other
folders, and each sandboxed call must print what Python prints with a lone binary (no `mem-py` beside it: a hand-over
fails). `MEM_PROJECT_ID` names the link so that no run writes the registry.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity import matching_store, memory_search_store, rules_store
from parity import sandbox_scope_world as world
from parity.install_world import build_install
from parity.write_cli_world import LAUNCHER, Call, compare, execute, reset

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

REMOTE = "github.com/acme/demo"
OWN, PARENT, LINKED, CHILD = "probe-4-", "probe-2-", "probe-9-", "probe-10-"
SANDBOX = {"MEM_SANDBOX": "1"}
LINK = {"MEM_PROJECT_ID": "demo"}
CALLS = {
    "memories": ["memories", "--names", "--limit", "400"],
    "memories-all": ["memories", "--all", "--names", "--limit", "400"],
    "memories-dead": ["memories", "--dead", "--names", "--limit", "400"],
    "lifetimes": ["lifetimes"],
    "show": ["show", "m:probe-4-00"],
    "search": ["search", "lifetime probe", "--scope", "memories", "--handles", "--limit", "400"],
    "search-children": [
        *("search", "lifetime probe", "--scope", "memories", "--handles", "--children"),
        *("--limit", "400"),
    ],
}


@pytest.fixture(scope="module")
def machine(tmp_path_factory):
    built = memory_search_store.build(
        tmp_path_factory.mktemp("sandbox-scope") / "machine", user_settings=False, broken=False
    )
    memory_search_store.link_folder(built.store, "demo", [REMOTE], seed=9)
    memory_search_store.set_remote(built.project, f"https://{REMOTE}.git")
    return built


@pytest.fixture(scope="module")
def rules_machine(tmp_path_factory):
    """The machine with lessons that need no short form in the project and the store (Python fills the others)."""
    built = memory_search_store.build(
        tmp_path_factory.mktemp("sandbox-scope-rules") / "machine",
        user_settings=False,
        broken=False,
    )
    project, global_ = built.project / ".memory", built.store / "memories"
    for folder in (project, global_):
        for stale in folder.glob("*.md"):
            stale.unlink()
    rules_store.layouts_store(project, global_)
    for handle in rules_store_unready():
        (global_ / f"{handle}.md").unlink(missing_ok=True)
    memory_search_store.link_folder(built.store, "demo", [REMOTE], seed=9)
    memory_search_store.set_remote(built.project, f"https://{REMOTE}.git")
    return built


def rules_store_unready() -> tuple[str, ...]:
    return ("broken-1", "noshort-1", "badshort-1")


@pytest.fixture(scope="module")
def installed(mem_binary, tmp_path_factory):
    """A wheel-style installation for `stats`, which reads the scripts beside the interpreter; its `mem-py` exits 97."""
    return build_install(tmp_path_factory.mktemp("sandbox-scope-install"), mem_binary)


def run(  # ruff: ignore[too-many-arguments] - the call, its environment, folder and input
    command: list[str],
    machine,
    args: list[str],
    extra: dict[str, str],
    cwd: Path | None = None,
    *,
    stdin: bytes = b"",
):
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
    }
    done = subprocess.run(
        [*command, *args],
        capture_output=True,
        input=stdin,
        env=env | extra,
        cwd=cwd or machine.project,
        check=False,
        timeout=120,
    )
    return done.returncode, done.stdout.decode(), done.stderr.decode()


def python(machine, args, extra, cwd=None, stdin=b""):
    return run([str(LAUNCHER)], machine, args, extra, cwd, stdin=stdin)


@pytest.mark.parametrize("name", CALLS)
def test_a_sandboxed_read_prints_what_python_prints(name, lone, machine):
    for extra in (SANDBOX, SANDBOX | LINK):
        expected = python(machine, CALLS[name], extra)
        assert run(lone, machine, CALLS[name], extra) == expected
        assert expected[0] == 0, expected


@pytest.mark.parametrize("name", ["memories", "memories-all", "search", "search-children"])
def test_a_sandboxed_listing_holds_only_the_projects_own_memories(name, machine):
    """The narrowing is real here: the same call without the sandbox reads the link, the parents and the children."""
    _, narrow, _ = python(machine, CALLS[name], SANDBOX | LINK)
    _, wide, _ = python(machine, CALLS[name], LINK)
    assert OWN not in wide  # a linked project reads the store folder, not `.memory/`
    assert LINKED in wide
    assert OWN in narrow
    assert not any(other in narrow for other in (PARENT, LINKED, CHILD))
    if name == "search-children":
        assert CHILD in wide


def test_a_sandboxed_parent_and_child_are_dropped(machine):
    """Without a link the parents and children still show unsandboxed, and a sandbox drops them."""
    _, wide, _ = python(machine, CALLS["search-children"], {})
    _, narrow, _ = python(machine, CALLS["search-children"], SANDBOX)
    assert PARENT in wide
    assert CHILD in wide
    assert not any(other in narrow for other in (PARENT, CHILD))


@pytest.mark.parametrize("name", ["memories", "search-children", "lifetimes"])
def test_only_the_value_1_sandboxes(name, beside, machine):
    """Not sandboxed, a linked project is the unfinished business of the binary (it may hand over)."""
    for value in ("0", "", "true"):
        extra = {"MEM_SANDBOX": value} | LINK
        expected = python(machine, CALLS[name], extra)
        code, out, err = run(beside, machine, CALLS[name], extra)
        assert (code, out) == expected[:2], err
        # the binary names a skipped file by a shorter path
        assert ("probe-9-broken.md" in err) == ("probe-9-broken.md" in expected[2]), err
        assert expected != python(machine, CALLS[name], SANDBOX | LINK)


def test_a_project_scope_is_refused_as_python_refuses_it(lone, machine):
    args = ["memories", "--project", "kid-a"]
    expected = python(machine, args, SANDBOX)
    assert expected[0] == 2
    assert run(lone, machine, args, SANDBOX) == expected  # refused natively, no hand-over


def test_sandboxed_rules_read_the_projects_own_lessons(lone, rules_machine):
    args = ["rules", "--layout", "flat"]
    for extra in (SANDBOX, SANDBOX | LINK):
        expected = python(rules_machine, args, extra)
        assert run(lone, rules_machine, args, extra) == expected
        assert expected[0] == 0, expected
    # the control: a linked project reads the store folder, so the sandbox changes the answer
    assert python(rules_machine, args, LINK) != python(rules_machine, args, SANDBOX | LINK)


@pytest.mark.parametrize(
    ("handle", "extra"),
    [("m:probe-2-00", {}), ("m:probe-9-00", LINK)],
    ids=["parent", "linked"],
)
def test_show_of_a_handle_the_sandbox_drops_answers_as_python_does(handle, extra, lone, machine):
    """The handle lives in a parent or the linked folder: found unsandboxed, unknown in the sandbox (Python's line)."""
    args = ["show", handle]
    wide = python(machine, args, extra)
    assert wide[0] == 0, wide
    expected = python(machine, args, SANDBOX | extra)
    assert expected != wide
    assert run(lone, machine, args, SANDBOX | extra) == expected


@pytest.mark.parametrize("extra", [SANDBOX, SANDBOX | LINK], ids=["plain", "linked"])
def test_sandboxed_stats_count_the_projects_own_memories(installed, machine, extra):
    env = extra | {"PYTHONPATH": str(installed.site)}
    expected = python(machine, ["stats"], env)
    assert expected[0] == 0, expected
    found = run(installed.mem, machine, ["stats"], env)
    assert found == expected


@pytest.mark.parametrize("extra", [{}, LINK], ids=["plain", "linked"])
def test_the_sandbox_changes_what_stats_counts(installed, machine, extra):
    """The control: unsandboxed, stats counts the parents' or the link's memories too, and the binary matches."""
    env = {"PYTHONPATH": str(installed.site)}
    wide = python(machine, ["stats"], env | extra)
    narrow = python(machine, ["stats"], env | extra | SANDBOX)
    assert wide[0] == 0, wide
    assert wide != narrow
    assert run(installed.mem, machine, ["stats"], env | extra | SANDBOX) == narrow


# --- the session start ---------------------------------------------------------------------------------------------

STARTS = {
    "session-index": (["session-index"], b""),
    "session-index-list": (["session-index", "--list", "3"], b""),
    "hook-session-index": (["hook", "session-index"], b"{}"),
}


def machine_registry(machine) -> bytes | None:
    path = machine.home / "state" / "agent-memory" / "projects.json"
    return path.read_bytes() if path.is_file() else None


# `hook session-index` hands every Windows call to Python (`needs_python` in rust/mem/src/hooks/hook/session_index.rs),
# a separate Windows port: the lone binary cannot answer it there
NATIVE_STARTS = [
    pytest.param(
        name,
        marks=pytest.mark.skipif(
            os.name == "nt" and name == "hook-session-index",
            reason="hook session-index goes to Python on Windows",
        ),
    )
    for name in STARTS
]


@pytest.mark.parametrize("name", NATIVE_STARTS)
def test_a_sandboxed_session_start_prints_what_python_prints(name, lone, machine):
    """Python caches the day's due counts at its first start, which the binary then reads: the warming call is
    Python's, and the registry stays as it was (a sandboxed session writes none)."""
    args, stdin = STARTS[name]
    for extra in (SANDBOX, SANDBOX | LINK):
        expected = python(machine, args, extra, stdin=stdin)
        before = machine_registry(machine)
        found = run(lone, machine, args, extra, stdin=stdin)
        assert found == expected
        assert expected[0] == 0, expected
        assert machine_registry(machine) == before


@pytest.mark.parametrize("name", STARTS)
def test_the_sandbox_changes_what_a_session_start_reads(name, machine):
    """The control: the linked project's memories and its parents show without the sandbox, not with it."""
    args, stdin = STARTS[name]
    narrow = python(machine, args, SANDBOX | LINK, stdin=stdin)
    wide = python(machine, args, LINK, stdin=stdin)
    assert narrow[1] != wide[1]


# --- the handle-based writes --------------------------------------------------------------------------------------


@pytest.fixture(scope="module")
def writes(tmp_path_factory):
    return world.build(tmp_path_factory.mktemp("sandbox-scope-writes"))


NEW_CLAIM = "A claim of the project, reworded"
REMEMBER = ["remember", "--kind", "lesson", "--claim", "A lesson written in the sandbox"]
OWN_CLAIM = "A lesson of the project itself"
WRITES = {
    "confirm": ([["confirm", "own-lesson"]], 0),
    "observe": ([["observe", "own-lesson"]], 0),
    "confirm-global": ([["confirm", "--global", "g-lesson"]], 0),
    "confirm-by-owner": ([["confirm", "own-transcript", "--by-owner"]], 0),
    "confirm-global-by-owner": ([["confirm", "--global", "g-lesson", "--by-owner"]], 2),
    "refute": ([["refute", "own-lesson", "--because", "stale"]], 0),
    "refute-global": ([["refute", "--global", "g-lesson", "--because", "stale"]], 0),
    "forget-global": ([["forget", "--global", "g-lesson"]], 0),
    "memory-edit-global": ([["memory", "edit", "--global", "g-lesson", "--claim", NEW_CLAIM]], 0),
    "forget-restore": ([["forget", "own-lesson"], ["restore", "own-lesson"]], 0),
    "distinct": ([["distinct", "m:own-lesson", "m:own-two"]], 0),
    "supersede": ([["supersede", "own-lesson", "own-two"]], 0),
    "merge": ([["merge", "own-lesson", "own-two"]], 0),
    "triage-accept": ([["triage", "accept", "--project-scope", "own-pending"]], 0),
    "triage-hold": ([["triage", "hold", "g-pending", "--because", "later"]], 0),
    "memory-edit": ([["memory", "edit", "own-edit", "--claim", NEW_CLAIM]], 0),
    "move-parent": ([["move", "own-lesson", "--to", "parent"]], 2),
    "remember": ([REMEMBER], 0),
    "remember-global": ([[*REMEMBER, "--global"]], 0),
    "remember-transcript": ([[*REMEMBER, "--origin", "transcript", "--source", "session s2"]], 0),
    "remember-duplicate": ([["remember", "--kind", "lesson", "--claim", OWN_CLAIM]], 3),
    "remember-duplicate-linked": (
        [["remember", "--kind", "lesson", "--claim", "A lesson of the linked store folder"]],
        0,
    ),
    "curate": ([["curate"]], 0),
    "curate-project": ([["curate", "--project"]], 0),
    "curate-global": ([["curate", "--global"]], 0),
    "curate-done": ([["curate", "--done"]], 0),
    "move-child": ([["move", "own-lesson", "--to", "child"]], 2),
}
# the handle lives in the linked store folder: found when the session is not sandboxed, unknown (or the pair refused)
# in the sandbox, which Python words and the binary must word alike
# (`restore` needs a logged text, so the forget before it runs first; both are refused in the sandbox)
HIDDEN = {
    "confirm": [["confirm", "linked-lesson"]],
    "confirm-by-owner": [["confirm", "linked-transcript", "--by-owner"]],
    "refute": [["refute", "linked-lesson"]],
    "forget": [["forget", "linked-lesson"]],
    "restore": [["forget", "linked-lesson"], ["restore", "linked-lesson"]],
    "distinct": [["distinct", "m:linked-lesson", "m:linked-two"]],
    "supersede": [["supersede", "linked-lesson", "linked-two"]],
    "merge": [["merge", "linked-lesson", "linked-two"]],
    "triage": [["triage", "accept", "--project-scope", "linked-pending"]],
    "memory-edit": [["memory", "edit", "linked-lesson", "--claim", NEW_CLAIM]],
}


# a parent's or child's record is refused unsandboxed too: a parent's ("belongs to the parent project") reads
# differently in the sandbox, where the handle is unknown; a child's is unknown to these writes either way
RELATED = {
    "refute-parent": [["refute", "parent-lesson"]],
    "forget-parent": [["forget", "parent-lesson"]],
    "supersede-parent": [["supersede", "parent-lesson", "own-lesson"]],
    "merge-parent": [["merge", "parent-lesson", "own-lesson"]],
    "distinct-parent": [["distinct", "m:parent-lesson", "m:own-lesson"]],
    "refute-child": [["refute", "child-lesson"]],
    "forget-child": [["forget", "child-lesson"]],
    "supersede-child": [["supersede", "child-lesson", "own-lesson"]],
    "merge-child": [["merge", "child-lesson", "own-lesson"]],
    "distinct-child": [["distinct", "m:child-lesson", "m:own-lesson"]],
}


def calls_of(args: list[list[str]], extra: dict[str, str], where: str = world.HERE) -> list[Call]:
    return [Call(one, env=extra, where=where) for one in args]


def registry_of(work: Path) -> bytes:
    return (work / "home" / "data" / "projects.json").read_bytes()


def python_run(machine, tmp_path, args: list[list[str]], extra: dict[str, str], where=world.HERE):
    """Python alone on a fresh copy: its results, and the registry file it leaves."""
    work = reset(machine, tmp_path / "control")
    results = execute([str(LAUNCHER)], machine, work, calls_of(args, extra, where))
    return results, registry_of(work)


@pytest.mark.parametrize("name", WRITES)
def test_a_sandboxed_write_writes_what_python_writes(name, lone, writes, tmp_path):
    args, code = WRITES[name]
    results = compare(lone, writes, tmp_path, calls_of(args, SANDBOX))
    assert results[-1][0] == code, results


@pytest.mark.parametrize("name", HIDDEN)
def test_a_handle_the_sandbox_hides_is_refused_as_python_refuses_it(name, beside, writes, tmp_path):
    """The control: without the sandbox the command acts on the linked folder's record. An unknown handle is Python's
    to word (the binary hands it over, as it does unsandboxed), so this runs beside `mem-py`."""
    wide, _ = python_run(writes, tmp_path, HIDDEN[name], {})
    assert wide[-1][0] == 0, wide
    *_, (code, _, err) = compare(beside, writes, tmp_path, calls_of(HIDDEN[name], SANDBOX))
    assert (code, err.startswith("mem: ")) == (2, True)


@pytest.mark.parametrize("name", RELATED)
def test_a_parent_or_child_handle_is_unknown_in_the_sandbox(name, beside, writes, tmp_path):
    wide, _ = python_run(writes, tmp_path, RELATED[name], {})
    assert wide[-1][0] == 2, wide
    results = compare(beside, writes, tmp_path, calls_of(RELATED[name], SANDBOX))
    assert results[-1][0] == 2, results
    if name.endswith("parent"):  # a child is unknown to these writes either way
        assert results[-1] != wide[-1]


@pytest.mark.parametrize("name", ["confirm", "forget-restore", "memory-edit", "triage-accept"])
def test_the_sandbox_changes_which_record_a_linked_project_writes(name, writes, tmp_path):
    """The control: the project's own `.memory/` is not read by a linked project that is not sandboxed."""
    args, _ = WRITES[name]
    narrow, _ = python_run(writes, tmp_path, args, SANDBOX)
    wide, _ = python_run(writes, tmp_path, args, {})
    assert narrow[0][0] == 0, narrow
    assert wide[0][0] != 0, wide


@pytest.mark.parametrize("name", ["confirm", "refute", "memory-edit", "move-parent", "remember"])
def test_a_sandboxed_write_leaves_the_registry_of_projects_alone(name, lone, writes, tmp_path):
    """Python records the project in `projects.json` after a write; a sandboxed session writes no registry."""
    args, _ = WRITES[name]
    before = registry_of(reset(writes, tmp_path / "before"))
    _, wide = python_run(writes, tmp_path, args, {})
    _, narrow = python_run(writes, tmp_path, args, SANDBOX)
    assert narrow == before
    work = reset(writes, tmp_path / "native")
    execute(lone, writes, work, calls_of(args, SANDBOX))
    assert registry_of(work) == before
    if name != "move-parent":  # a refused move registers nothing, sandboxed or not
        assert wide != before


def test_a_body_file_outside_the_readable_folders_is_refused_as_python_refuses_it(
    beside, writes, tmp_path
):
    """Python refuses once its parser accepted the line, so the binary hands such a call over before any write."""
    args = [*REMEMBER, "--body-file", "../outside.md"]
    results = compare(beside, writes, tmp_path, calls_of([args], SANDBOX))
    code, _, err = results[-1]
    assert code == 2
    assert "--body-file is outside the folders this session may read" in err


def test_the_sandbox_hides_the_linked_duplicate_remember_would_refuse(writes, tmp_path):
    """The control: a claim of the linked folder is refused unsandboxed. Python's duplicate check reads no parent or
    child, so those claims are written either way (`remember-duplicate-linked` is the only row that differs)."""
    args, _ = WRITES["remember-duplicate-linked"]
    narrow, _ = python_run(writes, tmp_path, args, SANDBOX)
    wide, _ = python_run(writes, tmp_path, args, {})
    assert narrow[-1][0] == 0, narrow
    assert wide[-1][0] != 0, wide


@pytest.mark.parametrize("name", ["curate", "curate-project", "curate-done"])
def test_the_sandbox_changes_what_curate_reads(name, writes, tmp_path):
    """The control: unsandboxed, a linked project curates the store folder, not its own `.memory/`."""
    args, _ = WRITES[name]
    narrow, _ = python_run(writes, tmp_path, args, SANDBOX)
    wide, _ = python_run(writes, tmp_path, args, {})
    assert narrow[-1][0] == 0, narrow
    assert narrow != wide


# --- settle and project-synthesis -------------------------------------------------------------------------------


SETTLE = {
    "log": ["settle", "log"],
    "log-all": ["settle", "log", "--all"],
    "pending": ["settle", "pending"],
    "pending-json": ["settle", "pending", "--json"],
    "due": ["settle", "due", "--minutes", "0"],
    "undo": ["settle", "undo", "1"],
}


STATE_CLOCK = re.compile(rb'"last_apply": [0-9][0-9.e+-]*')
JUDGED = {
    "old-m": "Cache the build output between runs",
    "new-m": "Cache the build output between runs always",
}
VERDICT = [{"a": "old-m", "b": "new-m", "decision": "merge", "reason": "same lesson"}]


def settled_once(machine, work: Path) -> None:
    """The store is a git repository (so `.gitignore` gets the settle lines) and Python settled one pair, so that
    `undo` has a settling to put back and the logs exist."""
    home = work / "home"
    (home / "store" / ".git").mkdir()
    folder = home / "store" / "memories"
    for name, claim in JUDGED.items():
        (folder / f"{name}.md").write_bytes(world.record(claim).encode("utf-8"))
    state = {"judged": ["old-m"], "last_apply": None, "acked": 0, "offered": None}
    (folder / ".settle-state.json").write_text(json.dumps(state), encoding="utf-8", newline="\n")
    verdicts = home / "verdicts.json"
    verdicts.write_text(json.dumps(VERDICT), encoding="utf-8", newline="\n")
    calls = [Call(["settle", "pending"], where=world.HERE)]
    calls.append(Call(["settle", "apply", "--verdicts", str(verdicts)], where=world.HERE))
    done = execute([str(LAUNCHER)], machine, work, calls)
    assert [code for code, _, _ in done] == [0, 0], done
    verdicts.unlink()


@pytest.mark.parametrize("name", SETTLE)
def test_a_sandboxed_settle_answers_what_python_answers(name, lone, writes, tmp_path):
    """`settle` works on the global memories, which the sandbox does not narrow: the answer is the same as without
    the sandbox (the files are compared by the next test)."""
    args = [["settle", "pending"], SETTLE[name]]
    wide, _ = python_run(writes, tmp_path, args, {})
    expected, _ = python_run(writes, tmp_path, args, SANDBOX)
    found = execute(lone, writes, reset(writes, tmp_path / "native"), calls_of(args, SANDBOX))
    assert found == expected == wide


@pytest.mark.parametrize("name", SETTLE)
def test_a_sandboxed_settle_writes_what_python_writes(name, lone, writes, tmp_path):
    args = [["settle", "pending"], SETTLE[name]]

    def setup(work: Path) -> None:
        settled_once(writes, work)

    calls = calls_of(args, SANDBOX)
    results = compare(lone, writes, tmp_path, calls, setup, mask_files=STATE_CLOCK)
    assert results[0][0] == 0, results


PROJECT_PART = ["project-synthesis", "add", "plans", "The plan", "--paths", "src/a.py"]
PART_BODY = "What the plan says.\n"


def with_body(work: Path) -> None:
    (work / "home" / world.HERE / "src").mkdir()
    (work / "home" / world.HERE / "src" / "a.py").write_bytes(b"x = 1\n")
    (work / "home" / world.HERE / "body.txt").write_bytes(PART_BODY.encode("utf-8"))


def part_files(work: Path) -> list[str]:
    return sorted(
        path.relative_to(work).as_posix()
        for path in work.rglob("*")
        if "plans" in path.name and ".git" not in path.parts
    )


def test_a_sandboxed_project_part_is_written_where_python_writes_it(lone, writes, tmp_path):
    args = [*PROJECT_PART, "--body-file", "body.txt"]
    results = compare(lone, writes, tmp_path, calls_of([args], SANDBOX), with_body)
    assert results[-1][0] == 0, results


def test_a_sandboxed_project_part_reads_standard_input(lone, writes, tmp_path):
    args = [*PROJECT_PART, "--body-file", "-"]
    call = Call(args, env=SANDBOX, where=world.HERE, stdin=PART_BODY)
    results = compare(lone, writes, tmp_path, [call], with_body)
    assert results[-1][0] == 0, results


def test_the_sandbox_changes_where_a_linked_project_keeps_its_part(writes, tmp_path):
    """The control: unsandboxed, the part goes to the linked store folder; sandboxed, to the project's `.memory/`."""
    args = [*PROJECT_PART, "--body-file", "body.txt"]
    found = {}
    for label, extra in (("narrow", SANDBOX), ("wide", {})):
        work = reset(writes, tmp_path / label)
        with_body(work)
        results = execute([str(LAUNCHER)], writes, work, calls_of([args], extra))
        assert results[-1][0] == 0, results
        found[label] = part_files(work)
    assert found["narrow"] != found["wide"]
    assert any("proj/.memory" in path for path in found["narrow"]), found
    assert any("projects/demo" in path for path in found["wide"]), found


def test_a_project_part_body_outside_the_readable_folders_is_refused_as_python_refuses_it(
    lone, writes, tmp_path
):
    args = [*PROJECT_PART, "--body-file", "../outside.md"]
    results = compare(lone, writes, tmp_path, calls_of([args], SANDBOX))
    code, _, err = results[-1]
    assert code == 2
    assert "--body-file is outside the folders this session may read" in err
