"""Differential test of the native `mem synthesis add` with the note options (a section added together with its
knowledge note), Task E1 of the Rust port.

Same method as `test_synthesis_add_cli.py`: one machine (a project, a store with a topic tree, templates, a note and a
synthesis) is built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust
binary on a lone copy (no `mem-py` beside it, so an unexpected deferral fails); exit code, stdout, stderr and every
file and folder are compared. A refusal leaves the store as it was in both. What stays with Python (the note body on
standard input, a topic or a link the port does not read) is shown to write nothing.
"""

from __future__ import annotations

import json
import shutil
from pathlib import Path
from typing import TYPE_CHECKING

import memory_cli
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
    from collections.abc import Callable

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nvault: {}\n"
LRU = "../knowledge/cache/lru.md"
OLD_NOTE = "---\nclaim: LRU evicts the oldest.\n---\n\nBody.\n"
QUEUES = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n"
)
GHOST = QUEUES.replace("topics: [queue]", "topics: [ghost]")
NOTE_BODY = (
    "## Claim\n\nShort recall.\n\n## Evidence\n\nSee the part.\n\n## Applies when\n\nAlways.\n\n"
    "## Does not apply when\n\nNever.\n"
)
SOURCES = "Sources: experience 2026-12-01"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    (store / "templates").mkdir(parents=True)
    source = Path(memory_cli.__file__).parent / "templates"
    for name in ("literature", "knowledge", "research"):
        text = (source / f"{name}.md").read_bytes()
        (store / "templates" / f"{name}.md").write_bytes(text)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in {"knowledge/cache/lru.md": OLD_NOTE, "syntheses/queues.md": QUEUES}.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-add-note-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def files(section: str, note: str = NOTE_BODY) -> Callable[[Path], None]:
    """Setup: the section text (`body.md`) and the note's body (`note.md`) in the project."""

    def setup(work: Path) -> None:
        (work / "home" / "proj" / "body.md").write_bytes(section.encode("utf-8"))
        (work / "home" / "proj" / "note.md").write_bytes(note.encode("utf-8"))

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def store_file(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode("utf-8"))

    return setup


def part(text: str = "Hot paths dominate.", sources: str = SOURCES) -> str:
    return f"{text}\n\n{sources}\n"


def with_note(*more: str, **given: str) -> list[str]:
    note = {
        "note-slug": "hot-paths-dominate",
        "note-claim": "Hot paths dominate",
        "note-body-file": "note.md",
        "confidence": "high",
        "level": "basic",
        **given,
    }
    options = [word for name, value in note.items() for word in (f"--{name}", value)]
    section = ["--section", "Hot path", "--body-file", "body.md"]
    return ["synthesis", "add", "s:queues", *section, *options, *more]


def run_one(lone, machine, tmp_path, args, section=None, note=NOTE_BODY, setup=None, **options):  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    setup = together(files(part() if section is None else section, note), setup or (lambda _: None))
    return compare(lone, machine, tmp_path, [Call(args, **options)], setup)[0]


# --- what the call writes ------------------------------------------------------------------------------------------


def test_a_section_and_its_note_are_written_in_one_call(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, with_note())
    assert (code, err) == (0, "")
    assert out == "s:queues#hot-path\tadded\nknowledge/cache/hot-paths-dominate.md\n"
    work = tmp_path / "m"
    note = (store_of(work) / "knowledge" / "cache" / "hot-paths-dominate.md").read_text("utf-8")
    assert "part_of: queues#hot-path" in note and "origin: experience" in note
    log = (store_of(work) / "syntheses" / ".curation-log").read_text("utf-8").splitlines()
    assert len(log) == 1 and json.loads(log[0])["action"] == "add"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert usage.count('"cmd": "synthesis", "action": "add"') == 1


@pytest.mark.parametrize(
    ("sources", "origin"),
    [
        ("Sources: experience 2026-12-01", None),
        ("Sources: https://example.org/x", None),
        (f"Sources: [LRU]({LRU})", None),
        (f"Sources: [LRU]({LRU}), experience 2026-12-01", None),
        ("Sources: experience 2026-12-01", "research"),
        ("Sources: experience 2026-12-01", "literature"),
        ("Sources: experience 2026-12-01", "experience"),
        ("Sources: [Site](https://example.org/a), experience 2026-12-01", None),
    ],
    ids=[
        "experience",
        "bare-url",
        "note-link",
        "note-link-and-experience",
        "origin-research",
        "origin-literature",
        "origin-experience",
        "link-url-and-experience",
    ],
)
def test_the_origin_is_the_one_python_takes_from_the_sources(
    sources, origin, lone, machine, tmp_path
):
    more = ["--origin", origin] if origin else []
    code, _, err = run_one(lone, machine, tmp_path, with_note(*more), part(sources=sources))
    assert code == 0, err


@pytest.mark.parametrize(
    "changes",
    [
        {"level": "niche", "confidence": "low"},
        {"note-claim": "Ñandú ✓ 日本語 claim"},
        {"note-slug": "a"},
    ],
    ids=["other-choices", "non-ascii-claim", "one-letter-slug"],
)
def test_every_note_field_is_dumped_as_python_does(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, with_note(**changes))
    assert code == 0, err


def test_a_note_body_without_a_final_newline_and_a_second_call(lone, machine, tmp_path):
    first = Call(with_note())
    second = Call([
        *with_note(**{"note-slug": "cold-paths-matter", "note-claim": "Cold paths matter"}),
    ])
    second.args[second.args.index("Hot path")] = "Cold path"
    setup = files(part(), NOTE_BODY.rstrip("\n"))
    results = compare(lone, machine, tmp_path, [first, second], setup)
    assert [code for code, _, _ in results] == [0, 0]


def test_the_note_sees_a_soft_term_only_when_the_owner_approved(lone, machine, tmp_path):
    def terms(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("soft: zebra\n", encoding="utf-8", newline="\n")

    args = with_note(**{"note-claim": "Zebra paths"})
    refused = run_one(lone, machine, tmp_path / "a", args, setup=terms)
    assert refused[0] == 5
    approved = run_one(lone, machine, tmp_path / "b", [*args, "--owner-approved"], setup=terms)
    assert approved[0] == 0, approved[2]


# --- what it refuses, with nothing written -------------------------------------------------------------------------


def folder_is_a_file(work: Path) -> None:
    folder = store_of(work) / "knowledge" / "cache"
    shutil.rmtree(folder)
    folder.write_text("x", encoding="utf-8")


REFUSED = {
    "existing-note": (with_note(**{"note-slug": "lru"}), part(), NOTE_BODY, None),
    "bad-slug": (with_note(**{"note-slug": "Bad Slug"}), part(), NOTE_BODY, None),
    "instruction-slug": (with_note(**{"note-slug": "always-do-it"}), part(), NOTE_BODY, None),
    "note-body-without-headings": (with_note(), part(), "No headings here.\n", None),
    "empty-note-body": (with_note(), part(), "\n", None),
    "note-body-with-a-fence": (with_note(), part(), "---\nx: 1\n---\n", None),
    "missing-note-body-file": (with_note(**{"note-body-file": "nope.md"}), part(), NOTE_BODY, None),
    "secret-in-the-claim": (
        with_note(**{"note-claim": "key AKIAABCDEFGHIJKLMNOP here"}),
        part(),
        NOTE_BODY,
        None,
    ),
    "section-already-there": (
        with_note(),
        part(),
        NOTE_BODY,
        store_file(
            "syntheses/queues.md", QUEUES + "\n## Hot path\n\nx\n\nSources: experience 2026-12-01\n"
        ),
    ),
    "section-with-an-unlisted-link": (
        with_note(),
        f"See [LRU]({LRU}).\n\n{SOURCES}\n",
        NOTE_BODY,
        None,
    ),
    "section-with-a-missing-note-link": (
        with_note(),
        part(sources="Sources: [x](../knowledge/cache/nope.md)"),
        NOTE_BODY,
        None,
    ),
    "section-without-sources": (with_note(), "No sources.\n", NOTE_BODY, None),
    "no-such-synthesis": (
        ["synthesis", "add", "s:nope", *with_note()[3:]],
        part(),
        NOTE_BODY,
        None,
    ),
    "a-section-is-no-target": (
        ["synthesis", "add", "s:queues#basics", *with_note()[3:]],
        part(),
        NOTE_BODY,
        None,
    ),
    "unknown-topic-of-the-synthesis": (
        with_note(),
        part(),
        NOTE_BODY,
        store_file("syntheses/queues.md", GHOST),
    ),
}


# the refusals the binary words in its own sentence: the exit status, the stream and the named value are Python's
WORDED_APART = {"instruction-slug": ("always-",)}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_leaves_the_store_as_it_was(case, lone, machine, tmp_path):
    args, section, note, setup = REFUSED[case]
    setup = together(files(section, note), setup or (lambda _: None))
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args)], setup, refused_naming=WORDED_APART.get(case)
    )
    assert code != 0 and not out and err.startswith("mem: "), (code, out, err)
    work = tmp_path / "m"
    assert not (store_of(work) / "knowledge" / "cache" / "hot-paths-dominate.md").exists()
    if case != "section-already-there":
        assert "Hot path" not in (store_of(work) / "syntheses" / "queues.md").read_text("utf-8")
        assert not (store_of(work) / "syntheses" / ".curation-log").exists()


def test_the_note_body_cannot_come_from_standard_input(lone, machine, tmp_path):
    call = Call(with_note(**{"note-body-file": "-"}), stdin=NOTE_BODY)
    setup = files(part(), NOTE_BODY)
    answered(lone, machine, tmp_path, call, setup, 1, "--note-body-file needs a file")


# --- what stays with Python ----------------------------------------------------------------------------------------


def defers(rig, args, section=None, note=NOTE_BODY, setup=None):
    lone, beside, machine, tmp_path = rig
    setup = together(files(section or part(), note), setup or (lambda _: None))
    compare(beside, machine, tmp_path / "beside", [Call(args)], setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


@pytest.mark.parametrize(
    "args",
    [
        with_note(level="expert-ish"),
        with_note("--origin", "dream"),
    ],
    ids=["level-outside-choices", "origin-outside-choices"],
)
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    args, lone, beside, machine, tmp_path
):
    defers((lone, beside, machine, tmp_path), args)


@pytest.mark.parametrize(
    "args",
    [with_note(**{"note-slug": ""}), with_note(**{"note-claim": ""}), with_note(level="")],
    ids=["empty-slug", "empty-claim", "empty-level"],
)
def test_an_empty_note_option_is_python_s_usage_error(args, lone, machine, tmp_path):
    """An empty value is false in Python: the group is then incomplete (an empty `--level` is not a choice)."""
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)], files(part()))
    assert code == 2 and not out


def test_a_note_folder_that_is_a_file_is_refused(lone, machine, tmp_path):
    setup = together(files(part(), NOTE_BODY), folder_is_a_file)
    answered(lone, machine, tmp_path, Call(with_note()), setup, 1, "knowledge/cache")


def test_a_section_with_a_backslash_link_target_is_refused_without_a_write(lone, machine, tmp_path):
    section = part(sources=r"Sources: [x](..\knowledge\cache\lru.md)")
    setup = files(section, NOTE_BODY)
    _, err = answered(lone, machine, tmp_path, Call(with_note()), setup, 1, "link target")
    assert "backslash" in err, err


def test_the_reason_is_not_a_missing_feature_any_more(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "named")
    files(part())(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(with_note())])
    assert code == 0 and "hand-over" not in err and r"together with its note" not in err
