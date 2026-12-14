"""Differential test of the native `mem rules` listing (Task 10g of the Rust port plan).

Same method as `test_curate_cli.py`: a machine (a project, a store with global lessons, a data folder with or without
a digest) is built per store; each case runs the command through `mem-py` and the lone Rust binary on a fresh copy,
and exit code, stdout, stderr and every file are compared. The deferral cases show the binary writes nothing and
hands the call over: a parse error, `--help`, lessons that wait for a short form (Python asks the automatic fill), a
memory file that cannot be read. `--unread` and `--read` are compared in `test_rules_read_cli.py`.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from parity import rules_store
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
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

UNREADY = ("broken-1", "noshort-1", "badshort-1")


def build(
    root: Path, builder: Callable[[Path, Path], None], *, drop: tuple[str, ...] = UNREADY
) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project, global_ = machine.project / ".memory", machine.store / "memories"
    global_.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    builder(project, global_)
    for handle in drop:
        (global_ / f"{handle}.md").unlink(missing_ok=True)
    return machine


def digest(mode: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        if mode is not None:
            rules_store.write_digest(
                work / "home" / "data", work / "home" / "store" / "memories", mode
            )

    return setup


@pytest.fixture(scope="module")
def stores(tmp_path_factory) -> dict[str, Machine]:
    return {
        "layouts": build(tmp_path_factory.mktemp("rules-layouts"), rules_store.layouts_store),
        "big": build(tmp_path_factory.mktemp("rules-big"), rules_store.big_store),
        "unready": build(
            tmp_path_factory.mktemp("rules-unready"), rules_store.layouts_store, drop=("broken-1",)
        ),
        "raw": build(tmp_path_factory.mktemp("rules-raw"), rules_store.layouts_store, drop=()),
        "empty": build(tmp_path_factory.mktemp("rules-empty"), lambda _p, _g: None),
    }


NATIVE = [
    [],
    ["--layout", "flat"],
    ["--layout", "grouped"],
    ["--layout", "digest"],
    ["--more"],
    ["--more", "api design"],
    ["--more", "other"],
    ["--more", "solo", "--layout", "grouped"],
    ["--more", "nothing-here"],
    ["--layout", "digest", "--more"],
]
STORES = [
    ("layouts", None),
    ("layouts", "fresh"),
    ("layouts", "partial"),
    ("big", None),
    ("big", "fresh"),
    ("big", "long-headings"),
    ("big", "broken"),
    ("layouts", "empty"),
    ("empty", None),
]


@pytest.mark.parametrize("args", NATIVE, ids=[" ".join(a) or "plain" for a in NATIVE])
@pytest.mark.parametrize("store", STORES, ids=[f"{s}-{d}" for s, d in STORES])
def test_the_rules_are_printed_as_python_prints_them(args, store, lone, stores, tmp_path):
    name, mode = store
    [(code, out, err)] = compare(
        lone, stores[name], tmp_path, [Call(["rules", *args])], digest(mode)
    )
    assert code == 0
    assert out.strip()
    assert not err


FORMS = [
    ["--mor"],
    ["--more=api design"],
    ["--mor=api design"],
    ["--more", "--more"],
    ["--more", "", "--layout", "grouped"],
    ["--more", "api design", "--more", "other"],
    ["--lay", "grouped"],
    ["--layout=digest"],
    ["--layout", "flat", "--layout", "grouped"],
    ["--lay=grouped", "--mor"],
    ["--more", "-5"],
    ["--more", "-.5", "--layout", "grouped"],
]


@pytest.mark.parametrize("args", FORMS, ids=[" ".join(a) for a in FORMS])
def test_every_spelling_argparse_accepts_is_read_like_the_full_one(args, lone, stores, tmp_path):
    compare(lone, stores["layouts"], tmp_path, [Call(["rules", *args])], digest("fresh"))


def test_the_blocks_are_all_shown(lone, stores, tmp_path):
    machine = stores["layouts"]
    [(_, plain, _), (_, more, _)] = compare(
        lone, machine, tmp_path, [Call(["rules"]), Call(["rules", "--more"])], digest("fresh")
    )
    for part in (
        "memory: lessons learned",
        "Failed after it loaded:",
        "More lessons (mem rules --more",
    ):
        assert part in plain
    assert "mem show m:<handle> prints a whole lesson." in more
    assert "\tindex only\t" in more


def test_the_environment_picks_the_layout_and_switches_the_rules_off(lone, stores, tmp_path):
    calls = [
        Call(["rules"], env={"MEM_RULES_LAYOUT": "grouped"}),
        Call(["rules"], env={"MEM_RULES_LAYOUT": "digest"}),
        Call(["rules", "--layout", "flat"], env={"MEM_RULES_LAYOUT": "grouped"}),
    ]
    compare(lone, stores["layouts"], tmp_path, calls, digest("fresh"))


@pytest.mark.parametrize(
    "args", [[], ["--more"], ["--more", "api design"]], ids=["plain", "more", "topic"]
)
def test_switched_off_rules_say_so_and_may_have_lessons_that_wait_for_a_short_form(
    args, lone, stores, tmp_path
):
    calls = [Call(["rules", *args], env={"MEM_LOADED_RULES": "off"})]
    [(_, out, _)] = compare(lone, stores["unready"], tmp_path, calls)
    assert "switched off" in out


def test_a_store_root_and_a_folder_outside_the_project_are_read_as_python_reads_them(
    lone, stores, tmp_path
):
    machine = stores["layouts"]
    calls = [
        Call(["rules"], where="elsewhere"),
        Call(["--root", str(machine.store), "rules", "--more"]),
    ]
    compare(lone, machine, tmp_path, calls)


# --- what stays with Python -------------------------------------------------------------------------------------


def with_broken_file(work: Path) -> None:
    (work / "home" / "proj" / ".memory" / "broken.md").write_text(
        "no frontmatter\n", encoding="utf-8"
    )


DEFERRED = {
    "unready": ("unready", ["rules"], {}),
    "unready-more": ("unready", ["rules", "--more"], {}),
    "bad-layout": ("layouts", ["rules", "--layout", "wide"], {}),
    "dash-topic": ("layouts", ["rules", "--more", "-1e3"], {}),
    "help": ("layouts", ["rules", "--help"], {}),
    "broken-file": ("layouts", ["rules"], {"setup": with_broken_file}),
    "broken-store": ("raw", ["rules"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, stores, tmp_path
):
    name, args, options = DEFERRED[case]
    machine = stores[name]
    setup = options.get("setup", digest(None))
    calls = [Call(args, env=options.get("env", {}))]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
