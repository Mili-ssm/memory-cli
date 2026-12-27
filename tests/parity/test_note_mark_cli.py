"""Differential test of the native `mem note confirm` and `mem note dispute` against the Python launcher (Rust port).

Same method as `test_unify_cli.py`: one machine (a project, a store with knowledge notes in the shapes the verbs read
differently, the generated indexes) is built once; each case resets a copy, runs the command through `mem-py`, resets
again and runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine (notes as their
canonical tagged form, the curation log as bytes with its time and group id masked, the usage log) are compared. The
native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary
writes nothing (files and folders) and hands the call over. Python takes no write lock for this command. The text of
an argparse usage error is Python's on every system (3.12 and 3.15 word it differently).
"""

from __future__ import annotations

import datetime
import re
from typing import TYPE_CHECKING

import parity.write_cli_world as world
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
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\n"
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')
URL = "https://example.org/paper"
FACT = "the paper reports 28.4 BLEU"
QUOTE = 'achieves 28.4 BLEU on "WMT 2014": a #1 result'
EVIDENCE = '- 2026-01-01 confirmed: older "line" ([example.org](https://example.org/old))\n'
DISPUTE = "[{date: '2026-01-01', fact: older, source: 'https://example.org/old', quote: older}]"


def knowledge(claim: str, *, sections: str, extra: str = "", updated: bool = True) -> str:
    stamp = "updated: '2026-12-01'\n" if updated else ""
    return (
        f"---\nclaim: {claim}\ntopics: [cache]\nconfidence: medium\nlevel: basic\norigin: research\n"
        f"{extra}{stamp}---\n\n## Claim\n\n{claim}.\n\n{sections}"
    )


STORE_FILES = {
    "knowledge/cache/alpha-note.md": knowledge(
        "Alpha holds", sections=f"## Evidence\n\n{EVIDENCE}\n## Applies when\n\nAlways.\n"
    ),
    "knowledge/cache/beta-note.md": knowledge(
        "Beta holds", sections="## Applies when\n\nAlways.\n"
    ),
    "knowledge/cache/empty-note.md": knowledge(
        "Empty holds", sections="## Evidence\n\n## Applies when\n\nAlways.\n"
    ),
    "knowledge/cache/bare-note.md": knowledge(
        "Bare holds",
        sections="## Evidence \t\nSolo line.\n\n\n\n## Applies when\n\nAlways.\n",
        updated=False,
    ),
    "knowledge/cache/twice-note.md": knowledge(
        "Twice holds", sections="## Evidence\n\nOne.\n\n##  Evidence\n\nTwo.\n"
    ),
    "knowledge/cache/fenced-note.md": knowledge(
        "Fenced holds", sections="```\n## Evidence\n```\n\n## Applies when\n\nAlways.\n"
    ),
    "knowledge/cache/disputed-note.md": knowledge(
        "Disputed holds", sections="## Applies when\n\nAlways.\n", extra=f"disputed: {DISPUTE}\n"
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
    return build(tmp_path_factory.mktemp("note-mark-cli"))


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


def marks(
    verb: str, note: str = "alpha-note", *, fact: str = FACT, source: str = URL, quote: str = QUOTE
) -> list[str]:
    return ["note", verb, note, "--fact", fact, "--source", source, "--quote", quote]


def marked(rig, args, setup=None):
    lone, machine, tmp_path = rig
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)], setup)
    return code, out, err


def text_of(tmp_path: Path, rel: str) -> str:
    return (store_of(tmp_path / "m") / rel).read_text("utf-8")


# --- what the verbs write ------------------------------------------------------------------------------------------


def test_confirm_appends_the_evidence_line_with_the_undo_entry_and_the_usage_line(
    lone, machine, tmp_path
):
    code, out, err = marked((lone, machine, tmp_path), marks("confirm"))
    assert (code, out, err) == (0, "alpha-note\tconfirmed\n", "")
    text = text_of(tmp_path, "knowledge/cache/alpha-note.md")
    today = world.TODAY.isoformat()
    line = f'- {today} confirmed: {FACT} "{QUOTE}" ([example.org]({URL}))\n'
    assert text.split("## Evidence\n\n")[1].startswith(EVIDENCE + line)
    assert f"updated: '{today}'" in text
    assert '"action": "note-edit"' in text_of(tmp_path, ".curation-log")
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "note", "action": "confirm"' in usage


@pytest.mark.parametrize(
    "note",
    [
        "beta-note",
        "empty-note",
        "bare-note",
        "knowledge/cache/alpha-note.md",
        "alph",
        "alpha-note.md",
    ],
)
def test_confirm_adds_to_an_evidence_section_or_makes_one(note, lone, machine, tmp_path):
    code, out, err = marked((lone, machine, tmp_path), marks("confirm", note))
    assert (code, err) == (0, "")
    assert out.endswith("\tconfirmed\n")


def test_dispute_sets_the_field_and_a_second_one_adds_an_entry(lone, machine, tmp_path):
    calls = [
        Call(marks("dispute")),
        Call(marks("dispute", source="https://example.org:8080/two?x=1#y")),
    ]
    results = compare(lone, machine, tmp_path, calls)
    assert [(code, out, err) for code, out, err in results] == [
        (0, "alpha-note\tdisputed\n", ""),
        (0, "alpha-note\tdisputed\n", ""),
    ]
    assert text_of(tmp_path, "knowledge/cache/alpha-note.md").count("disputed: [{date: ") == 1


def test_dispute_adds_to_an_existing_list_and_clear_removes_the_field(lone, machine, tmp_path):
    calls = [
        Call(marks("dispute", "disputed-note", fact="ünï 日本 fact: x", quote="it's 'both' \"q\"")),
        Call(["note", "dispute", "disputed-note", "--clear"]),
        Call(["note", "dispute", "disputed-note", "--clear"]),
    ]
    results = compare(lone, machine, tmp_path, calls)
    assert [code for code, _, _ in results] == [0, 0, 2]
    assert results[1][1] == "disputed-note\tcleared the dispute\n"
    assert results[2][2] == "mem: knowledge/cache/disputed-note.md is not disputed\n"


def test_a_note_with_a_disputed_field_python_replaces_is_written_as_python_writes_it(
    lone, machine, tmp_path
):
    code, _, err = marked(
        (lone, machine, tmp_path),
        marks("dispute", "beta-note"),
        stored(
            "knowledge/cache/beta-note.md",
            knowledge("Beta holds", sections="x\n", extra="disputed: just text\n"),
        ),
    )
    assert (code, err) == (0, "")


def test_an_equals_form_and_an_abbreviation_are_read_as_python_reads_them(lone, machine, tmp_path):
    args = ["note", "confirm", "alpha-note", f"--fact={FACT}", "--sou", URL, "--quote", "q"]
    assert marked((lone, machine, tmp_path), args)[0] == 0


def test_white_space_in_the_texts_is_collapsed(lone, machine, tmp_path):
    args = marks("confirm", fact="  a \t b\u00a0 c  ", quote="x   y", source=URL)
    assert marked((lone, machine, tmp_path), args)[0] == 0
    assert 'confirmed: a b c "x y" ' in text_of(tmp_path, "knowledge/cache/alpha-note.md")


def test_the_note_may_follow_the_options(lone, machine, tmp_path):
    args = ["note", "confirm", "--fact", FACT, "--source", URL, "--quote", QUOTE, "alpha-note"]
    assert marked((lone, machine, tmp_path), args)[0] == 0


# --- the refusals --------------------------------------------------------------------------------------------------

REFUSED = {
    "empty-fact": (marks("confirm", fact=" "), None, 2),
    "empty-quote": (marks("dispute", quote=""), None, 2),
    "ftp-source": (marks("confirm", source="ftp://example.org/x"), None, 2),
    "no-scheme": (marks("confirm", source="example.org/x"), None, 2),
    "capital-scheme": (marks("confirm", source="HTTP://example.org/x"), None, 2),
    "no-host": (marks("dispute", source="https://"), None, 2),
    "no-host-path": (marks("dispute", source="https:///path"), None, 2),
    "missing-note": (marks("confirm", "no-such-note"), None, 2),
    "ambiguous-note": (marks("dispute", "shared-name"), None, 2),
    "literature-note": (marks("confirm", "2020-lovelace-cache-notes"), None, 2),
    "repeated-heading": (marks("confirm", "twice-note"), None, 2),
    "heading-only-in-code": (marks("confirm", "fenced-note"), None, 2),
    "crlf-note": (
        marks("dispute", "beta-note"),
        stored("knowledge/cache/beta-note.md", b"---\r\nclaim: x\r\n---\r\n\r\nx\r\n"),
        2,
    ),
    "secret": (marks("confirm", quote="token ghp_" + "a" * 36), None, 4),
    "hard-term": (marks("confirm", fact="a zebra"), forbidden("zebra\n"), 4),
    "hard-term-approved": (
        [*marks("confirm", fact="a zebra"), "--owner-approved"],
        forbidden("zebra\n"),
        4,
    ),
    "secret-in-the-source": (
        marks("dispute", source="https://example.org/ghp_" + "a" * 36),
        None,
        4,
    ),
    "soft-term": (marks("dispute", fact="a zebra"), forbidden("soft: zebra\n"), 5),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it_and_writes_nothing(case, lone, machine, tmp_path):
    args, setup, expected = REFUSED[case]

    def with_terms(work: Path) -> None:
        # the list is made by the first scan: a refusal must not be told apart by it
        forbidden("soft: nothing-matches-this\n")(work)
        if setup:
            setup(work)

    work = reset(machine, tmp_path / "m")
    with_terms(work)
    before = snapshot(work)
    code, out, err = marked((lone, machine, tmp_path), args, with_terms)
    assert (code, out) == (expected, "")
    assert err.startswith(("mem: ", "ambiguous: "))
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"


def test_a_note_with_a_byte_order_mark_is_marked_and_keeps_its_mark(lone, machine, tmp_path):
    """Python reads past the mark and writes it back; an editor on Windows adds one, so it must not be refused."""
    rel = "knowledge/cache/beta-note.md"
    note = b"\xef\xbb\xbf" + knowledge("Beta holds", sections="x\n").encode()
    code, out, err = marked(
        (lone, machine, tmp_path), marks("confirm", "beta-note"), stored(rel, note)
    )
    assert (code, out, err) == (0, "beta-note\tconfirmed\n", "")
    written = (store_of(tmp_path / "m") / rel).read_bytes()
    assert written.startswith(b"\xef\xbb\xbf---\n"), "the mark was dropped"
    assert b"confirmed: " in written


def test_a_soft_term_the_owner_approved_is_written(lone, machine, tmp_path):
    args = [*marks("dispute", fact="a zebra"), "--owner-approved"]
    assert marked((lone, machine, tmp_path), args, forbidden("soft: zebra\n"))[0] == 0


def test_the_forbidden_terms_list_is_made_even_when_the_note_is_refused(lone, machine, tmp_path):
    marked((lone, machine, tmp_path), marks("confirm", "no-such-note"))
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


# --- what the binary leaves to Python -------------------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was (files and folders) and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    compare(beside, machine, tmp_path / "beside", [Call(args)], setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


@pytest.mark.parametrize("url", ["https://exämple.org/x", "https://[::1]/x"])
def test_a_source_with_accents_or_an_ipv6_host_is_written_as_python_writes_it(
    url, lone, machine, tmp_path
):
    code, _, err = marked((lone, machine, tmp_path), marks("confirm", source=url))
    assert (code, err) == (0, "")
    assert url in text_of(tmp_path, "knowledge/cache/alpha-note.md")


def test_a_source_with_a_space_is_refused_before_any_write(lone, machine, tmp_path):
    call = Call(marks("confirm", source="https://example.org/a b"))
    answered(lone, machine, tmp_path, call, None, 2, "the source must be an http(s) URL")


STRAY_DISPUTES = {
    "non-string": "[1, 2]",
    "nested-list": "[[a, b], [c]]",
    "mapping-with-non-text": "[{date: 2026-01-01, fact: 3, zeta: null}, {b: 1, a: [x]}]",
    "empty-string": "['']",
    "mixed-with-valid": f"[x, {DISPUTE[1:-1]}, 4.5, true]",
}


@pytest.mark.parametrize("field", STRAY_DISPUTES.values(), ids=STRAY_DISPUTES.keys())
def test_a_dispute_is_written_beside_stray_entries_as_python_writes_it(
    field, lone, machine, tmp_path
):
    code, out, err = marked(
        (lone, machine, tmp_path),
        marks("dispute", "beta-note"),
        stored(
            "knowledge/cache/beta-note.md",
            knowledge("Beta holds", sections="x\n", extra=f"disputed: {field}\n"),
        ),
    )
    assert (code, out, err) == (0, "beta-note\tdisputed\n", "")


USAGE_ERRORS = {
    # Python's own checks of the options (`_note_mark_require_options`): its usage error, the words kept, nothing written
    "no-options": ["note", "confirm", "alpha-note"],
    "dispute-without-options": ["note", "dispute", "alpha-note"],
    "confirm-without-a-quote": ["note", "confirm", "alpha-note", "--fact", "f", "--source", "s"],
    "clear-with-texts": [*marks("dispute"), "--clear"],
}


@pytest.mark.parametrize("case", list(USAGE_ERRORS), ids=list(USAGE_ERRORS))
def test_the_usage_error_of_note_marks_is_python_s_and_writes_nothing(
    case, lone, machine, tmp_path
):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(USAGE_ERRORS[case])])
    assert (code, out) == (2, "")
    assert "mem: error: " in err


DEFERRED = {
    # the usage errors and the help are argparse's, worded differently by Python 3.12 and 3.15
    "help": {"args": ["note", "confirm", "--help"]},
    "confirm-clear": {"args": ["note", "confirm", "alpha-note", "--clear"]},
    "dash-value": {"args": marks("confirm", quote="-q")},
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_in_note_marks_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    defers((lone, beside, machine, tmp_path), **DEFERRED[case])
