"""Differential test of the native `mem new` against the Python launcher (Task 12d of the Rust port plan).

Same method as `test_memory_edit_cli.py`: one machine (a project, a store of notes with a topic tree and the three
templates, a data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and
runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine are compared (notes as
their canonical tagged form). The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show that the binary writes nothing and hands the call over. A taken path is refused natively; every other refusal of Python's is
Python's (`--part-of` that is native is in `test_new_part_of_cli.py`). `--body-file` (a file or standard input) and the covering hint of a knowledge note in
a store with syntheses are native (Task 12d3).
"""

from __future__ import annotations

import shutil
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import memory_cli
import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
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
        {"author": "Zoë Ünal"},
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
        {"claim": "- a dash start"},
        {"claim": "-5"},
        {"topics": "shard,queue"},
        {"confidence": "low", "level": "niche", "origin": "literature"},
        {"slug": "x"},
    ],
    ids=str,
)
def test_every_knowledge_field_is_dumped_as_python_does(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, knowledge(**changes))
    assert code == 0, err


def test_an_abbreviated_option_is_read_natively(lone, machine, tmp_path):
    args = [w.replace("--claim", "--clai") for w in knowledge()]
    code, out, _ = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (0, "knowledge/cache/queues-need-limits.md\n")


def test_a_repeated_option_keeps_its_last_value_as_python_does(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*knowledge(), "--level", "niche"])
    assert (code, out) == (0, "knowledge/cache/queues-need-limits.md\n")


def test_every_option_in_the_equals_form_is_read_natively(lone, machine, tmp_path):
    args = research()
    glued = [*args[:2], *(f"{k}={v}" for k, v in zip(args[2::2], args[3::2], strict=True))]
    code, _, err = run_one(lone, machine, tmp_path, glued)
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
        path.write_text(text, encoding="utf-8", newline="\n")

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


def body_of(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "body.txt").write_bytes(text.encode("utf-8"))

    return setup


def both(first: Callable[[Path], None], second: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        first(work)
        second(work)

    return setup


def write_in(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "store" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def synthesis_of(topics: str, handle: str = "queues") -> Callable[[Path], None]:
    return write_in(
        f"syntheses/{handle}.md",
        f"---\ntitle: Queue design\ntopics: [{topics}]\ncreated: '2026-12-01'\nupdated: '2026-12-01'\n---\n\n"
        "## Summary\n\nText.\n",
    )


# --- `--body-file` and the hints that need it -----------------------------------------------------------------------


def with_body(args: list[str], text: str, **options):
    return [*args, "--body-file", "body.txt"], {"setup": body_of(text), **options}


@pytest.mark.parametrize(
    "text",
    [
        "## Claim\n\nA short body.\n",
        "no trailing newline",
        "\n\n  leading blank lines\n\n\n",
        "Ñandú ✓ 日本語\n",
        "## Claim\n\nSee [the cache note](../cache/retry-with-a-token.md).\n",
    ],
    ids=repr,
)
def test_a_body_from_a_file_replaces_the_template_body(text, lone, machine, tmp_path):
    args, options = with_body(knowledge(), text)
    code, _, err = run_one(lone, machine, tmp_path, args, **options)
    assert code == 0, err
    note = tmp_path / "m" / "home" / "store" / "knowledge" / "cache" / "queues-need-limits.md"
    assert note.read_text("utf-8").endswith("---\n" + text.removesuffix("\n") + "\n")


@pytest.mark.parametrize("make", [literature, research], ids=["literature", "research"])
def test_a_body_goes_with_every_type(make, lone, machine, tmp_path):
    args, options = with_body(make(), "Body text.\n")
    code, _, err = run_one(lone, machine, tmp_path, args, **options)
    assert code == 0, err


@pytest.mark.parametrize(
    "text",
    ["From stdin\n", "Crlf\r\nlines\r\n", "\ufeffWith a bom\n", "No newline"],
    ids=repr,
)
def test_a_body_on_standard_input_is_read_as_python_reads_it(text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, [*knowledge(), "--body-file", "-"], stdin=text)
    assert code == 0, err


def test_the_check_problems_of_the_new_note_are_listed(lone, machine, tmp_path):
    args, options = with_body(knowledge(), "See [nowhere](missing.md) and [again](gone.md).\n")
    code, _, err = run_one(lone, machine, tmp_path, args, **options)
    assert code == 0
    assert "problems in knowledge/cache/queues-need-limits.md:\n" in err
    assert "broken link gone.md" in err


def test_a_new_note_that_a_synthesis_covers_names_it(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, knowledge(), setup=synthesis_of("queue"))
    assert code == 0
    assert "mem: s:queues (Queue design) covers this topic;" in err


def test_the_covering_hint_comes_before_the_check_and_similar_hints(lone, machine, tmp_path):
    args, options = with_body(
        knowledge(claim="Retry the cache queue with a token again"), "[x](gone.md)\n"
    )
    setup = both(options["setup"], synthesis_of("queue"))
    code, _, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert code == 0
    assert err.index("covers this topic") < err.index("check:") < err.index("Similar notes")


@pytest.mark.parametrize(
    "setup",
    [
        synthesis_of("vault"),
        synthesis_of("cache"),
        both(synthesis_of("queue", "a"), synthesis_of("queue", "b")),
        write_in("syntheses/readme.txt", "not a synthesis"),
    ],
    ids=["other-topic", "ancestor-topic", "two-cover", "no-markdown"],
)
def test_only_the_syntheses_that_list_the_topic_itself_are_named(setup, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, knowledge(), setup=setup)
    assert code == 0, err


def test_a_literature_note_does_not_get_the_covering_hint(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, literature(), setup=synthesis_of("cache"))
    assert code == 0
    assert "covers" not in err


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


def broken_note(work: Path) -> None:
    path = work / "home" / "store" / "knowledge" / "cache" / "broken.md"
    path.write_text("---\nclaim: [oops\n---\n", encoding="utf-8")


def bad_markers(work: Path) -> None:
    path = work / "home" / "store" / "knowledge" / "README.md"
    path.write_text("<!-- hub:index:start -->\n", encoding="utf-8")


def doubled_markers(work: Path) -> None:
    path = work / "home" / "store" / "knowledge" / "README.md"
    path.write_text(
        "<!-- hub:index:start -->\n<!-- hub:index:start -->\n<!-- hub:index:end -->\n",
        encoding="utf-8",
        newline="\n",
    )


def existing_folder(work: Path) -> None:
    (work / "home" / "store" / "research" / "2026-12-cache-study").mkdir()


def link_to(rel: str, target: str) -> Callable[[Path], None]:
    def make(work: Path) -> None:
        try:
            (work / "home" / "store" / rel).symlink_to(target)
        except OSError:
            pytest.skip("symbolic links need a privilege here")

    return make


def dangling_domain_folder(work: Path) -> None:
    folder = work / "home" / "store" / "knowledge" / "cache"
    if folder.is_dir() and not folder.is_symlink():
        shutil.rmtree(folder)
    link_to("knowledge/cache", "nowhere")(work)


dangling_note = link_to("knowledge/cache/queues-need-limits.md", "nowhere.md")
dangling_folder = link_to("research/2026-12-cache-study", "nowhere")


def folder_is_file(work: Path) -> None:
    (work / "home" / "store" / "knowledge" / "vault").write_text(
        "x", encoding="utf-8", newline="\n"
    )


@pytest.mark.parametrize(
    "year", [" 2021", "+2021", "2_021"], ids=["padded", "signed", "underscore"]
)
def test_a_year_python_int_reads_is_written_as_python_writes_it(year, lone, machine, tmp_path):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(literature(year=year))])
    assert code == 0


DEFERRED = {
    "missing-option": knowledge()[:-2],
    "bad-choice": knowledge(level="deep"),
    "help": ["new", "--help"],
}

# name -> (call, what the refusal names, how the store is made odd)
REFUSED_BEFORE_A_WRITE = {
    "folder-is-a-file": (knowledge(topics="vault"), "knowledge/vault", folder_is_file),
    "link-to-nothing-as-the-domain-folder": (
        knowledge(),
        "knowledge/cache",
        dangling_domain_folder,
    ),
    "author-with-no-ascii-letter": (literature(author="中文"), "ASCII letter or digit", None),
    "author-repeated": (literature(slug="grace-hopper-cache"), "grace-hopper-cache", None),
    "year-repeated": (literature(slug="2021-cache"), "2021-cache", None),
}


@pytest.mark.parametrize("case", list(REFUSED_BEFORE_A_WRITE))
def test_a_call_the_store_or_the_name_rules_cannot_take_is_refused(case, lone, machine, tmp_path):
    args, said, setup = REFUSED_BEFORE_A_WRITE[case]
    answered(lone, machine, tmp_path, Call(args), setup, 1, said)


def test_a_claim_of_two_lines_is_written_as_python_writes_it(lone, machine, tmp_path):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(knowledge(claim="two\nlines"))])
    assert code == 0


def test_a_note_python_skips_with_a_warning_does_not_stop_the_new_one(lone, machine, tmp_path):
    answered(
        lone,
        machine,
        tmp_path,
        Call(knowledge()),
        broken_note,
        0,
        "broken.md",
        {"home/store/knowledge/cache/queues-need-limits.md": "claim:"},
    )


# --- what Python refuses and the binary refuses in its own words: the status, no write and the value to change -----

OWN_WORDS = {
    "unknown-topic": (knowledge(topics="nowhere"), ["nowhere"]),
    "topic-without-root": (knowledge(topics="loose"), ["loose"]),
    "instruction-name": (knowledge(slug="use-limits"), ["use"]),
    "name-too-long": (knowledge(slug="a" * 81), ["(81 characters)"]),
    "name-too-long-in-characters-not-bytes": (knowledge(slug="é" * 81), ["(81 characters)"]),
    "bad-name": (knowledge(slug="Bad Name"), ["Bad Name"]),
    "blank-claim": (knowledge(claim="  "), ["claim"]),
    "bad-url": (literature(url="ftp://x"), ["ftp://x"]),
    "research-bad-name": (research(slug="Not Ok"), ["Not Ok"]),
}


@pytest.mark.parametrize("case", list(OWN_WORDS))
def test_a_refusal_keeps_its_status_and_names_what_to_change(case, lone, machine, tmp_path):
    args, names = OWN_WORDS[case]
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)], refused_naming=names)
    assert code == 1 and not out


# A link to nothing where the note goes: Python writes through it, which a store shared across OSes cannot rely on
LINK_TO_NOTHING = {
    "as-note": (knowledge(), dangling_note, "knowledge/cache/queues-need-limits.md"),
    "as-research-folder": (research(), dangling_folder, "research/2026-12-cache-study"),
}


@pytest.mark.parametrize("case", list(LINK_TO_NOTHING))
def test_a_link_to_nothing_where_the_note_goes_is_refused_before_any_write(
    case, lone, machine, tmp_path
):
    args, setup, name = LINK_TO_NOTHING[case]
    work = reset(machine, tmp_path / "lone")
    setup(work)

    def in_store() -> dict:
        return {k: v for k, v in snapshot(work).items() if k.startswith("home/store/")}

    before = in_store()
    [(code, out, err)] = execute(lone, machine, work, [Call(args)])
    assert (code, out) == (1, "")
    assert err.startswith("mem: ") and "mem-py" not in err and name in err
    assert in_store() == before


# --- what Python refuses: a path that is taken ---------------------------------------------------------------------


def a_note_dir(work: Path) -> None:
    (work / "home" / "store" / "knowledge" / "cache" / "queues-need-limits.md").mkdir()


REFUSED_PATHS = {
    "existing-knowledge": (
        knowledge(slug="retry-with-a-token", topics="cache"),
        None,
        "knowledge/cache/retry-with-a-token.md already exists",
    ),
    "existing-literature": (
        literature(author="Ada Lovelace", year="2020", slug="cache-notes"),
        write_in("literature/cache/2020-adalovelace-cache-notes.md", "x\n"),
        "literature/cache/2020-adalovelace-cache-notes.md already exists",
    ),
    "existing-research-folder": (
        research(),
        existing_folder,
        "folder research/2026-12-cache-study already exists: choose another slug",
    ),
    "note-path-is-a-folder": (
        knowledge(),
        a_note_dir,
        "knowledge/cache/queues-need-limits.md already exists",
    ),
    "link-to-a-note": (
        knowledge(),
        link_to("knowledge/cache/queues-need-limits.md", "retry-with-a-token.md"),
        None,
    ),
    "link-to-a-research-folder": (research(), link_to("research/2026-12-cache-study", "."), None),
    "with-a-body-file": (
        [*knowledge(slug="retry-with-a-token", topics="cache"), "--body-file", "body.txt"],
        body_of("Text\n"),
        "knowledge/cache/retry-with-a-token.md already exists",
    ),
}


@pytest.mark.parametrize("case", list(REFUSED_PATHS))
def test_a_taken_path_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    args, setup, message = REFUSED_PATHS[case]
    code, out, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert (code, out) == (1, "")
    assert err == f"mem: {message}\n" if message else " already exists" in err


SCAN_REFUSED = {
    "secret": (knowledge(claim="password: hunter2hunter2"), None, 4),
    "hard-term": (knowledge(claim="The zebra limit"), terms("zebra\n"), 4),
    "soft-term-unapproved": (knowledge(claim="The zebra limit"), terms("soft: zebra\n"), 5),
    "body-secret": (
        [*knowledge(), "--body-file", "body.txt"],
        body_of("password: hunter2hunter2\n"),
        4,
    ),
    "body-hard-term": (
        [*knowledge(), "--body-file", "body.txt"],
        both(body_of("The zebra\n"), terms("zebra\n")),
        4,
    ),
}


@pytest.mark.parametrize("case", list(SCAN_REFUSED))
def test_a_scan_refusal_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    args, setup, expected = SCAN_REFUSED[case]
    code, out, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert code == expected and not out and err.startswith("mem: ")


INDEX_REFUSED = {
    "stray-start-marker": bad_markers,
    "doubled-start-marker": doubled_markers,
}


@pytest.mark.parametrize("case", list(INDEX_REFUSED))
def test_a_refused_index_after_the_write_is_worded_as_python_words_it(
    case, lone, machine, tmp_path
):
    """Python writes the note, then refuses the index it cannot render (exit 1): the note stays."""
    code, out, err = run_one(lone, machine, tmp_path, knowledge(), setup=INDEX_REFUSED[case])
    assert (code, out) == (1, "")
    assert err.startswith("mem: knowledge/cache/queues-need-limits.md was created but the index")


@pytest.mark.parametrize("year", ["21", "-5"], ids=["short", "negative"])
def test_a_year_that_is_not_four_digits_is_refused(year, lone, machine, tmp_path):
    args = literature(year=year)
    compare(lone, machine, tmp_path / "compared", [Call(args)])
    # `compare` checked the files: like Python, `new` makes the forbidden-terms list before this refusal
    work = reset(machine, tmp_path / "lone")
    [(code, out, err)] = execute(lone, machine, work, [Call(args)])
    assert not list((work / "home" / "store").rglob(f"{year}-*"))
    assert code != 0 and not out and "mem-py" not in err and f"'{year}-" in err, err


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    defers((lone, beside, machine, tmp_path), args=DEFERRED[case])


def test_a_sandboxed_session_writes_what_python_writes(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, knowledge(), env={"MEM_SANDBOX": "1"})
    assert code == 0


# Windows opens a folder with EACCES and a path through a file with ENOENT, where POSIX says EISDIR and ENOTDIR
IS_A_DIRECTORY = "Permission denied" if sys.platform == "win32" else "Is a directory"
NOT_A_DIRECTORY = "No such file or directory" if sys.platform == "win32" else "Not a directory"
BODY_REFUSED = {
    "missing": ("nowhere.txt", None, "cannot read the body: "),
    "dot-path": (".", None, f"cannot read the body: file cannot be read ({IS_A_DIRECTORY})"),
    "doubled-separator": ("./nowhere//x.txt", None, "cannot read the body: "),
    "file-as-folder": (
        "body.txt/x",
        body_of("A body.\n"),
        f"cannot read the body: file cannot be read ({NOT_A_DIRECTORY})",
    ),
    "blank": ("body.txt", body_of("  \n\n"), "the body is empty\n"),
    "fence": (
        "body.txt",
        body_of("---\nx\n"),
        "the body starts with a frontmatter fence: pass the text after the frontmatter\n",
    ),
}


@pytest.mark.parametrize("case", list(BODY_REFUSED))
def test_a_body_file_python_refuses_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    source, setup, message = BODY_REFUSED[case]
    code, out, err = run_one(
        lone, machine, tmp_path, [*knowledge(), "--body-file", source], setup=setup
    )
    assert (code, out) == (1, "")
    assert err.startswith(f"mem: {message}")


@pytest.mark.parametrize(
    "spelling", ["", "body.txt/", "./body.txt", ".//body.txt", "sub/../body.txt"]
)
def test_a_body_path_is_read_as_pathlib_spells_it(spelling, lone, machine, tmp_path):
    """An empty path is no body (`if args.body_file`); pathlib drops a trailing or doubled separator and a `.` part before it opens the file."""

    def setup(work: Path) -> None:
        body_of("A body.\n")(work)
        (work / "home" / "proj" / "sub").mkdir()

    code, out, _err = run_one(
        lone, machine, tmp_path, [*knowledge(), "--body-file", spelling], setup=setup
    )
    assert (code, out) == (0, "knowledge/cache/queues-need-limits.md\n")


@pytest.mark.parametrize("blank", ["", "\n", " \r\n\t\n"], ids=["empty", "newline", "whitespace"])
def test_a_blank_body_on_stdin_is_refused_as_python_refuses_it(blank, lone, machine, tmp_path):
    """The input is given, not inherited: an inherited stdin differs per runner."""
    code, out, err = run_one(
        lone, machine, tmp_path, [*knowledge(), "--body-file", "-"], stdin=blank
    )
    assert (code, out, err) == (1, "", "mem: the body is empty\n")


def test_a_read_only_store_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    code, out, err = run_one(lone, machine, tmp_path, knowledge(), setup=read_only)
    assert (code, out, err) == (
        2,
        "",
        'mem: new writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_that_does_not_exist_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", *knowledge()])
    assert (code, out) == (2, "")
    assert err.startswith("mem: the store folder does not exist: ")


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


@pytest.mark.parametrize("with_body", [False, True], ids=["knowledge", "body"])
def test_a_synthesis_with_broken_yaml_is_skipped_as_python_skips_it(
    with_body, lone, machine, tmp_path
):
    broken = write_in("syntheses/broken.md", "---\ntitle: [oops\n---\n")
    args = [*knowledge(), "--body-file", "body.txt"] if with_body else knowledge()
    setup = both(body_of("Text\n"), broken) if with_body else broken
    code, _, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert code == 0, err
