"""Differential test of the native `mem rules` listing (Task 10g of the Rust port plan).

Same method as `test_curate_cli.py`: a machine (a project, a store with global lessons, a data folder with or without
a digest) is built per store; each case runs the command through `mem-py` and the lone Rust binary on a fresh copy,
and exit code, stdout, stderr and every file are compared. The deferral cases show the binary writes nothing and
hands the call over: a parse error, `--help`, a fill attempts count beyond 64 bits, a memory file that cannot be
read. The line about lessons that wait for a short form is native: who writes it is read from the fill attempts, the
tracked files and the lessons' weight, never from a model. `--unread` and `--read` are compared in `test_rules_read_cli.py`.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity import rules_store
from parity.refusals_w2a import refused_natively
from parity.usage_parity import handed_over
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


def only_unready(_project: Path, global_: Path) -> None:
    """Nothing loads: the only lessons are two established ones without a valid short form."""
    rules_store.write(global_, "noshort-1", **rules_store.lesson("No short form", None))
    rules_store.write(global_, "badshort-1", **rules_store.lesson("Bad short form", "two\nlines"))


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
        "unready-one": build(
            tmp_path_factory.mktemp("rules-unready-one"),
            rules_store.layouts_store,
            drop=("broken-1", "badshort-1"),
        ),
        "unready-only": build(tmp_path_factory.mktemp("rules-unready-only"), only_unready, drop=()),
        "unready-one-only": build(
            tmp_path_factory.mktemp("rules-unready-one-only"), only_unready, drop=("badshort-1",)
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


# --- the lessons that wait for a short form: who writes it ---------------------------------------------------------

GLOBAL_CLAIMS = {"noshort-1": "No short form", "badshort-1": "Bad short form"}


def write_attempts(work: Path, lessons: dict[str, object]) -> None:
    folder = work / "home" / "data" / "corroborate"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "fill-attempts.json").write_text(
        json.dumps({"lessons": lessons}), encoding="utf-8", newline="\n"
    )


def gave_up(
    key: str, claim: str, count: object = 2, digest: str | None = None
) -> dict[str, object]:
    sha = digest or hashlib.sha256(claim.encode()).hexdigest()
    return {key: {"digest": sha, "count": count}}


def project_key(work: Path) -> str:
    return hashlib.sha1(str((work / "home" / "proj").resolve()).encode()).hexdigest()[:12]


def attempts_for(*handles: str, count: object = 2, stale: bool = False) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        lessons: dict[str, object] = {}
        for handle in handles:
            claim = GLOBAL_CLAIMS[handle]
            lessons |= gave_up(f"g:{handle}", claim, count, "stale" if stale else None)
        write_attempts(work, lessons)

    return setup


def project_lessons(work: Path) -> None:
    """Project lessons without a short form: strong and unconfirmed, plain, confirmed, and one git tracks."""
    folder = work / "home" / "proj" / ".memory"
    for handle, claim, extra in (
        ("pu-strong", "Strong unconfirmed", {"weight": "strong"}),
        ("pu-plain", "Plain project lesson", {}),
        (
            "pu-confirmed",
            "Confirmed strong",
            {"weight": "strong", "owner_confirmed": rules_store.day(-2)},
        ),
        ("pu-tracked", "Tracked by git", {}),
        ("pu-bad", "Bad project short", {"short": "x" * 400}),
    ):
        short = extra.pop("short", None)
        fields = rules_store.lesson(claim, short, projects=1, sessions=3, **extra)
        rules_store.write(folder, handle, **fields)
    subprocess.run(
        ["git", "-C", str(work / "home" / "proj"), "add", ".memory/pu-tracked.md"],
        check=True,
        capture_output=True,
    )


def project_with_attempts(*handles: str) -> Callable[[Path], None]:
    claims = {"pu-plain": "Plain project lesson", "pu-bad": "Bad project short"}

    def setup(work: Path) -> None:
        project_lessons(work)
        key = project_key(work)
        lessons: dict[str, object] = {}
        for handle in handles:
            lessons |= gave_up(f"{key}:{handle}", claims[handle])
        write_attempts(work, lessons)

    return setup


def malformed(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "data" / "corroborate"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "fill-attempts.json").write_text(text, encoding="utf-8", newline="\n")

    return setup


UNREADY_CASES = {
    "no-attempts": ("unready", None, "project"),
    "all-given-up": ("unready", attempts_for("noshort-1", "badshort-1"), "project"),
    "one-given-up": ("unready", attempts_for("noshort-1"), "project"),
    "one-attempt": ("unready", attempts_for("noshort-1", "badshort-1", count=1), "project"),
    "stale-claim": ("unready", attempts_for("noshort-1", "badshort-1", stale=True), "project"),
    "bool-count": ("unready", attempts_for("noshort-1", count=True), "project"),
    "float-count": ("unready", attempts_for("noshort-1", count=2.0), "project"),
    "broken-file": ("unready", malformed("{"), "project"),
    "list-file": ("unready", malformed("[]"), "project"),
    "single": ("unready-one", None, "project"),
    "single-given-up": ("unready-one", attempts_for("noshort-1"), "project"),
    "project-lessons": ("unready", project_lessons, "project"),
    "project-given-up": ("unready", project_with_attempts("pu-plain", "pu-bad"), "project"),
    "no-project": ("unready", project_with_attempts("pu-plain"), "elsewhere"),
}


# (the call, whether nothing else loads): `--more` always prints the line, the plain call only where no rule loads
UNREADY_CALLS = [
    (["rules"], False),
    (["rules"], True),
    (["rules", "--more"], False),
    (["rules", "--more"], True),
]


@pytest.mark.parametrize(
    "call", UNREADY_CALLS, ids=lambda c: f"{' '.join(c[0])}-{'alone' if c[1] else 'among'}"
)
@pytest.mark.parametrize("case", list(UNREADY_CASES))
def test_the_line_about_lessons_without_a_short_form_says_who_writes_it(
    case, call, lone, stores, tmp_path
):
    args, only = call
    name, setup, where = UNREADY_CASES[case]
    machine = stores[f"{name}-only" if only else name]
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(args, where=where)], setup)
    if len(args) > 1 or only:
        assert "established lesson" in out


# --- what stays with Python -------------------------------------------------------------------------------------


def with_broken_file(work: Path) -> None:
    (work / "home" / "proj" / ".memory" / "broken.md").write_text(
        "no frontmatter\n", encoding="utf-8"
    )


def huge_count(work: Path) -> None:
    write_attempts(work, gave_up("g:noshort-1", "No short form", count=1e30))


DEFERRED = {
    "count-beyond-64-bits": ("unready", ["rules"], {"setup": huge_count}),
    "count-beyond-64-bits-more": ("unready", ["rules", "--more"], {"setup": huge_count}),
    "bad-layout": ("layouts", ["rules", "--layout", "wide"], {}),
    "help": ("layouts", ["rules", "--help"], {}),
    "broken-file": ("layouts", ["rules"], {"setup": with_broken_file}),
    "broken-store": ("raw", ["rules"], {}),
}


def test_a_topic_that_looks_like_an_option_is_refused(lone, stores, tmp_path):
    calls = [Call(["rules", "--more", "-1e3"])]
    refused_natively(lone, stores["layouts"], tmp_path, calls, ["--more -1e3"], digest(None))


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, stores, tmp_path
):
    name, args, options = DEFERRED[case]
    machine = stores[name]
    setup = options.get("setup", digest(None))
    calls = [Call(args, env=options.get("env", {}))]
    if case.startswith(("count-beyond", "broken-")):
        # a count no run can have written counts as given up; what is wrong with a skipped file has its own words
        work = reset(machine, tmp_path / "lone")
        setup(work)
        [(code, out, err)] = execute(lone, machine, work, calls)
        assert code == 0 and out and "mem-py" not in err, (out, err)
        if case.startswith("broken-"):
            assert "broken" in err and str(work) not in err, err
        if case == "count-beyond-64-bits-more":
            assert "1 needs curation" in out + err, (out, err)
        return
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)
