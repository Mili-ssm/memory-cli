"""The read scope of a sandboxed session (`MEM_SANDBOX=1`), native against Python, for the read commands.

A sandboxed session reads only the project's own `.memory/`: no linked store folder (`locations.linked`), no parents
(`parents.find_parents`), no children (`children.find_children`). The machine here has every one of them, so the
narrowing changes what a command prints: a control case proves the same call without the sandbox shows the other
folders, and each sandboxed call must print what Python prints with a lone binary (no `mem-py` beside it: a hand-over
fails). `MEM_PROJECT_ID` names the link so that no run writes the registry.
"""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity import matching_store, memory_search_store, rules_store
from parity.install_world import build_install
from parity.write_cli_world import LAUNCHER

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


def run(
    command: list[str], machine, args: list[str], extra: dict[str, str], cwd: Path | None = None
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
        env=env | extra,
        cwd=cwd or machine.project,
        check=False,
        timeout=120,
    )
    return done.returncode, done.stdout.decode(), done.stderr.decode()


def python(machine, args, extra, cwd=None):
    return run([str(LAUNCHER)], machine, args, extra, cwd)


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
        assert run(beside, machine, CALLS[name], extra) == expected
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


@pytest.mark.skipif(os.name == "nt", reason="native stats needs the POSIX installation lookup")
@pytest.mark.parametrize("extra", [SANDBOX, SANDBOX | LINK], ids=["plain", "linked"])
def test_sandboxed_stats_count_the_projects_own_memories(installed, machine, extra):
    env = extra | {"PYTHONPATH": str(installed.site)}
    expected = python(machine, ["stats"], env)
    assert expected[0] == 0, expected
    found = run(installed.mem, machine, ["stats"], env)
    assert found == expected


@pytest.mark.skipif(os.name == "nt", reason="native stats needs the POSIX installation lookup")
@pytest.mark.parametrize("extra", [{}, LINK], ids=["plain", "linked"])
def test_the_sandbox_changes_what_stats_counts(installed, machine, extra):
    """The control: unsandboxed, stats counts the parents' or the link's memories too, and the binary matches."""
    env = {"PYTHONPATH": str(installed.site)}
    wide = python(machine, ["stats"], env | extra)
    narrow = python(machine, ["stats"], env | extra | SANDBOX)
    assert wide[0] == 0, wide
    assert wide != narrow
    assert run(installed.mem, machine, ["stats"], env | extra | SANDBOX) == narrow
