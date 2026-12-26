"""Differential test of the native `mem projects list`, `add` and `remove` against the Python launcher.

One machine (a git project, a store, a data folder) is built once; each case resets a copy, runs the calls through
`mem-py`, resets again and runs the Rust binary: exit code, both streams and every file and folder of the machine
(`projects.json` as bytes) must be equal. The native cases run a binary with no `mem-py` beside it, so a deferral
fails them; the deferral cases show the binary changes nothing and hands the call over. Not native: `list` over a store that holds a link, `~user` paths, `--help`, an
empty name or path, and any word that starts with a dash (the `=` forms and abbreviations are read before dispatch).
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping

pytestmark = pytest.mark.slow

MEMORY = "---\nkind: lesson\nclaim: {}\ncreated: '2026-12-01'\nobserved: 1\nstatus: active\n{}---\n"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("projects-cli"))


def put(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def registered(
    entries: Mapping[str, Mapping[str, object]], raw: str | None = None
) -> Callable[[Path], None]:
    """Setup: `projects.json` holds `entries` (`@` in a path stands for the work folder), or `raw` as it is."""

    def setup(work: Path) -> None:
        text = raw
        if text is None:
            # Paths as Python writes them: `str(Path)` (Windows `\\` throughout, never `/` mixed in)
            held = {
                name: {
                    key: str(Path(str(value).replace("@", str(work)))) if key == "path" else value
                    for key, value in entry.items()
                }
                for name, entry in entries.items()
            }
            text = json.dumps(held, indent=2) + "\n"
        put(work / "home" / "data" / "projects.json", text)

    return setup


def with_memories(folder: str, *claims: str, ended: str | None = None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for number, claim in enumerate(claims):
            until = f"valid_until: '{ended}'\n" if ended else ""
            put(
                work / "home" / folder / ".memory" / f"m{number}.md",
                MEMORY.format(claim, until),
            )

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def folders(*names: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for name in names:
            (work / "home" / name).mkdir(parents=True, exist_ok=True)

    return setup


def native(lone, machine, tmp_path, *calls, setup=None):
    return compare(lone, machine, tmp_path, [Call(c) for c in calls], setup)


def defers(rig, args, setup=None):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    compare(beside, machine, tmp_path, [Call(args)], setup)
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


# --- list ----------------------------------------------------------------------------------------------------------

REGISTRY = {
    "zeta": {"path": "@/home/zeta", "seen": "2026-12-01"},
    "alpha": {"path": "@/home/alpha", "seen": "2026-12-01"},
    "beta": {"path": "@/home/beta", "seen": "2026-12-01", "link": "gone"},
    "gone": {"path": "@/home/not-here", "seen": "2026-12-01"},
    "bare": {"path": "@/home/bare"},
}
LISTED = together(
    registered(REGISTRY),
    folders("zeta", "bare"),
    with_memories("alpha", "one", "two"),
    with_memories("beta", "only"),
)


def test_list_without_a_registry_prints_nothing(lone, machine, tmp_path):
    [(code, out, err)] = native(lone, machine, tmp_path, ["projects", "list"])
    assert (code, out, err) == (0, "", "")


def test_list_prints_one_sorted_row_per_project(lone, machine, tmp_path):
    [(code, out, _)] = native(lone, machine, tmp_path, ["projects", "list"], setup=LISTED)
    assert code == 0
    assert out.replace("\\", "/").splitlines() == [
        "alpha\t2 memories\tWORK/home/alpha",
        "bare\t0 memories\tWORK/home/bare",
        "beta\tunreachable\tWORK/home/beta",
        "gone\tmissing\tWORK/home/not-here",
        "zeta\t0 memories\tWORK/home/zeta",
    ]


def test_list_counts_only_live_memories(lone, machine, tmp_path):
    setup = together(
        registered({"old": {"path": "@/home/old"}}), with_memories("old", "x", ended="2020-01-01")
    )
    [(_, out, _)] = native(lone, machine, tmp_path, ["projects", "list"], setup=setup)
    assert "\t0 memories\t" in out


def test_list_in_a_sandboxed_session_is_the_same(lone, machine, tmp_path):
    call = Call(["projects", "list"], env={"MEM_SANDBOX": "1"})
    compare(lone, machine, tmp_path, [call], LISTED)


def test_list_of_another_root_without_links_is_native(lone, machine, tmp_path):
    native(lone, machine, tmp_path, ["--root", "home/store", "projects", "list"], setup=LISTED)


# --- add and remove ------------------------------------------------------------------------------------------------


def test_add_registers_a_folder_under_its_own_name(lone, machine, tmp_path):
    [(code, out, _)] = native(
        lone, machine, tmp_path, ["projects", "add", "../gamma"], setup=folders("gamma")
    )
    assert code == 0 and out.replace("\\", "/") == "gamma\tWORK/home/gamma\n"


def test_add_expands_a_home_folder_as_python_does(lone, machine, tmp_path):
    native(lone, machine, tmp_path, ["projects", "add", "~/gamma"], setup=folders("gamma"))


def test_add_with_the_name_spelled_as_argparse_reads_it(lone, machine, tmp_path):
    native(
        lone,
        machine,
        tmp_path,
        ["projects", "add", "../gamma", "--name=g"],
        ["projects", "add", "../delta", "--na", "d"],
        setup=folders("gamma", "delta"),
    )


def test_add_with_a_name_in_either_position(lone, machine, tmp_path):
    native(
        lone,
        machine,
        tmp_path,
        ["projects", "add", "../gamma", "--name", "g"],
        ["projects", "add", "--name", "h", "../delta"],
        setup=folders("gamma", "delta"),
    )


def test_add_refreshes_the_entry_a_path_holds_and_keeps_its_other_keys(lone, machine, tmp_path):
    setup = together(
        registered({
            "other": {"path": "@/home/elsewhere"},
            "gamma": {"seen": "2020-01-01", "link": "acme", "path": "@/home/gamma"},
        }),
        folders("gamma"),
    )
    native(lone, machine, tmp_path, ["projects", "add", "../gamma"], setup=setup)


def test_add_with_a_new_name_drops_the_keys_the_old_name_held(lone, machine, tmp_path):
    setup = together(
        registered({"gamma": {"path": "@/home/gamma", "seen": "2020-01-01", "link": "acme"}}),
        folders("gamma"),
    )
    native(lone, machine, tmp_path, ["projects", "add", "../gamma", "--name", "g"], setup=setup)


def test_add_numbers_a_name_another_path_holds(lone, machine, tmp_path):
    setup = together(registered({"gamma": {"path": "@/home/x/gamma"}}), folders("gamma"))
    native(lone, machine, tmp_path, ["projects", "add", "../gamma"], setup=setup)


def test_add_refuses_a_name_another_path_holds(lone, machine, tmp_path):
    setup = together(registered({"g": {"path": "@/home/x"}}), folders("gamma"))
    [(code, out, err)] = native(
        lone, machine, tmp_path, ["projects", "add", "../gamma", "--name", "g"], setup=setup
    )
    assert (code, out) == (2, "") and err.startswith("mem: the name g is taken by ")


def test_add_refuses_a_path_that_is_no_folder(lone, machine, tmp_path):
    [(code, out, err)] = native(lone, machine, tmp_path, ["projects", "add", "../nothing"])
    assert (code, out) == (2, "") and err.endswith("nothing is not a folder.\n")


def test_remove_forgets_a_project_and_touches_nothing_else(lone, machine, tmp_path):
    setup = together(registered(REGISTRY), folders("zeta"))
    native(lone, machine, tmp_path, ["projects", "remove", "zeta"], setup=setup)


def test_remove_refuses_an_unknown_name(lone, machine, tmp_path):
    [(code, out, err)] = native(
        lone, machine, tmp_path, ["projects", "remove", "nope"], setup=registered(REGISTRY)
    )
    assert (code, out) == (2, "")
    assert err == "mem: no project named nope (see mem projects list)\n"


def test_remove_without_a_registry_refuses(lone, machine, tmp_path):
    native(lone, machine, tmp_path, ["projects", "remove", "nope"])


# --- what stays with Python ----------------------------------------------------------------------------------------

BAD_REGISTRIES = {
    "not-json": registered({}, raw="not json"),
    "not-a-mapping": registered({}, raw="[1]\n"),
    "entry-without-path": registered({}, raw='{"a": {"seen": "x"}}\n'),
    "empty-name": registered({"": {"path": "@/home/x"}}),
    "bom": registered({}, raw='\ufeff{"a": {"path": "/x"}}\n'),
    "empty-file": registered({}, raw=""),
    "truncated": registered({}, raw='{"a": {"path": "/x"'),
    "non-string-path": registered({}, raw='{"a": {"path": 5}}\n'),
    "top-level-null": registered({}, raw="null\n"),
}
REFUSED = [
    (verb, why, args)
    for why in BAD_REGISTRIES
    if why != "empty-name"
    for verb, args in (
        ("add", ["projects", "add", "../g"]),
        ("remove", ["projects", "remove", "a"]),
        ("list", ["projects", "list"]),
    )
]


@pytest.mark.parametrize(
    ("why", "args"), [pytest.param(why, args, id=f"{verb}-{why}") for verb, why, args in REFUSED]
)
def test_a_registry_that_cannot_be_used_is_refused_naming_the_file_and_nothing_is_written(
    why, args, lone, machine, tmp_path
):
    setup = together(folders("g"), BAD_REGISTRIES[why])
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args)], setup, refused_naming=["projects.json"]
    )
    assert code == 2 and not out and err.startswith("mem: ")


@pytest.mark.parametrize(
    "args",
    [
        pytest.param(
            ["projects", "list"],
            marks=pytest.mark.skipif(
                sys.platform == "win32",
                reason="`/x` is not absolute on Windows: the binary leaves its printing to Python",
            ),
        ),
        ["projects", "remove", "a"],
        ["projects", "add", "../g"],
    ],
)
def test_a_registry_with_a_nan_is_read_where_python_reads_it(args, lone, machine, tmp_path):
    raw = '{"a": {"path": "/x", "weight": NaN}}\n'
    [(code, _, err)] = native(
        lone, machine, tmp_path, args, setup=together(folders("g"), registered({}, raw=raw))
    )
    assert code == 0 and not err


def test_an_empty_name_is_refused_without_a_write(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    folders("g")(work)
    before = snapshot(work)
    [(code, out, err)] = execute(
        lone, machine, work, [Call(["projects", "add", "../g", "--name", ""])]
    )
    assert (code, out) == (2, "") and "--name must not be empty" in err
    assert snapshot(work) == before


def test_an_empty_path_is_the_working_folder(lone, machine, tmp_path):
    [(code, _, err)] = native(lone, machine, tmp_path, ["projects", "add", ""])
    assert code == 0, err


DEFERRED = {
    "list-over-links": (
        ["projects", "list"],
        together(
            registered(REGISTRY),
            lambda work: put(
                work / "home" / "store" / "projects" / "acme" / "mem-project.yaml",
                "link:\n  remotes:\n  - github.com/acme/app\n  aliases: []\n",
            ),
        ),
    ),
    "no-subcommand": (["projects"], None),
    "add-dash-path": (["projects", "add", "-x"], None),
    "remove-help": (["projects", "remove", "--help"], None),
    "list-extra": (["projects", "list", "x"], None),
    "add-empty-name-registry": (["projects", "add", "../g"], BAD_REGISTRIES["empty-name"]),
    "remove-empty-name-registry": (["projects", "remove", "a"], BAD_REGISTRIES["empty-name"]),
}


ANSWERED = {
    "list-over-links": (0, "alpha\tmissing"),
    "add-empty-name-registry": (2, "a project registered under an empty name"),
    "remove-empty-name-registry": (2, "a project registered under an empty name"),
}


@pytest.mark.parametrize("case", sorted(DEFERRED))
def test_what_the_binary_leaves_to_python(case, lone, beside, machine, tmp_path):
    args, setup = DEFERRED[case]
    setup = together(folders("g"), setup) if setup else folders("g")
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, setup)
