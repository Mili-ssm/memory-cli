"""Differential test of the native `mem new` against the Python launcher (Task 12d of the Rust port plan).

Same method as `test_memory_edit_cli.py`: one machine (a project, a store of notes with a topic tree and the three
templates, a data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and
runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine are compared (notes as
their canonical tagged form). The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show that the binary writes nothing and hands the call over. `--body-file`, `--part-of`, every
refusal of Python's and a knowledge note in a store with syntheses are Python's.
"""

from __future__ import annotations

import sys
from pathlib import Path
from typing import TYPE_CHECKING

import memory_cli
import pytest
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

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nloose: null\n"
LITERATURE = {
    "kind": "paper",
    "level": "basic",
    "url": "https://example.org/a",
}
EXISTING = {
    "knowledge/cache/retry-with-a-token.md": (
        "---\nclaim: Retry the cache queue with a token\ntopics: [cache]\nconfidence: high\nlevel: basic\n"
        "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nRetry with a token.\n"
    ),
    "literature/cache/2020-lovelace-cache-notes.md": (
        "---\ntitle: Cache notes on retry\nauthors: [Ada Lovelace]\nyear: 2020\nkind: paper\nlevel: basic\n"
        "url: https://example.org/x\ntopics: [cache]\nadded: '2026-12-01'\n---\n\n## TL;DR\n\nx\n"
    ),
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
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8")
    for rel, text in EXISTING.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8")
    (store / "research").mkdir()
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("new-cli"))


def literature(**changes: str) -> list[str]:
    options = {
        "title": "A paper on caches",
        "author": "Grace Hopper, Ada Lovelace",
        "year": "2021",
        "slug": "cache-paper",
        "topics": "cache",
        **LITERATURE,
        **changes,
    }
    return ["new", "literature", *(w for k, v in options.items() for w in (f"--{k}", v))]


def knowledge(**changes: str) -> list[str]:
    options = {
        "slug": "queues-need-limits",
        "claim": "A queue without a limit grows until the host fails",
        "topics": "queue",
        "confidence": "medium",
        "level": "basic",
        "origin": "experience",
        **changes,
    }
    return ["new", "knowledge", *(w for k, v in options.items() for w in (f"--{k}", v))]


def research(**changes: str) -> list[str]:
    options = {
        "slug": "cache-study",
        "title": "Cache study",
        "question": "Which eviction wins?",
        "topics": "cache",
        **changes,
    }
    return ["new", "research", *(w for k, v in options.items() for w in (f"--{k}", v))]


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- what is written -----------------------------------------------------------------------------------------------


def test_a_literature_note_is_written_with_its_index_and_no_hint_of_similar_ones(
    lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, literature(title="Unrelated zebra paper"))
    assert (code, out, err) == (0, "literature/cache/2021-gracehopper-cache-paper.md\n", "")


def test_a_similar_note_is_named_after_the_write(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, knowledge(claim="Retry the cache queue with a token again")
    )
    assert (code, out) == (0, "knowledge/cache/queues-need-limits.md\n")
    assert err.startswith("Similar notes exist: ")
    assert "similar: knowledge/cache/retry-with-a-token.md\t" in err


def test_a_research_note_says_it_lives_on_a_branch(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, research())
    assert (code, out) == (0, "research/2026-12-cache-study/README.md\n")
    assert "git switch -c research/2026-12-cache-study" in err


@pytest.mark.parametrize(
    "changes",
    [
        {"title": "Colons: quotes ' and \" in a title #1"},
        {"title": "Título con ñ ✓ y 日本語"},
        {"title": "yes"},
        {"title": "2026-12-06"},
        {"title": "  padded title  "},
        {"author": "Ada"},
        {"author": " Ada Lovelace , , Grace "},
        {"author": "O'Neil, Zoe"},
        {"topics": "shard"},
        {"topics": "shard, cache"},
        {"topics": "cache,,queue"},
        {"topics": "vault"},
        {"kind": "book", "level": "expert"},
        {"slug": "a" * 70},
    ],
    ids=str,
)
def test_every_literature_field_is_dumped_as_python_does(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, literature(**changes))
    assert code == 0, err


@pytest.mark.parametrize(
    "changes",
    [
        {"claim": "A claim: with a colon, and a #hash"},
        {"claim": "Reclamo con ñ ✓"},
        {"claim": "null"},
        {"claim": "a - dash inside"},
        {"topics": "shard,queue"},
        {"confidence": "low", "level": "niche", "origin": "literature"},
        {"slug": "x"},
    ],
    ids=str,
)
def test_every_knowledge_field_is_dumped_as_python_does(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, knowledge(**changes))
    assert code == 0, err


def test_a_research_title_that_needs_quotes_is_dumped_as_python_does(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, research(question="Why: 'yes' or no?"))
    assert code == 0


def test_two_notes_in_a_row_update_the_index_each_time(lone, machine, tmp_path):
    calls = [Call(knowledge(slug=f"limit-number-{n}", claim=f"Limit number {n}")) for n in range(3)]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


def test_the_forbidden_terms_list_is_made_when_there_is_none(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(knowledge())])
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def terms(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    return setup


def test_an_approved_soft_term_goes_through(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [*knowledge(claim="The zebra queue limit holds"), "--owner-approved"],
        setup=terms("soft: zebra\n"),
    )
    assert code == 0, err


def test_a_usage_line_is_not_written(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(knowledge())])
    assert not (tmp_path / "m" / "home" / "data" / "usage").exists()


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
    assert "mem-py" in err and code != 0


def syntheses(work: Path) -> None:
    (work / "home" / "store" / "syntheses").mkdir()


def broken_note(work: Path) -> None:
    path = work / "home" / "store" / "knowledge" / "cache" / "broken.md"
    path.write_text("---\nclaim: [oops\n---\n", encoding="utf-8")


def bad_markers(work: Path) -> None:
    path = work / "home" / "store" / "knowledge" / "README.md"
    path.write_text("<!-- hub:index:start -->\n", encoding="utf-8")


def existing_folder(work: Path) -> None:
    (work / "home" / "store" / "research" / "2026-12-cache-study").mkdir()


DEFERRED = {
    "body-file": ([*knowledge(), "--body-file", "body.txt"], {}, None),
    "part-of": ([*knowledge(), "--part-of", "s:a#b"], {}, None),
    "secret": (knowledge(claim="password: hunter2hunter2"), {}, None),
    "hard-term": (knowledge(claim="The zebra limit"), {}, terms("zebra\n")),
    "soft-term-unapproved": (knowledge(claim="The zebra limit"), {}, terms("soft: zebra\n")),
    "unknown-topic": (knowledge(topics="nowhere"), {}, None),
    "topic-without-root": (knowledge(topics="loose"), {}, None),
    "existing-note": (knowledge(slug="retry-with-a-token", topics="cache"), {}, None),
    "existing-research": (research(), {}, existing_folder),
    "instruction-name": (knowledge(slug="use-limits"), {}, None),
    "name-too-long": (knowledge(slug="a" * 81), {}, None),
    "bad-name": (knowledge(slug="Bad Name"), {}, None),
    "blank-claim": (knowledge(claim="  "), {}, None),
    "control-character": (knowledge(claim="two\nlines"), {}, None),
    "bad-year": (literature(year="21"), {}, None),
    "negative-year": (literature(year="-5"), {}, None),
    "non-ascii-author": (literature(author="Zoë Ünal"), {}, None),
    "author-repeated": (literature(slug="grace-hopper-cache"), {}, None),
    "year-repeated": (literature(slug="2021-cache"), {}, None),
    "bad-url": (literature(url="ftp://x"), {}, None),
    "research-bad-name": (research(slug="Not Ok"), {}, None),
    "knowledge-with-syntheses": (knowledge(), {}, syntheses),
    "skipped-note": (knowledge(), {}, broken_note),
    "refused-index": (knowledge(), {}, bad_markers),
    "missing-option": (knowledge()[:-2], {}, None),
    "repeated-option": ([*knowledge(), "--level", "basic"], {}, None),
    "dash-value": (knowledge(claim="- a dash start"), {}, None),
    "abbreviated": ([w.replace("--claim", "--clai") for w in knowledge()], {}, None),
    "equals-form": (["new", "research", "--slug=a"], {}, None),
    "bad-choice": (knowledge(level="deep"), {}, None),
    "help": (["new", "--help"], {}, None),
    "sandbox": (knowledge(), {"MEM_SANDBOX": "1"}, None),
    "protocol": (knowledge(), {"MEM_REQUIRE_PROTOCOL": "1"}, None),
    "bad-clock-pin": (knowledge(), {"MEM_TODAY": "not-a-day"}, None),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env, setup = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env, setup=setup)


def test_a_read_only_store_goes_to_python(lone, beside, machine, tmp_path):
    def read_only(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    defers((lone, beside, machine, tmp_path), knowledge(), setup=read_only)


def test_a_store_that_does_not_exist_goes_to_python(lone, beside, machine, tmp_path):
    defers((lone, beside, machine, tmp_path), ["--root", "NOWHERE", *knowledge()])


def test_an_index_that_cannot_be_written_is_the_error_of_the_write_not_a_created_note(
    lone, machine, tmp_path
):
    """Python words only a refused render as "was created but the index was not updated"; an `OSError` is
    `mem: ...`. The text of a failed rename names Python's random temporary file, so it is compared by its start."""
    runs = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        (work / "home" / "store" / "knowledge" / "cache" / "README.md").mkdir()
        [(code, out, err)] = execute(command, machine, work, [Call(knowledge(topics="cache"))])
        runs.append((code, out, err.split(": '")[0], snapshot(work)))
    assert runs[0] == runs[1]
    # Windows: `os.replace` is a Win32 call, worded `[WinError N]` without FormatMessage's final dot.
    refused = (
        "[WinError 5] Access is denied" if sys.platform == "win32" else "[Errno 21] Is a directory"
    )
    assert runs[0][:3] == (1, "", f"mem: {refused}")
