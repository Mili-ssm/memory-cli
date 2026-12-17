"""Differential test of the native `mem note edit` against the Python launcher (Rust port).

Same method as `test_note_edit_cli.py`: one machine (a project, a store with notes in the shapes the verb reads
differently, the generated indexes) is built once; each case resets a copy, runs the command through `mem-py`, resets
again and runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine are compared.
The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary
writes nothing (files and folders) and hands the call over. Python takes no write lock for this command. The text of
an argparse usage error is Python's on every system (3.12 and 3.15 word it differently).
"""

from __future__ import annotations

import datetime
import os
import re
import sys
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
from parity.usage_parity import handed_over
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
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nother: {}\n"
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')
LONG = (
    "The cache keeps the hot entries in memory and drops the cold ones first. "
    "Every miss reads the backing store and fills the slot again. "
    "See [the design](https://example.org/design) for the sizing rules.\n"
)


def knowledge(claim: str, *, sections: str, updated: bool = True, topics: str = "cache") -> str:
    stamp = "updated: '2026-12-01'\n" if updated else ""
    return (
        f"---\nclaim: {claim}\ntopics: [{topics}]\nconfidence: medium\nlevel: basic\norigin: research\n"
        f"{stamp}---\n\n## Claim\n\n{claim}.\n\n{sections}"
    )


STORE_FILES = {
    "knowledge/cache/alpha-note.md": knowledge(
        "Alpha holds the cache warm for every reader",
        sections=f"## Evidence\n\nOne line.\n\n## Applies when\n\nAlways.\n\n## Long\n\n{LONG}",
    ),
    "knowledge/cache/beta-note.md": knowledge(
        "Beta holds", sections="## Applies when\n\nAlways.\n", updated=False
    ),
    "knowledge/cache/twice-note.md": knowledge(
        "Twice holds", sections="## Evidence\n\nOne.\n\n##  Evidence\n\nTwo.\n"
    ),
    "knowledge/cache/fenced-note.md": knowledge(
        "Fenced holds", sections="```\n## Evidence\n```\n\n## Applies when\n\nAlways.\n"
    ),
    "knowledge/queue/shared-name.md": knowledge("Same handle, queue", sections="x\n"),
    "knowledge/cache/shared-name.md": knowledge("Same handle, cache", sections="x\n"),
    "literature/cache/2020-lovelace-cache-notes.md": (
        "---\ntitle: Cache notes\nauthors: [Lovelace]\nyear: 2020\nkind: paper\nlevel: basic\n"
        "url: https://example.org/x\ntopics: [cache]\nadded: '2026-12-01'\n---\n\n## TL;DR\n\nx\n"
    ),
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in STORE_FILES.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    [(code, _, err)] = execute([str(LAUNCHER)], machine, root, [Call(["index"])])
    assert code == 0, err
    (store / ".curation-log").unlink(missing_ok=True)
    return machine


@pytest.fixture(autouse=True)
def real_log_stamps(monkeypatch):
    """Python stamps the log with the real clock and a random group: the format and the window are checked, the
    values masked, and every line of a call shares its group."""
    content = world._content
    opened = datetime.datetime.now(datetime.UTC).replace(microsecond=0)

    def masked(path, relative):
        data = content(path, relative)
        if path.name != ".curation-log" or not isinstance(data, bytes):
            return data
        closed = datetime.datetime.now(datetime.UTC)
        for stamp in LOG_STAMP.findall(data):
            at = datetime.datetime.strptime(stamp.decode(), "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=datetime.UTC
            )
            assert opened <= at <= closed, (stamp, opened, closed)
        groups = list(dict.fromkeys(LOG_GROUP.findall(data)))
        data = LOG_STAMP.sub(b'"t": "MASKED"', data)
        for number, group in enumerate(groups):
            data = data.replace(group, b"GROUP%030d" % number)
        return data

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("note-edit-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def stored(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def forbidden(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def text_of(tmp_path: Path, rel: str) -> str:
    return (store_of(tmp_path / "m") / rel).read_text("utf-8")


def edited(rig, args, setup=None):
    lone, machine, tmp_path = rig
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["note", "edit", *args])], setup)
    return code, out, err


def with_body(text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        data = text if isinstance(text, bytes) else text.encode("utf-8")
        (work / "body.md").write_bytes(data)

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for one in setups:
            one(work)

    return setup


# The machine's copy lives at `<tmp_path>/m`: a body file there is reset with the machine and made by `setup`.
def body_path(tmp_path: Path) -> str:
    return os.path.join(tmp_path / "m", "body.md")


# --- what the verb writes ------------------------------------------------------------------------------------------


def test_a_section_is_replaced_with_the_undo_entry_the_usage_line_and_the_bump(
    lone, machine, tmp_path
):
    args = ["alpha-note", "--section", "Applies when", "--body-file", body_path(tmp_path)]
    code, out, err = edited(
        (lone, machine, tmp_path), args, with_body("Whenever the working set fits.\n")
    )
    assert (code, out, err) == (0, "alpha-note\tedited section Applies when\n", "")
    text = text_of(tmp_path, "knowledge/cache/alpha-note.md")
    assert "## Applies when\n\nWhenever the working set fits.\n\n## Long" in text
    assert f"updated: '{world.TODAY.isoformat()}'" in text
    assert '"action": "note-edit"' in text_of(tmp_path, ".curation-log")
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "note", "action": "edit"' in usage


@pytest.mark.parametrize(
    "case",
    [
        ("beta-note", "## Applies when", "Never.\n"),
        ("alpha-note", "  Applies   when ", "Two\nlines.\n\nAnd a paragraph.\n"),
        ("alpha-note", "Claim", "\n\nPadded by blank lines.\n\n\n"),
        ("alpha-note", "Evidence", "- a list\n- of items\n"),
        ("knowledge/cache/alpha-note.md", "Applies when", "Ünïcode 日本 text.\n"),
        ("alpha-note", "Applies when", "No final newline"),
        ("alpha-note", "Applies when", "Windows\r\nline ends\r\n"),
        ("alpha-note", "Applies when", "\ufeffA byte order mark.\n"),
        ("alpha-note", "Applies when", "```\n## inside code\n```\n"),
    ],
)
def test_section_edits_write_the_text_python_writes(case, lone, machine, tmp_path):
    note, heading, body = case
    args = [note, "--section", heading, "--body-file", body_path(tmp_path), "--shrink"]
    code, _, err = edited((lone, machine, tmp_path), args, with_body(body))
    assert (code, err) == (0, "")


@pytest.mark.parametrize(
    ("text", "status"),
    [
        ("From standard input.\n", 0),
        ("Windows\r\nline ends\r\n", 0),
        ("\ufeffA byte order mark.\n", 0),
        ("", 2),
        ("---\nx\n", 2),
        pytest.param(
            "a\rb\n",
            0,
            id="lone-cr",
            marks=pytest.mark.skipif(
                sys.platform == "win32", reason="the binary hands a lone CR over there"
            ),
        ),
    ],
    ids=["text", "crlf", "bom", "empty", "fence", "lone-cr"],
)
def test_a_section_body_can_come_from_standard_input(text, status, lone, machine, tmp_path):
    args = ["beta-note", "--section", "Applies when", "--body-file", "-", "--shrink"]
    call = Call(["note", "edit", *args], stdin=text)
    [(code, _, _)] = compare(lone, machine, tmp_path, [call])
    assert code == status


@pytest.mark.parametrize(
    "text",
    [
        pytest.param(
            b"a\rb\n",
            id="lone-cr",
            marks=pytest.mark.skipif(
                sys.platform != "win32", reason="native elsewhere: the case above"
            ),
        ),
        pytest.param(b"a \xff b\n", id="not-utf-8"),
    ],
)
def test_a_standard_input_the_binary_cannot_vouch_for_is_handed_to_python_with_its_bytes(
    text, beside, machine, tmp_path
):
    """Python's answer (a body or its refusal) is the binary's: the hand-over forwards the bytes it read."""
    args = ["beta-note", "--section", "Applies when", "--body-file", "-", "--shrink"]
    compare(beside, machine, tmp_path, [Call(["note", "edit", *args], stdin=text)])


def test_a_note_with_a_byte_order_mark_is_edited_and_keeps_its_mark(lone, machine, tmp_path):
    rel = "knowledge/cache/beta-note.md"
    note = b"\xef\xbb\xbf" + knowledge("Beta holds", sections="x\n").encode()
    args = ["beta-note", "--claim", "Beta changes", "--shrink"]
    code, out, err = edited((lone, machine, tmp_path), args, stored(rel, note))
    assert (code, out, err) == (0, "beta-note\tedited claim\n", "")
    written = (store_of(tmp_path / "m") / rel).read_bytes()
    assert written.startswith(b"\xef\xbb\xbf---\n"), "the mark was dropped"
    assert b"claim: Beta changes\n" in written


def test_the_claim_is_replaced_with_white_space_collapsed(lone, machine, tmp_path):
    args = ["alpha-note", "--claim", "  Alpha   holds the cache warm for every reader today "]
    code, out, err = edited((lone, machine, tmp_path), args)
    assert (code, out, err) == (0, "alpha-note\tedited claim\n", "")
    text = text_of(tmp_path, "knowledge/cache/alpha-note.md")
    assert "claim: Alpha holds the cache warm for every reader today\n" in text


@pytest.mark.parametrize(
    "claim", ["Beta holds: always", "Beta 'holds' \"x\"", "ünï 日本", "yes", "12", "a #b"]
)
def test_claims_that_yaml_must_quote_are_written_as_python_writes_them(
    claim, lone, machine, tmp_path
):
    code, _, err = edited((lone, machine, tmp_path), ["beta-note", "--claim", claim, "--shrink"])
    assert (code, err) == (0, "")


@pytest.mark.parametrize(
    "topics", ["cache,queue", "queue, cache", "cache,cache", " cache , ", "cache,,queue"]
)
def test_topics_are_replaced(topics, lone, machine, tmp_path):
    code, out, err = edited((lone, machine, tmp_path), ["beta-note", "--topics", topics])
    assert (code, out, err) == (0, "beta-note\tedited topics\n", "")


@pytest.mark.parametrize(
    "args",
    [
        ["beta-note", "--claim=Beta changes"],
        ["beta-note", "--cla", "Beta changes"],
        ["beta-note", "--claim", "Beta", "--claim", "Beta changes"],
    ],
)
def test_an_equals_form_an_abbreviation_and_a_repeated_option_are_read_as_python_reads_them(
    args, lone, machine, tmp_path
):
    assert edited((lone, machine, tmp_path), [*args, "--shrink"])[0] == 0
    # the same share of words in another sentence: a section would refuse it, a claim takes it
    reworded = ["alpha-note", "--claim", "Alpha keeps the cache warm for each reader"]
    assert edited((lone, machine, tmp_path), reworded)[0] == 0


def test_the_options_combine_in_one_call_and_the_note_may_follow_them(lone, machine, tmp_path):
    args = [
        "--owner-approved",
        "--section",
        "Applies when",
        "--topics",
        "cache,queue",
        "--body-file",
        body_path(tmp_path),
        "--claim",
        "Alpha holds the cache warm for every reader",
        "alpha-note",
    ]
    code, out, err = edited((lone, machine, tmp_path), args, with_body("Sometimes.\n"))
    assert (code, out, err) == (0, "alpha-note\tedited section Applies when, claim, topics\n", "")


# --- the shrink guard ----------------------------------------------------------------------------------------------


def test_a_section_that_drops_words_a_sentence_or_a_link_is_refused_until_shrink_is_given(
    lone, machine, tmp_path
):
    args = ["alpha-note", "--section", "Long", "--body-file", body_path(tmp_path)]
    setup = together(
        with_body("The cache keeps the hot entries.\n"), forbidden("soft: none-here\n")
    )
    work = reset(machine, tmp_path / "m")
    setup(work)
    before = snapshot(work)
    code, out, err = edited((lone, machine, tmp_path), args, setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the new text drops ")
    assert err.endswith("; use --shrink if that is meant.\n")
    assert "the links https://example.org/design" in err
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"
    assert edited((lone, machine, tmp_path), [*args, "--shrink"], setup)[0] == 0


@pytest.mark.parametrize(
    "body",
    [
        LONG + "A new sentence that has more than six words in it.\n",
        LONG.replace("fills the slot again", "fills the slot once more"),
        LONG.replace("[the design](https://example.org/design)", "the design"),
        LONG.replace("https://example.org/design", "https://example.org/other"),
        LONG.replace("sizing rules", "sizing"),
    ],
)
def test_the_guard_judges_links_sentences_and_the_share_of_words(body, lone, machine, tmp_path):
    args = ["alpha-note", "--section", "Long", "--body-file", body_path(tmp_path)]
    code, _, err = edited((lone, machine, tmp_path), args, with_body(body))
    assert code in {0, 2}
    assert code == 0 or err.startswith("mem: the new text drops ")


def test_a_claim_is_guarded_by_words_and_links_but_not_by_sentences(lone, machine, tmp_path):
    args = ["alpha-note", "--claim", "Alpha"]
    code, _, err = edited((lone, machine, tmp_path), args)
    assert (code, err.startswith("mem: the new text drops ")) == (2, True)
    assert edited((lone, machine, tmp_path), [*args, "--shrink"])[0] == 0


# --- the refusals --------------------------------------------------------------------------------------------------

SECTION = ["--section", "Applies when", "--body-file"]
REFUSED = {
    "missing-note": (["no-such-note", "--claim", "x"], None, 2),
    "ambiguous-note": (["shared-name", "--claim", "x y"], None, 2),
    "claim-of-a-literature-note": (["2020-lovelace-cache-notes", "--claim", "x"], None, 2),
    "empty-claim": (["beta-note", "--claim", " "], None, 2),
    "unknown-topic": (["beta-note", "--topics", "nope"], None, 2),
    "unknown-topic-with-a-close-id": (["beta-note", "--topics", "cache,cach"], None, 2),
    "missing-ancestor": (["beta-note", "--topics", "queue"], None, 2),
    "other-domain": (["beta-note", "--topics", "other"], None, 2),
    "no-topic": (["beta-note", "--topics", ","], None, 2),
    "unknown-section": (
        ["beta-note", "--section", "Nope", "--body-file", "BODY"],
        with_body("x\n"),
        2,
    ),
    "repeated-heading": (
        ["twice-note", "--section", "Evidence", "--body-file", "BODY"],
        with_body("x\n"),
        2,
    ),
    "heading-only-in-code": (
        ["fenced-note", "--section", "Evidence", "--body-file", "BODY"],
        with_body("x\n"),
        2,
    ),
    "body-with-a-heading": (["beta-note", *SECTION, "BODY"], with_body("a\n## Other\nb\n"), 2),
    "empty-body": (["beta-note", *SECTION, "BODY"], with_body("  \n\n"), 2),
    "body-with-frontmatter": (["beta-note", *SECTION, "BODY"], with_body("---\nx: 1\n---\ny\n"), 2),
    "body-not-utf8": (["beta-note", *SECTION, "BODY"], with_body(b"\xff\xfe bad"), 2),
    "crlf-note": (
        ["beta-note", "--claim", "x"],
        stored("knowledge/cache/beta-note.md", b"---\r\nclaim: x\r\n---\r\n\r\nx\r\n"),
        2,
    ),
    "secret-in-the-body": (
        ["beta-note", *SECTION, "BODY"],
        with_body("token ghp_" + "a" * 36 + "\n"),
        4,
    ),
    "secret-in-the-claim": (["beta-note", "--claim", "ghp_" + "a" * 36], None, 4),
    "hard-term": (["beta-note", "--claim", "a zebra"], forbidden("zebra\n"), 4),
    "hard-term-approved": (
        ["beta-note", "--claim", "a zebra", "--owner-approved"],
        forbidden("zebra\n"),
        4,
    ),
    "soft-term": (["beta-note", "--claim", "a zebra"], forbidden("soft: zebra\n"), 5),
    "hard-term-in-the-section-name": (
        ["beta-note", "--section", "zebra", "--body-file", "BODY"],
        together(with_body("x\n"), forbidden("zebra\n")),
        4,
    ),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it_and_writes_nothing(case, lone, machine, tmp_path):
    args, setup, expected = REFUSED[case]
    args = [body_path(tmp_path) if word == "BODY" else word for word in args]

    def with_terms(work: Path) -> None:
        # the list is made by the first scan: a refusal must not be told apart by it
        forbidden("soft: nothing-matches-this\n")(work)
        if setup:
            setup(work)

    work = reset(machine, tmp_path / "m")
    with_terms(work)
    before = snapshot(work)
    code, out, err = edited((lone, machine, tmp_path), args, with_terms)
    assert (code, out) == (expected, "")
    assert err.startswith(("mem: ", "ambiguous: "))
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"


def test_a_soft_term_the_owner_approved_is_written(lone, machine, tmp_path):
    args = ["beta-note", "--claim", "a zebra", "--owner-approved", "--shrink"]
    assert edited((lone, machine, tmp_path), args, forbidden("soft: zebra\n"))[0] == 0


def test_the_forbidden_terms_list_is_made_even_when_the_note_is_refused(lone, machine, tmp_path):
    edited((lone, machine, tmp_path), ["no-such-note", "--claim", "x"])
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


# --- what the binary leaves to Python ------------------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was (files and folders) and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    named = [body_path(tmp_path / "beside") if word == "BODY" else word for word in args]
    compare(beside, machine, tmp_path / "beside", [Call(["note", "edit", *named])], setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    named = [os.path.join(work, "body.md") if word == "BODY" else word for word in args]
    [(code, _, err)] = execute(lone, machine, work, [Call(["note", "edit", *named])])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


USAGE_ERRORS = {
    # Python's own checks of the options (`_note_edit_options`): its usage error, the words kept, nothing written
    "no-options": {"args": ["beta-note"]},
    "section-without-a-body": {"args": ["beta-note", "--section", "Applies when"]},
    "body-without-a-section": {
        "args": ["beta-note", "--body-file", "BODY"],
        "setup": with_body("x\n"),
    },
}


@pytest.mark.parametrize("case", list(USAGE_ERRORS), ids=list(USAGE_ERRORS))
def test_the_usage_error_of_note_edit_is_python_s_and_writes_nothing(case, lone, machine, tmp_path):
    args = [body_path(tmp_path) if word == "BODY" else word for word in USAGE_ERRORS[case]["args"]]
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["note", "edit", *args])], USAGE_ERRORS[case].get("setup")
    )
    assert (code, out) == (2, "")
    assert "mem: error: " in err


SANDBOX_FILE_FIRST = {
    # the sandbox's file rule runs on every `*_file` argument before the command's own checks (`safe_io._file_refusal`)
    "body-without-a-section": ["beta-note", "--claim", "c", "--body-file", "/etc/hosts"],
    "body-only": ["beta-note", "--body-file", "/etc/hosts"],
    "section-and-body": ["beta-note", "--section", "Applies when", "--body-file", "/etc/hosts"],
}


@pytest.mark.parametrize("case", list(SANDBOX_FILE_FIRST), ids=list(SANDBOX_FILE_FIRST))
def test_a_sandboxed_body_file_is_refused_before_any_usage_error(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["note", "edit", *SANDBOX_FILE_FIRST[case]], env={"MEM_SANDBOX": "1"})],
    )
    assert (code, out) == (2, "")
    assert "outside the folders this session may read" in err


DEFERRED = {
    # the usage errors and the help are argparse's, worded differently by Python 3.12 and 3.15
    "help": {"args": ["--help"]},
    "dash-value": {"args": ["beta-note", "--claim", "-x"]},
    "missing-body-file": {
        "args": ["beta-note", "--section", "Applies when", "--body-file", "BODY"]
    },
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_in_note_edit_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    defers((lone, beside, machine, tmp_path), **DEFERRED[case])
