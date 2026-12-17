"""Differential test of the native `mem new knowledge --part-of s:HANDLE#SECTION` against the Python launcher (Task
12d2c of the Rust port plan).

Same method as `test_new_cli.py`: one machine (a project, a store with a topic tree, the templates and a synthesis) is
built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust binary; exit
code, stdout, stderr and every file and folder under the machine (notes as their canonical tagged form) are compared.
The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the
binary writes nothing and hands the call over. A reference that names no section, an unknown synthesis or section
and a synthesis whose first section is no summary are refused natively as Python refuses them; a synthesis whose
error or text this port does not judge and every other shape of the option are Python's. Python takes
no write lock and logs no usage line for `new`, so none is tested.
"""

from __future__ import annotations

import shutil
from pathlib import Path
from typing import TYPE_CHECKING

import memory_cli
import pytest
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

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nloose: null\n"
SLUG = "queues-need-limits"
OWN = f"../knowledge/cache/{SLUG}.md"
OTHER = "../knowledge/cache/retry-with-a-token.md"
QUEUES = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n\n"
    f"## Cited\n\nLimits matter.[Limits]({OWN}) Retries too.[Retry]({OTHER})\n\n"
    f"Sources: [Limits]({OWN}), [Retry]({OTHER})\n\n"
    f"## Other\n\nRetries only.[Retry]({OTHER})\n\nSources: [Retry]({OTHER})\n"
)
EXISTING = {
    "knowledge/cache/retry-with-a-token.md": (
        "---\nclaim: Retry the cache queue with a token\ntopics: [cache]\nconfidence: high\nlevel: basic\n"
        "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nRetry with a token.\n"
    ),
    "syntheses/queues.md": QUEUES,
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    (store / "templates").mkdir(parents=True)
    source = Path(memory_cli.__file__).parent / "templates"
    for name in ("literature", "knowledge", "research"):
        (store / "templates" / f"{name}.md").write_bytes((source / f"{name}.md").read_bytes())
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in EXISTING.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("new-part-of-cli"))


def linked(part_of: str = "s:queues#basics", **changes: str) -> list[str]:
    options = {
        "slug": SLUG,
        "claim": "A queue without a limit grows until the host fails",
        "topics": "queue",
        "confidence": "medium",
        "level": "basic",
        "origin": "experience",
        **changes,
    }
    words = [w for k, v in options.items() for w in (f"--{k}", v)]
    return ["new", "knowledge", *words, "--part-of", part_of]


def synthesis_is(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "store" / "syntheses" / "queues.md").write_text(
            text, encoding="utf-8", newline="\n"
        )

    return setup


def no_syntheses_folder(work: Path) -> None:
    shutil.rmtree(work / "home" / "store" / "syntheses")


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def note_text(tmp_path: Path) -> str:
    return (tmp_path / "m" / "home" / "store" / "knowledge" / "cache" / f"{SLUG}.md").read_text(
        "utf-8"
    )


# --- what is written -----------------------------------------------------------------------------------------------


def test_the_note_gets_the_link_and_the_stamp_of_the_part(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, linked())
    assert (code, out) == (0, f"knowledge/cache/{SLUG}.md\n")
    assert "covers this topic" not in err
    text = note_text(tmp_path)
    assert "\npart_of: queues#basics\npart_of_hash: " in text
    assert "part_of_hash: u:" not in text


@pytest.mark.parametrize(
    "tail",
    [
        ["--part-of=s:queues#basics"],
        ["--part", "s:queues#basics"],
        ["--part-of", "s:queues#other", "--part-of", "s:queues#basics"],
    ],
    ids=["equals-form", "abbreviated", "repeated-option"],
)
def test_the_link_is_read_in_an_abbreviated_repeated_or_equals_form(tail, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [*linked()[:-2], *tail])
    assert (code, out) == (0, f"knowledge/cache/{SLUG}.md\n"), err


def test_an_empty_reference_links_nothing(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, linked(""))
    assert (code, out) == (0, f"knowledge/cache/{SLUG}.md\n"), err
    assert "part_of" not in note_text(tmp_path)


def test_a_part_that_cites_the_note_restamps_it_after_the_index(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, linked("s:queues#cited"))
    assert code == 0, err
    assert "\npart_of: queues#cited\npart_of_hash: u:" in note_text(tmp_path)


CODED = {
    "inline-code": ("Queues order work.", "Use `queue.put` for the work."),
    "fence": ("Queues order work.", "Run:\n\n```\nqueue.put(1)\n```\n\nQueues order work."),
    "accents": ("Queues order work.", "Las colas ordenan el trabajo. Línea más."),
    "code-around-a-reference": (
        f"Limits matter.[Limits]({OWN})",
        f"Use `limit` here. Limits matter.[Limits]({OWN}) `x` too.",
    ),
}


@pytest.mark.parametrize("case", list(CODED))
def test_a_part_with_code_or_accents_is_stamped_as_python_stamps_it(case, lone, machine, tmp_path):
    old, new = CODED[case]
    part_of = "s:queues#cited" if "Limits" in old else "s:queues#basics"
    code, _, err = run_one(
        lone, machine, tmp_path, linked(part_of), setup=synthesis_is(QUEUES.replace(old, new))
    )
    assert code == 0, err


@pytest.mark.parametrize(
    "part_of", ["s:queues#summary", "queues#basics", "s:queues#other", "s:queues#cited"], ids=str
)
def test_every_section_is_stamped_as_python_stamps_it(part_of, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, linked(part_of))
    assert code == 0, err


@pytest.mark.parametrize("part_of", ["s:queues#basics", "s:queues#cited", "s:queues#summary"])
def test_a_synthesis_with_carriage_returns_is_stamped_as_python_stamps_it(
    part_of, lone, machine, tmp_path
):
    r"""Python keeps the `\r` of the bytes it decodes in the part's text, which the stamp covers."""
    setup = synthesis_is(QUEUES.replace("\n", "\r\n"))
    code, _, err = run_one(lone, machine, tmp_path, linked(part_of), setup=setup)
    assert code == 0, err


@pytest.mark.parametrize(
    ("heading", "handle"),
    [
        ("Café", "cafe"),
        ("Résumé Naïve", "resume-naive"),
        ("\uff26\uff35\uff2c\uff2c Width", "full-width"),
    ],
    ids=["accent", "accents-and-a-space", "full-width"],
)
def test_a_section_with_a_non_ascii_heading_is_linked_by_its_folded_handle(
    heading, handle, lone, machine, tmp_path
):
    setup = synthesis_is(QUEUES + f"\n## {heading}\n\nx\n")
    code, out, err = run_one(lone, machine, tmp_path, linked(f"s:queues#{handle}"), setup=setup)
    assert (code, out) == (0, f"knowledge/cache/{SLUG}.md\n"), err
    assert f"\npart_of: queues#{handle}\n" in note_text(tmp_path)


def test_the_covering_hint_is_not_given_for_a_linked_note(lone, machine, tmp_path):
    plain = linked()[:-2]
    _, _, err = run_one(lone, machine, tmp_path / "plain", plain)
    assert "s:queues (Queues) covers this topic" in err
    _, _, err = run_one(lone, machine, tmp_path / "linked", linked())
    assert "covers this topic" not in err


def test_a_similar_note_is_named_after_the_write(lone, machine, tmp_path):
    code, _, err = run_one(
        lone, machine, tmp_path, linked(claim="Retry the cache queue with a token again")
    )
    assert code == 0 and "similar: knowledge/cache/retry-with-a-token.md\t" in err


def test_a_body_file_is_written_with_the_link(lone, machine, tmp_path):
    def body(work: Path) -> None:
        (work / "home" / "proj" / "body.txt").write_text("Text\n", encoding="utf-8", newline="\n")

    plain = QUEUES[
        : QUEUES.index("## Cited")
    ]  # the store must be one `check` judges as Python does

    def both(work: Path) -> None:
        body(work)
        synthesis_is(plain)(work)

    code, _, err = run_one(
        lone, machine, tmp_path, [*linked("s:queues#basics"), "--body-file", "body.txt"], setup=both
    )
    assert code == 0, err


@pytest.mark.parametrize(
    "changes",
    [
        {"claim": "A claim: with a colon, and a #hash"},
        {"topics": "shard,queue"},
        {"confidence": "low", "level": "niche", "origin": "literature"},
    ],
    ids=str,
)
def test_every_field_is_dumped_with_the_link_as_python_dumps_it(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, linked(**changes))
    assert code == 0, err


def test_two_notes_in_a_row_are_linked_each_time(lone, machine, tmp_path):
    calls = [Call(linked(slug=f"limit-number-{n}", claim=f"Limit number {n}")) for n in range(2)]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


def test_a_taken_path_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    args = linked(slug="retry-with-a-token", topics="cache")
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out, err) == (
        1,
        "",
        "mem: knowledge/cache/retry-with-a-token.md already exists\n",
    )


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


REFUSED = {
    "no-section": (linked("s:queues"), {}),
    "empty-section": (linked("s:queues#"), {}),
    "unknown-section": (linked("s:queues#nowhere"), {}),
    "no-synthesis": (linked("s:nowhere#basics"), {}),
    "bad-handle": (linked("s:Bad Handle#a"), {}),
    "no-syntheses-folder": (linked(), {"setup": no_syntheses_folder}),
    "synthesis-without-summary": (
        linked(),
        {"setup": synthesis_is(QUEUES.replace("Summary", "Intro"))},
    ),
    "broken-synthesis": (linked(), {"setup": synthesis_is("---\ntitle: [oops\n---\n")}),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_reference_that_names_no_section_is_refused_as_python_refuses_it(
    case, lone, machine, tmp_path
):
    args, options = REFUSED[case]
    code, out, err = run_one(lone, machine, tmp_path, args, **options)
    assert (code, out) == (1, "") and err.startswith("mem: "), err


DEFERRED = {
    "literature-note": (
        [
            "new",
            "literature",
            "--title",
            "T",
            "--author",
            "Ada Lovelace",
            "--year",
            "2021",
            "--slug",
            "cache-paper",
            "--topics",
            "cache",
            "--kind",
            "paper",
            "--level",
            "basic",
            "--url",
            "https://example.org/a",
            "--part-of",
            "s:queues#basics",
        ],
        {},
    ),
    "dash-value": (linked("-s:queues#basics"), {}),
    "missing-value": ([*linked()[:-1]], {}),
}


def test_a_sandboxed_session_writes_what_python_writes_with_part_of(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, linked(), env={"MEM_SANDBOX": "1"})
    assert code == 0


def test_a_secret_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, linked(claim="password: hunter2hunter2"))
    assert code == 4 and not out and err.startswith("mem: ")


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_with_part_of_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, options = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, **options)
