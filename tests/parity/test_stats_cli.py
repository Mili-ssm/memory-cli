"""Differential test of the native `mem stats` against the Python launcher (Task 12st of the Rust port plan).

One machine (a project, a store with `mem-store.yaml`, a data folder) is built once; each case sets up a copy, runs the
command through `mem-py` and through the Rust binary, and compares exit code, stdout, stderr and every file. The
native cases run a binary whose installation stub (`mem-py`) exits 97, so a deferral shows as that exit code; the
deferral cases check that the binary wrote nothing (files and folders as before) and handed the call over.

Native: the default counts and `--orphans [PATH...]` (`--orphans` on POSIX only). Python's: `--help` (clap words it differently), `PATH` without `--orphans` (argparse prints
the usage of `mem`), abbreviations and `=` forms, protocol and clock environments, a store that is not a
folder or whose path pathlib would write differently (on Windows, any `/`), a synthesis or a topics file Python words an error for.
"""

from __future__ import annotations

import os
import shutil
from typing import TYPE_CHECKING

import pytest
from parity.install_world import DEFERRED, build_install
from parity.rules_store import day, write
from parity.usage_parity import handed_over, parser_exit
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)
from support.paths import FIXTURE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.install_world import Install

pytestmark = pytest.mark.slow

orphans_native = pytest.mark.skipif(
    os.name == "nt",
    reason="`stats --orphans` goes to Python on Windows, which words hub paths its own way",
)


# in the platform's spelling: on Windows the binary hands a root written with `/` to Python, which prints it with `\`
RELATIVE_STORE = os.path.join("..", "store")


@pytest.fixture(scope="module")
def installed(mem_binary, tmp_path_factory) -> Install:
    return build_install(tmp_path_factory.mktemp("stats-install"), mem_binary)


@pytest.fixture(scope="module")
def native(installed) -> list[str]:
    return installed.mem


@pytest.fixture(scope="module")
def machine(installed, tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("stats-cli"))
    machine.env = pinned_env(machine) | {"PYTHONPATH": str(installed.site)}
    init_project(machine)
    (machine.store / "memories").mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    return machine


def fields(claim: str, **extra: object) -> dict[str, object]:
    base: dict[str, object] = {"kind": "lesson", "claim": claim, "created": day(-5), "observed": 2}
    return base | {"status": "active"} | extra


def store(work: Path) -> Path:
    return work / "home" / "store"


def notes(work: Path) -> None:
    shutil.copytree(FIXTURE, store(work), dirs_exist_ok=True)


def memories(work: Path) -> None:
    project = work / "home" / "proj" / ".memory"
    write(project, "plain", **fields("A plain lesson"))
    write(project, "cold", **fields("Ended a month ago", valid_until=day(-30)))
    write(project, "refuted", **fields("A refuted claim", status="refuted", refuted=day(-4)))
    write(project, "unreadable", kind="lesson")
    memories_folder = store(work) / "memories"
    write(memories_folder, "g-plain", **fields("A global lesson"))
    write(memories_folder, "g-forgotten", **fields("A global one", status="forgotten"))
    write(
        memories_folder,
        "g-quarantined",
        **fields("Not corroborated", origin="transcript", sources=["session s9"]),
    )


def both(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def put(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def usage_log(content: bytes | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        log = work / "home" / "data" / "usage" / "log.jsonl"
        if content is None:
            log.mkdir(parents=True)  # a log that cannot be read counts none
        else:
            log.parent.mkdir(parents=True)
            log.write_bytes(content)

    return setup


NOTE = (
    "---\nclaim: A claim\ntopics: [computing]\nconfidence: low\nlevel: basic\norigin: experience\n"
    "updated: 2026-11-07\n---\n\n## Claim\n\nx {links}\n"
)
SYNTHESIS = (
    "---\ntitle: One\ntopics: [computing]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n"
    "## Summary\n\nShort.\n\n## Part A\n\nIt works. [N](../knowledge/computing/attention-replaces-recurrence.md)\n\n"
    "Sources: [N](../knowledge/computing/attention-replaces-recurrence.md)\n\n## Part B\n\nPlain.\n"
)

COUNTS = {
    "empty": None,
    "notes": notes,
    "memories": memories,
    "notes-and-memories": both(notes, memories),
    "an-orphan-and-a-linked-note": both(
        notes,
        put("knowledge/computing/loner.md", NOTE.format(links="")),
        put("knowledge/biology/linker.md", NOTE.format(links="[a](../computing/loner.md)")),
    ),
    "links-in-code-and-folders-and-self": both(
        notes,
        put(
            "knowledge/computing/a.md",
            NOTE.format(links="[self](a.md) `[b](b.md)` [dir](../../research)"),
        ),
        put("knowledge/computing/b.md", NOTE.format(links="[gone](nowhere.md) [c](<c d.md>)")),
        put("knowledge/computing/c d.md", NOTE.format(links="")),
        put("docs/page.md", "[b](../knowledge/computing/b.md)\n"),
    ),
    "syntheses": both(notes, put("syntheses/one.md", SYNTHESIS)),
    "unreadable-and-odd-notes": both(
        notes,
        put("knowledge/computing/no-frontmatter.md", "just text, ünïcode ✓\n"),
        put("knowledge/computing/crlf.md", NOTE.format(links="").replace("\n", "\r\n")),
    ),
    "topics-missing": both(notes, lambda work: (store(work) / "topics.yaml").unlink()),
    "topics-not-a-mapping": both(notes, put("topics.yaml", "- a\n- b\n")),
    "topics-not-utf8": both(notes, put("topics.yaml", b"a: \xff\n")),
    "topics-with-a-yaml-error": both(notes, put("topics.yaml", "a: [\n")),
    "topics-with-a-duplicate-topic": both(notes, put("topics.yaml", "a: {}\na: {}\n")),
    "usage-log": both(notes, usage_log(b'{"a": 1}\n{"b": 2}\n{"c": 3}')),
    "usage-log-empty": usage_log(b""),
    "usage-log-unreadable": usage_log(None),
}


@pytest.mark.parametrize("name", list(COUNTS))
def test_the_counts_are_what_python_prints(name, native, machine, tmp_path):
    [(code, out, err)] = compare(native, machine, tmp_path, [Call(["stats"])], COUNTS[name])
    assert (code, err) == (0, "")
    assert out.startswith(f"store: {os.path.join('WORK', 'home', 'store')} (from MEM_STORE)\n")


def test_the_memory_line_counts_live_dead_and_quarantined(native, machine, tmp_path):
    [(_, out, _)] = compare(native, machine, tmp_path, [Call(["stats"])], both(notes, memories))
    assert "memories: 1 live project, 1 live global (4 dead)\n" in out


@pytest.mark.parametrize(
    ("args", "where"),
    [
        (["--root", RELATIVE_STORE, "stats"], "project"),
        (["stats"], "elsewhere"),
        ([f"--root={RELATIVE_STORE}", "stats"], "project"),
    ],
    ids=["root-option", "outside-a-project", "root-joined"],
)
def test_where_the_call_comes_from_does_not_change_the_text(args, where, native, machine, tmp_path):
    calls = [Call(args, where=where)]
    [(code, out, _)] = compare(native, machine, tmp_path, calls, both(notes, memories))
    assert code == 0
    assert "(from --root)" in out or "(from MEM_STORE)" in out


ORPHAN_ARGS = {
    "all": ["stats", "--orphans"],
    "abbreviation": ["stats", "--orph"],
    "a-folder": ["stats", "--orphans", "knowledge"],
    "two-paths": ["stats", "--orphans", "knowledge/computing/loner.md", "literature"],
    "paths-before-the-flag": ["stats", "knowledge", "--orphans"],
    "the-store": ["stats", "--orphans", "."],
    "a-missing-path": ["stats", "--orphans", "nowhere"],
    "outside-the-hub": ["stats", "--orphans", "/"],
}


@orphans_native
@pytest.mark.parametrize("name", list(ORPHAN_ARGS))
def test_the_orphans_are_what_python_prints(name, native, machine, tmp_path):
    setup = both(
        *[COUNTS["links-in-code-and-folders-and-self"]],
        put("knowledge/computing/loner.md", NOTE.format(links="")),
    )
    [(code, out, err)] = compare(native, machine, tmp_path, [Call(ORPHAN_ARGS[name])], setup)
    assert code == (2 if name in {"a-missing-path", "outside-the-hub"} else 0)
    assert (code == 2) == err.startswith("mem: no such file or folder in the hub")
    assert code == 0 or not out


@pytest.mark.parametrize(
    "args",
    [pytest.param(["stats", "--orphans"], marks=orphans_native), ["stats"]],
    ids=["orphans", "counts"],
)
def test_a_relative_root_compares_links_as_python_does(args, native, machine, tmp_path):
    # from `docs/` the link climbs out of the store and back in: the unresolved root keeps the `..`, abspath would not
    setup = both(
        notes,
        put("docs/page.md", "[b](../../../home/store/knowledge/computing/b.md)\n"),
        put("knowledge/computing/b.md", NOTE.format(links="")),
    )
    calls = [Call(["--root", RELATIVE_STORE, *args], where="project")]
    [(code, out, err)] = compare(native, machine, tmp_path, calls, setup)
    assert (code, err) == (0, "")
    if "--orphans" in args:
        assert "knowledge/computing/b.md\n" in out


def lone_run(command, machine, tmp_path, args, setup=None, **env):
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    return execute(command, machine, work, [Call(args, env=env)])[0], work


DEFERRALS = {
    "help": (["stats", "--help"], {}, None),
    "short-help": (["stats", "-h"], {}, None),
    "path-on-both-sides": (["stats", "a", "--orphans", "b"], {}, notes),
    "joined-value": (["stats", "--orphans=1"], {}, notes),
    "unknown-option": (["stats", "--bogus"], {}, notes),
    "broken-synthesis": (["stats"], {}, both(notes, put("syntheses/bad.md", "no frontmatter\n"))),
}


@pytest.mark.parametrize("spelled", ["WORK/home/store/", "WORK/home/store"])
def test_a_store_spelled_with_slashes_is_counted(spelled, native, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    env = {"MEM_STORE": spelled.replace("WORK", str(tmp_path / "m"))}
    [(code, out, err)] = execute(native, machine, work, [Call(["stats"], env=env)])
    assert code == 0 and out.startswith("store: "), (code, err)


def test_a_path_without_orphans_is_a_usage_error(native, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    before = snapshot(work)
    [(code, out, err)] = execute(native, machine, work, [Call(["stats", "a"])])
    assert (code, out) == (2, "") and "--orphans" in err, err
    assert snapshot(work) == before


@pytest.mark.parametrize("name", list(DEFERRALS))
def test_a_call_python_must_answer_is_handed_over_before_anything_is_written(
    name, native, machine, tmp_path
):
    args, env, setup = DEFERRALS[name]
    env = {key: value.replace("WORK", str(tmp_path / "m")) for key, value in env.items()}
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(native, machine, work, [Call(args, env=env)])
    if name == "broken-synthesis":
        assert code == 0 and out.startswith("store: "), (code, out, err)
    elif parser_exit(args) is None or (code, out) == (DEFERRED, ""):
        assert (code, out) == (DEFERRED, "")
    else:  # a line Python refuses may be answered by the binary itself
        assert handed_over(args, code, err)
    assert snapshot(work) == before


@pytest.mark.parametrize("store", ["nothing", "proj/.git/HEAD"], ids=["missing", "a-file"])
def test_a_store_that_is_no_folder_is_refused_as_python_refuses_it(
    store, native, machine, tmp_path
):
    env = {"MEM_STORE": str(tmp_path / "m" / "home" / store)}
    [(code, out, err)] = compare(native, machine, tmp_path, [Call(["stats"], env=env)])
    assert (code, out) == (2, "") and err.startswith("mem: the store "), err


def test_python_refuses_a_path_without_orphans(machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    [(code, _, err)] = execute([str(LAUNCHER)], machine, work, [Call(["stats", "a"])])
    assert code == 2
    assert err.rstrip().endswith("mem: error: PATH needs --orphans")
