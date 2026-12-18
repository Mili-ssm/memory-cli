"""Differential test of the native `mem synthesis add` and `mem synthesis append` against the Python launcher (Task 12d2b
of the Rust port plan).

Same method as `test_synthesis_new_cli.py`: one machine (a project, a store with a topic tree, two notes and two
syntheses, a data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and
runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine (syntheses as their
canonical tagged form, the curation log and the usage log as bytes) are compared. The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing and hands the call
over. A text on standard input is read first, then decided: native when it passes the same checks, and when the
binary defers after reading it, `mem-py` runs as a child and gets the bytes (Task 12d2b3). The note options of `add`, a part Python may accept that the binary does not judge (a backslash; a
character whose class the port does not know) and a file Python cannot load are Python's; every refusal of Python's
for the call is the binary's own, worded as Python words it. Escapes in link targets (`%23`, `%25xx`) are judged as
Python judges them, and a target that unquotes to a NUL is refused by the binary.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
from typing import TYPE_CHECKING, Any

import pytest
from parity.odd_input_refusal import refused_naming
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    environment,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
    write_launcher,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nloose: null\n"
LRU = "../knowledge/cache/lru.md"
NOTE = "---\nclaim: LRU evicts the oldest.\n---\n\nBody.\n"
QUEUES = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n\n"
    f"## Cited\n\nCaches evict.\n\nSources: [LRU]({LRU})\n\n"
    "## Last\n\nFinal words.\n\nSources: https://example.org/queues\n"
)
SHARDS = (
    "---\ntitle: Shards\ntopics: [shard]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nOnly the summary.\n"
)
SOURCES = "Sources: experience 2026-12-01"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in {
        "knowledge/cache/lru.md": NOTE,
        "literature/cache/paper.md": NOTE,
        "syntheses/queues.md": QUEUES,
        "syntheses/shards.md": SHARDS,
    }.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-add-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def body(text: str | bytes) -> Callable[[Path], None]:
    """Setup: the text file the call reads, `body.md` in the project."""

    def setup(work: Path) -> None:
        data = text if isinstance(text, bytes) else text.encode("utf-8")
        (work / "home" / "proj" / "body.md").write_bytes(data)

    return setup


def store_file(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def add(target: str = "s:queues", section: str = "Hot path", *more: str) -> list[str]:
    return ["synthesis", "add", target, "--section", section, "--body-file", "body.md", *more]


def append(target: str = "s:queues#basics", *more: str) -> list[str]:
    return ["synthesis", "append", target, "--body-file", "body.md", *more]


def run_one(lone, machine, tmp_path, args, text, **options):
    setup = together(body(text), options.pop("setup", None) or (lambda _: None))
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def part(text: str = "Hot paths dominate.", sources: str = SOURCES) -> str:
    return f"{text}\n\n{sources}\n"


# --- what `add` writes ---------------------------------------------------------------------------------------------


def test_a_section_is_added_with_a_log_line_a_new_date_and_a_usage_line(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, add(), part())
    assert (code, out, err) == (0, "s:queues#hot-path\tadded\n", "")
    work = tmp_path / "m"
    text = (store_of(work) / "syntheses" / "queues.md").read_text("utf-8")
    assert "updated: '2026-12-06'" in text and text.endswith(f"## Hot path\n\n{part()}")
    log = (store_of(work) / "syntheses" / ".curation-log").read_text("utf-8")
    assert '"action": "add", "handle": "queues", "before": "---\\ntitle: Queues' in log
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "synthesis", "action": "add"' in usage


@pytest.mark.parametrize(
    ("section", "text"),
    [
        ("  Hot   Path: v2 ", part()),
        ("Hot path", part(sources=f"Sources: [LRU]({LRU})")),
        ("Hot path", part(sources=f"Sources: [LRU]({LRU}), experience 2026-12-01")),
        ("Hot path", part(sources="Sources: [Paper](../literature/cache/paper.md#top)")),
        ("Hot path", part(sources="Sources: [Site](https://example.org/a), [x](https://e.org)")),
        ("Hot path", part(sources="Sources: https://example.org/page.")),
        ("Hot path", part(sources="Sources: experience 2026-12-01, https://example.org/p")),
        ("A", part("Líneas con acentos y 日本語.")),
        ("Ruta crítica", part()),
        ("Ñandú ü", part()),
        ("Hot path 日本語", part()),
        ("Fast 😀 path", part()),
        ("\uff28\uff2f\uff34 \uff30\uff21\uff34\uff28", part()),
        ("Straße İstanbul ǅ", part()),
        ("Hot path", "- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n" + SOURCES + "\n"),
        ("Hot path", "Text\n\n\n" + SOURCES + "\n\n\n"),
        ("Hot path", "\n\n" + part()),
        ("Hot path", part().rstrip("\n")),
        ("Hot path", "x" * 3000 + "\n\n" + SOURCES + "\n"),
        ("Hot path", part(sources="Sources: [1](https://example.org/x)")),
        ("Hot path", "A\rB.\r\n\r\n" + SOURCES + "\r\n"),
        ("Hot path", "B claim.\r\nC claim.\r\n\r\n" + SOURCES + "\n"),
        ("Hot path", "\r\n\r\n" + part().replace("\n", "\r\n")),
        ("Hot path", "\n" + part() + "\r\n\n"),
        ("Hot path", part(sources="Sources: [x](https://)")),
        ("Hot path", part(sources="Sources: experience 2026-12-01 [open")),
        ("Hot path", part(sources="Sources: see https://example.org/, then")),
        ("1999", part()),
        ("Summary two", part()),
        ("- dash", part()),
        ("-5", part()),
    ],
    ids=str,
)
def test_every_text_and_heading_is_written_as_python_does(section, text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, add(section=section), text)
    assert code == 0, err


STORED = {
    "no-final-newline": ("queues", QUEUES.rstrip("\n")),
    "blank-lines-at-the-end": ("queues", QUEUES + "\n\n"),
    "quoted-date": ("queues", QUEUES.replace("updated: 2026-12-02", 'updated: "2026-12-02"')),
    "date-with-a-comment": (
        "queues",
        QUEUES.replace("updated: 2026-12-02", "updated:    2026-12-02   # c"),
    ),
    "another-field": (
        "queues",
        QUEUES.replace("updated: 2026-12-02\n", "updated: 2026-12-02\nowner: me\n"),
    ),
    "open-fence-at-the-end": ("queues", QUEUES + "\n```\n## code\n"),
    # Python decodes the bytes and keeps the `\r` of every line
    "crlf": ("queues", QUEUES.replace("\n", "\r\n")),
    "crlf-without-a-final-newline": ("queues", QUEUES.replace("\n", "\r\n").rstrip("\r\n")),
    "crlf-with-blank-lines-at-the-end": ("queues", QUEUES.replace("\n", "\r\n") + "\r\n\r\n"),
    "crlf-in-the-body-only": ("queues", QUEUES.replace("\n\n## ", "\r\n\r\n## ")),
    "crlf-with-a-quoted-date": (
        "queues",
        QUEUES.replace("updated: 2026-12-02", "updated: '2026-12-02'").replace("\n", "\r\n"),
    ),
    "only-the-summary": ("shards", SHARDS),
}


@pytest.mark.parametrize("case", list(STORED))
def test_the_file_is_extended_as_it_was_stored(case, lone, machine, tmp_path):
    name, stored = STORED[case]
    setup = store_file(f"syntheses/{name}.md", stored)
    code, _, err = run_one(lone, machine, tmp_path, add(f"s:{name}"), part(), setup=setup)
    assert code == 0, err
    if re.search(r"^updated:[^\n]*\r\n", stored, re.MULTILINE):
        # the compare reads a frontmatter as YAML: check here that the CR of the rewritten date stays, as in Python
        written = (tmp_path / "m" / "home" / "store" / "syntheses" / f"{name}.md").read_bytes()
        assert re.search(rb"^updated: '[0-9-]+'\r\n", written, re.MULTILINE), written


def test_the_reference_may_leave_out_its_prefix(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, add("queues"), part())
    assert (code, out, err) == (0, "s:queues#hot-path\tadded\n", "")


def test_a_long_section_is_warned_about(lone, machine, tmp_path):
    text = ("word " * 900).strip() + "\n\n" + SOURCES + "\n"
    code, out, err = run_one(lone, machine, tmp_path, add(), text)
    assert code == 0 and out == "s:queues#hot-path\tadded\n"
    assert "has 903 words: consider splitting it" in err


def test_the_log_gets_a_line_after_the_earlier_ones(lone, machine, tmp_path):
    old = '{"t": "2026-01-01T00:00:00Z", "action": "x", "handle": "h", "before": "b"}\n'
    setup = store_file("syntheses/.curation-log", old)
    code, _, err = run_one(lone, machine, tmp_path, add(), part(), setup=setup)
    assert code == 0, err
    log = (store_of(tmp_path / "m") / "syntheses" / ".curation-log").read_text("utf-8")
    assert log.startswith(old) and log.count("\n") == 2


def test_two_calls_in_a_row_add_two_sections(lone, machine, tmp_path):
    calls = [Call(add()), Call(add(section="Cold path"))]
    results = compare(lone, machine, tmp_path, calls, body(part()))
    assert [code for code, _, _ in results] == [0, 0]


def test_approved_soft_term_goes_through(lone, machine, tmp_path):
    setup = lambda work: _terms(work, "soft: zebra\n")
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        add("s:queues", "Hot path", "--owner-approved"),
        part("A zebra."),
        setup=setup,
    )
    assert code == 0, err


def _terms(work: Path, text: str) -> None:
    path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def test_the_forbidden_terms_list_is_made_when_there_is_none(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, add(), part())
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def test_a_usage_log_that_is_turned_off_stays_empty(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, add(), part(), env={"MEM_USAGE_LOG": "0"})
    assert not (tmp_path / "m" / "home" / "data" / "usage").exists()


def test_the_call_from_another_folder_marks_the_usage_line_outside(lone, machine, tmp_path):
    args = add()
    args[args.index("body.md")] = "../proj/body.md"
    run_one(lone, machine, tmp_path, args, part(), where="elsewhere")
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"outside": true' in usage


# --- what `append` writes ------------------------------------------------------------------------------------------


def test_text_is_appended_to_a_section_before_its_sources(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, append(), "More about queues.\n")
    assert (code, out, err) == (0, "s:queues#basics\tappended\n", "")
    text = (store_of(tmp_path / "m") / "syntheses" / "queues.md").read_text("utf-8")
    assert "Queues order work.\n\nMore about queues.\n\nSources: experience 2026-11-30\n" in text
    assert "updated: '2026-12-06'" in text
    log = (store_of(tmp_path / "m") / "syntheses" / ".curation-log").read_text("utf-8")
    assert '"action": "append", "handle": "queues"' in log


@pytest.mark.parametrize(
    ("target", "text"),
    [
        ("s:queues#basics", "More.\n\nSources: experience 2026-12-01\n"),
        ("s:queues#basics", "More.\n\nSources: experience 2026-11-30\n"),
        ("s:queues#basics", f"More.\n\nSources: [LRU]({LRU}), https://example.org/x\n"),
        ("s:queues#basics", "More.\n\nSources: https://example.org/x,experience 2026-12-02\n"),
        ("s:queues#basics", "Sources: experience 2026-12-05\n"),
        (
            "s:queues#cited",
            f"More.\n\nSources: [Paper](../literature/cache/paper.md), [LRU]({LRU})\n",
        ),
        ("s:queues#cited", "More text here.\n"),
        ("s:queues#last", "Final again.\n\n\n"),
        ("s:queues#summary", "More summary [with](a-link.md) in it.\n"),
        ("s:queues#summary", "Summary again.\n\nSources: experience 2026-12-05\n"),
        ("s:shards#summary", "More.\n"),
        ("s:queues#basics", "- item\n- item two\n\nSources: experience 2026-12-01"),
        ("s:queues#basics", "Línea con acento.\n"),
        ("s:queues#basics", "B claim.\r\nC claim."),
        ("s:queues#basics", "\r\n\r\nB claim.\r\n\r\n"),
        ("s:queues#basics", "B claim.\rC claim.\n"),
        ("s:queues#basics", "B claim.\r\nC claim.\r\n\r\nSources: experience 2026-12-01\r\n"),
    ],
    ids=str,
)
def test_every_appended_text_is_merged_as_python_does(target, text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, append(target), text)
    assert code == 0, err


@pytest.mark.parametrize(
    ("target", "text"),
    [
        ("s:queues#basics", "More.\n"),
        ("s:queues#basics", "More.\n\nSources: experience 2026-12-05\n"),
        (
            "s:queues#cited",
            f"More.\n\nSources: [Paper](../literature/cache/paper.md), [LRU]({LRU})\n",
        ),
        ("s:queues#last", "Final again.\n"),
        ("s:queues#summary", "More summary.\n"),
    ],
    ids=str,
)
def test_text_is_appended_to_a_file_with_carriage_returns_as_python_appends_it(
    target, text, lone, machine, tmp_path
):
    setup = store_file("syntheses/queues.md", QUEUES.replace("\n", "\r\n").encode())
    code, _, err = run_one(lone, machine, tmp_path, append(target), text, setup=setup)
    assert code == 0, err


@pytest.mark.parametrize("crlf", [False, True], ids=["bom", "bom-and-crlf"])
def test_text_is_appended_to_a_file_with_a_byte_order_mark_as_python_appends_it(
    crlf, lone, machine, tmp_path
):
    text = "\ufeff" + (QUEUES.replace("\n", "\r\n") if crlf else QUEUES)
    setup = store_file("syntheses/queues.md", text.encode())
    code, _, err = run_one(lone, machine, tmp_path, append(), "More.\n", setup=setup)
    assert code == 0, err


def test_a_long_section_of_a_file_with_carriage_returns_is_warned_about(lone, machine, tmp_path):
    long = QUEUES.replace("Queues order work.", ("word " * 790).strip())
    setup = store_file("syntheses/queues.md", long.replace("\n", "\r\n").encode())
    code, _, err = run_one(lone, machine, tmp_path, append(), ("more " * 20) + "\n", setup=setup)
    assert code == 0 and "words: consider splitting it" in err


def test_a_long_section_after_an_append_is_warned_about(lone, machine, tmp_path):
    setup = store_file(
        "syntheses/queues.md", QUEUES.replace("Queues order work.", ("word " * 790).strip())
    )
    code, _, err = run_one(lone, machine, tmp_path, append(), ("more " * 20) + "\n", setup=setup)
    assert code == 0 and "words: consider splitting it" in err


def test_the_summary_may_be_appended_to_without_sources(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, append("s:shards#summary"), "A second line.\n")
    assert code == 0, err


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, text="x\n", *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = together(body(text), options.pop("setup", None) or (lambda _: None))
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def log_is_a_folder(work: Path) -> None:
    (store_of(work) / "syntheses" / ".curation-log").mkdir()


def log_is_a_link(work: Path) -> None:
    if os.name == "nt":
        pytest.skip("a symlink needs privileges on Windows")
    (store_of(work) / "elsewhere.log").write_text("", encoding="utf-8")
    (store_of(work) / "syntheses" / ".curation-log").symlink_to(store_of(work) / "elsewhere.log")


DEFERRED_ADD = {
    "missing-section-option": (
        ["synthesis", "add", "s:queues", "--body-file", "body.md"],
        part(),
        {},
    ),
    "help": (["synthesis", "add", "--help"], part(), {}),
    "log-is-a-folder": (add(), part(), {"setup": log_is_a_folder, "oracle": False}),
}


@pytest.mark.parametrize(
    ("args", "text"), [(add(), part()), (append(), "More.\n")], ids=["add", "append"]
)
def test_a_sandboxed_session_writes_what_python_writes(args, text, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, args, text, env={"MEM_SANDBOX": "1"})
    assert code == 0


def test_an_equals_form_option_in_add_is_written_as_python_writes_it(lone, machine, tmp_path):
    args = ["synthesis", "add", "s:queues", "--section=H", "--body-file", "body.md"]
    code, _, err = run_one(lone, machine, tmp_path, args, part())
    assert code == 0, err


@pytest.mark.parametrize(
    "args",
    [add("s:queues", "H", "--section", "again"), add("s:queues", "H", "--body", "body.md")],
    ids=["repeated-option", "abbreviated-repeat"],
)
def test_a_repeated_option_in_add_keeps_its_last_value_as_python_does(
    args, lone, machine, tmp_path
):
    code, _, err = run_one(lone, machine, tmp_path, args, part())
    assert code == 0, err


def test_an_origin_without_the_note_options_changes_nothing_as_python_does(lone, machine, tmp_path):
    args = add("s:queues", "H", "--origin", "research")
    code, _, err = run_one(lone, machine, tmp_path, args, part())
    assert code == 0, err


def test_an_origin_outside_its_choices_is_python_s_usage_error(lone, beside, machine, tmp_path):
    args = add("s:queues", "H", "--origin", "dream")
    defers((lone, beside, machine, tmp_path), args, part())


def test_an_empty_origin_is_python_s_usage_error(lone, beside, machine, tmp_path):
    args = add("s:queues", "H", "--origin", "")
    defers((lone, beside, machine, tmp_path), args, part())


NOTE_OPTIONS_REFUSED = {
    "note-slug-alone": add("s:queues", "H", "--note-slug", "n"),
    "level-alone": add("s:queues", "H", "--level", "basic"),
    "text-from-standard-input": [
        "synthesis",
        "add",
        "s:queues",
        "--section",
        "Hot path",
        "--body-file",
        "-",
        "--note-slug",
        "n",
    ],
}


@pytest.mark.parametrize("case", list(NOTE_OPTIONS_REFUSED))
def test_some_of_the_note_options_are_a_usage_error_as_python_gives_it(
    case, lone, machine, tmp_path
):
    """Python refuses before it reads the text or writes: exit 2, the message on stderr, nothing left behind."""
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(NOTE_OPTIONS_REFUSED[case], stdin=part())], body(part())
    )
    assert (code, out) == (2, "") and "go together" in err


@pytest.mark.parametrize(
    "case",
    [
        (
            ["synthesis", "append", "s:queues#basics", "--body-file", "body x.md", "--level", "x"],
            "hand-over (byte-exact): an option argparse refuses",
            "the note options go",
        ),
    ],
    ids=["append-has-no-note-options"],
)
def test_a_line_python_refuses_is_not_named_as_a_missing_feature(
    case, lone, beside, machine, tmp_path
):
    args, named, absent = case
    defers((lone, beside, machine, tmp_path), args, part())
    work = reset(machine, tmp_path / "named")
    body(part())(work)
    [(_, _, err)] = execute(lone, machine, work, [Call(args)])
    if "usage: " not in err:  # a refusal the binary answers itself names no feature at all
        assert named in err, err
    assert absent not in err, err


def test_a_section_added_with_its_note_names_why_it_is_left_to_python(
    lone, beside, machine, tmp_path
):
    note = [
        "--note-slug",
        "n",
        "--note-claim",
        "A claim",
        "--confidence",
        "high",
        "--level",
        "basic",
    ]
    note += ["--note-body-file", "body.md"]
    args = add("s:queues", "H", *note)
    defers((lone, beside, machine, tmp_path), args, part())
    work = reset(machine, tmp_path / "named")
    body(part())(work)
    [(_, _, err)] = execute(lone, machine, work, [Call(args)])
    assert "hand-over (unported): a section added together with its note" in err


def test_a_curation_log_that_is_a_link_is_refused_before_any_write(lone, beside, machine, tmp_path):
    """Python writes the part and then fails on the log; a store file is a plain file on every system."""
    setup = together(body(part()), log_is_a_link)
    refused_naming((lone, beside, machine, tmp_path), add(), setup, ".curation-log")


@pytest.mark.parametrize("case", list(DEFERRED_ADD))
def test_what_the_binary_leaves_to_python_in_add_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, text, options = DEFERRED_ADD[case]
    defers((lone, beside, machine, tmp_path), args, text, **options)


DEFERRED_APPEND = {
    "section-option": (append("s:queues#basics", "--section", "H"), "More.\n", {}),
    "log-is-a-folder": (append(), "More.\n", {"setup": log_is_a_folder, "oracle": False}),
}


def test_an_equals_form_option_in_append_is_written_as_python_writes_it(lone, machine, tmp_path):
    args = ["synthesis", "append", "s:queues#basics", "--body-file=body.md"]
    code, _, err = run_one(lone, machine, tmp_path, args, "More.\n")
    assert code == 0, err


@pytest.mark.parametrize("case", list(DEFERRED_APPEND))
def test_what_the_binary_leaves_to_python_in_append_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, text, options = DEFERRED_APPEND[case]
    defers((lone, beside, machine, tmp_path), args, text, **options)


# What Python refuses, answered by the binary with Python's words, exit code and no write.
REFUSED_ADD_NATIVELY = {
    "broken-synthesis": (
        add(),
        part(),
        {"setup": store_file("syntheses/queues.md", "---\ntitle: [oops\n---\n")},
    ),
    "synthesis-without-summary": (
        add(),
        part(),
        {"setup": store_file("syntheses/queues.md", QUEUES.replace("## Summary", "## Intro"))},
    ),
    "broken-synthesis-with-carriage-returns": (
        add(),
        part(),
        {"setup": store_file("syntheses/queues.md", b"---\r\ntitle: [oops\r\n---\r\n")},
    ),
    "an-empty-url": (add(), part(sources="Sources: see https://, x"), {}),
    "bad-handle": (add("s:Bad Handle"), part(), {}),
    "body-with-a-fence": (add(), "---\nx\n---\n" + part(), {}),
    "bracket-in-the-body": (add(), part("An array a[0] holds it."), {}),
    "empty-body": (add(), "  \n\n", {}),
    "empty-body-file-name": ([*add()[:-1], ""], part(), {}),
    "empty-handle": (add("s:queues", "!!!"), part(), {}),
    "han-only-heading": (add("s:queues", "日本語"), part(), {}),
    "emoji-only-heading": (add("s:queues", "😀"), part(), {}),
    "existing-handle-in-other-case-and-accents": (
        add("s:queues", "RÉSUMÉ"),
        part(),
        {"setup": store_file("syntheses/queues.md", QUEUES + "\n## Resume\n\ntext\n")},
    ),
    "existing-accented-handle": (
        add("s:queues", "resume"),
        part(),
        {"setup": store_file("syntheses/queues.md", QUEUES + "\n## Résumé\n\ntext\n")},
    ),
    "empty-heading": (add("s:queues", ""), part(), {}),
    "existing-handle": (add("s:queues", "Basics!"), part(), {}),
    "experience-with-a-bad-date": (add(), part(sources="Sources: experience 2026-13-45"), {}),
    "heading-in-the-text": (add(), "## Inner\n\ntext\n\n" + SOURCES + "\n", {}),
    "missing-body-file": ([*add()[:-1], "nowhere.md"], part(), {}),
    "missing-note": (add(), part(sources="Sources: [x](../knowledge/cache/none.md)"), {}),
    "no-sources": (add(), "Just text.\n", {}),
    "no-synthesis": (add("s:nowhere"), part(), {}),
    "note-outside-the-folders": (add(), part(sources="Sources: [x](../topics.yaml)"), {}),
    "note-outside-the-store": (add(), part(sources="Sources: [x](../../../etc/hosts)"), {}),
    "section-in-the-reference": (add("s:queues#basics"), part(), {}),
    "sources-without-a-citation": (add(), part(sources="Sources: nothing here"), {}),
    "summary-handle": (add("s:queues", "summary"), part(), {}),
    "two-spaces-in-experience": (add(), part(sources="Sources: experience  2026-12-01"), {}),
    "word-after-the-date": (add(), part(sources="Sources: experience 2026-12-011"), {}),
    "word-before-experience": (add(), part(sources="Sources: inexperience 2026-12-01"), {}),
    "hard-term": (add(), part("A zebra."), {"setup": lambda w: _terms(w, "zebra\n")}),
    "hard-term-in-the-heading": (
        add("s:queues", "Zebra"),
        part(),
        {"setup": lambda w: _terms(w, "zebra\n")},
    ),
    "secret": (add(), part("password: hunter2hunter2"), {}),
    "secret-in-the-heading": (add("s:queues", "password: hunter2hunter2"), part(), {}),
    "soft-term-unapproved": (
        add(),
        part("A zebra."),
        {"setup": lambda w: _terms(w, "soft: zebra\n")},
    ),
    "body-is-not-utf8": (add(), b"Texto \xff roto.\n\n" + SOURCES.encode() + b"\n", {}),
    "the-same-missing-link-twice": (
        add(),
        part(
            "One.",
            "Sources: [x](../knowledge/cache/none.md), [y](../knowledge/cache/none.md), experience 2026-12-01",
        ),
        {},
    ),
    "spaced-heading-in-the-text": (add(), "x\n##  Spaced out  \n\n" + SOURCES + "\n", {}),
    "hard-term-with-the-approval": (
        add("s:queues", "Hot path", "--owner-approved"),
        part("A zebra."),
        {"setup": lambda w: _terms(w, "zebra\n")},
    ),
}
REFUSED_APPEND_NATIVELY = {
    "broken-synthesis": (
        append(),
        "More.\n",
        {"setup": store_file("syntheses/queues.md", "---\ntitle: [oops\n---\n")},
    ),
    "synthesis-without-summary": (
        append(),
        "More.\n",
        {"setup": store_file("syntheses/queues.md", QUEUES.replace("## Summary", "## Intro"))},
    ),
    "broken-synthesis-with-carriage-returns": (
        append(),
        "More.\n",
        {"setup": store_file("syntheses/queues.md", b"---\r\ntitle: [oops\r\n---\r\n")},
    ),
    "adds-nothing": (append(), "Sources: experience 2026-11-30\n", {}),
    "empty-section": (append("s:queues#"), "More.\n", {}),
    "empty-text": (append(), "  \n", {}),
    "empty-body-file-name": ([*append()[:-1], ""], "More.\n", {}),
    "missing-note": (append(), "More.\n\nSources: [x](../knowledge/cache/none.md)\n", {}),
    "no-section": (append("s:queues"), "More.\n", {}),
    "no-synthesis": (append("s:nowhere#basics"), "More.\n", {}),
    "repeated-handle": (
        append(),
        "More.\n",
        {
            "setup": store_file(
                "syntheses/queues.md",
                QUEUES + "\n## Basics\n\nAgain.\n\nSources: experience 2026-11-30\n",
            )
        },
    ),
    "section-without-sources": (
        append("s:queues#cited"),
        "More.\n",
        {
            "setup": store_file(
                "syntheses/queues.md", QUEUES.replace(f"\nSources: [LRU]({LRU})\n", "")
            )
        },
    ),
    "text-with-a-heading": (append(), "## Inner\n\nx\n", {}),
    "unknown-section": (append("s:queues#nowhere"), "More.\n", {}),
    "hard-term": (append(), "A zebra.\n", {"setup": lambda w: _terms(w, "zebra\n")}),
    "secret": (append(), "password: hunter2hunter2\n", {}),
}


ACCENTED_QUEUES = (
    QUEUES
    + "\n## Résumé\n\ntext\n\n## Ñandú 日本語\n\ntext\n"
    + "\n## Pla\u0131 \u00df \ufb01 e\u0301 \u0130 \uff21 \U0001f600\n\ntext\n"
)


@pytest.mark.parametrize(
    "args",
    [
        add("s:queues", "Año nuevo"),
        append("s:queues#resume"),
        append("s:queues#nandu"),
        add("s:queues", "Hot p\u0131th \u00df \ufb01 e\u0301 \u0130"),
        append("s:queues#pla-fi-e-i-a"),
    ],
    ids=[
        "add",
        "append-an-accented-section",
        "append-a-han-section",
        "add-dotless-i-sharp-s-ligature-combining-mark",
        "append-a-section-of-folded-letters",
    ],
)
def test_a_synthesis_with_accented_headings_is_extended_as_python_extends_it(
    args, lone, machine, tmp_path
):
    setup = store_file("syntheses/queues.md", ACCENTED_QUEUES)
    code, _, err = run_one(lone, machine, tmp_path, args, part(), setup=setup)
    assert code == 0, err


def refused(rig, args, text, **options):
    """The binary answers a refusal of Python's itself: same code, output and files as Python, an error line."""
    lone, machine, tmp_path = rig
    code, out, err = run_one(lone, machine, tmp_path, args, text, **options)
    assert code != 0 and not out and err.startswith("mem: "), (code, out, err)
    return err


@pytest.mark.parametrize("case", list(REFUSED_ADD_NATIVELY))
def test_a_refusal_of_python_in_add_is_answered_as_python_answers_it(case, lone, machine, tmp_path):
    args, text, options = REFUSED_ADD_NATIVELY[case]
    refused((lone, machine, tmp_path), args, text, **options)


@pytest.mark.parametrize("case", list(REFUSED_APPEND_NATIVELY))
def test_a_refusal_of_python_in_append_is_answered_as_python_answers_it(
    case, lone, machine, tmp_path
):
    args, text, options = REFUSED_APPEND_NATIVELY[case]
    refused((lone, machine, tmp_path), args, text, **options)


# --- parts with references in the body ------------------------------------------------------------------------------

PAPER = "../literature/cache/paper.md"
BOTH = f"Sources: [LRU]({LRU}), [Paper]({PAPER})"
CITED = f"Sources: [LRU]({LRU})"
REFERENCED = {
    "after-the-sentence": part(f"Caches evict.[LRU]({LRU})", CITED),
    "after-a-space": part(f"Caches evict. [LRU]({LRU})", CITED),
    "no-closing-punctuation": part(f"Caches evict [LRU]({LRU})", CITED),
    "inside-the-sentence": part(f"The [LRU]({LRU}) policy evicts.", CITED),
    "only-a-non-note-link": part("A [b](c.md).", "Sources: experience 2026-12-01"),
    "two-in-a-run": part(f"Caches evict.[LRU]({LRU}), [Paper]({PAPER})", BOTH),
    "two-sentences": part(f"One.[LRU]({LRU}) Two.[Paper]({PAPER})", BOTH),
    "on-two-lines": part(f"One.[LRU]({LRU})\nTwo [Paper]({PAPER}) again.", BOTH),
    "fragment-and-dots": part(
        f"One.[LRU]({LRU}#top) Two.[x](../knowledge/./cache/../cache/lru.md)", CITED
    ),
    "list-items": f"- One.[LRU]({LRU})\n1. Two.[Paper]({PAPER})\n\n{BOTH}\n",
    "table-row": f"| a | b |\n|---|---|\n| x [LRU]({LRU}) | y |\n\n{CITED}\n",
    "quoted-closer": part(f'"Caches evict."[LRU]({LRU}) (Really.)[LRU]({LRU})', CITED),
    "abbreviation": part(f"Eviction, e.g. by age.[LRU]({LRU})", CITED),
    "et-al": part(f"Smith et al.[LRU]({LRU})", CITED),
    "bold-label": part(f"**What it is.** Caches evict.[LRU]({LRU})", CITED),
    "colon-intro": f"Kinds:[LRU]({LRU})\n- a\n- b\n\n{CITED}\n",
    "other-links": part(f"See [site](https://example.org/x) and [a](other.md).[LRU]({LRU})", CITED),
    "the-same-note-twice": part(f"One.[LRU]({LRU}) Two.[LRU]({LRU}#a)", CITED),
    "reference-and-experience": part(f"One.[LRU]({LRU})", f"{CITED}, experience 2026-12-01"),
    "literature": part(f"One.[Paper]({PAPER})", f"Sources: [P]({PAPER})"),
    "level-three-heading": part("### Inner\n\ntext"),
    "hashes-without-a-space": part("##Inner\n\ntext"),
}


@pytest.mark.parametrize("case", list(REFERENCED))
def test_a_part_with_references_is_written_as_python_does(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, add(), REFERENCED[case])
    assert (code, out, err) == (0, "s:queues#hot-path\tadded\n", "")


OLD_BODY = QUEUES.replace("Caches evict.", f"Caches evict.[LRU]({LRU})")
APPENDED = {
    "text-with-a-reference": (
        append(),
        f"More.[LRU]({LRU})\n\nSources: [LRU]({LRU})\n",
        {},
    ),
    "the-note-is-already-on-the-line": (append("s:queues#cited"), f"More.[LRU]({LRU})\n", {}),
    "accent-in-the-sources": (
        append(),
        "More.\n\nSources: experience 2026-12-01, [é](../knowledge/cache/lru.md)\n",
        {},
    ),
    "a-second-note": (
        append("s:queues#cited"),
        f"More.[Paper]({PAPER})\n\nSources: [P]({PAPER})\n",
        {},
    ),
    "reference-in-an-old-body": (
        append("s:queues#cited"),
        "More.\n",
        {"setup": store_file("syntheses/queues.md", OLD_BODY)},
    ),
    "both-old-and-new": (
        append("s:queues#cited"),
        f"More.[LRU]({LRU})\n",
        {"setup": store_file("syntheses/queues.md", OLD_BODY)},
    ),
}


@pytest.mark.parametrize("case", list(APPENDED))
def test_an_appended_text_with_references_is_merged_as_python_does(case, lone, machine, tmp_path):
    args, text, options = APPENDED[case]
    code, out, err = run_one(lone, machine, tmp_path, args, text, **options)
    assert code == 0 and out.endswith("\tappended\n"), err


UNLISTED = f"Sources: [Paper]({PAPER})"
REFUSED_ADD = {
    "orphan-at-the-start": part(f"[LRU]({LRU}) Caches evict.", CITED),
    "orphan-alone-on-a-line": part(f"Caches evict.\n\n[LRU]({LRU})", CITED),
    "orphan-in-a-label": part(f"**What [x]({LRU}).** Caches evict.", CITED),
    "orphan-after-a-list-mark": part(f"- [LRU]({LRU}) Caches evict.", CITED),
    "note-not-on-the-sources-line": part(f"Caches evict.[LRU]({LRU})", UNLISTED),
    "note-with-experience-only": part(f"Caches evict.[LRU]({LRU})"),
    "one-of-two-unlisted": part(f"One.[LRU]({LRU}) Two.[Paper]({PAPER})", CITED),
    "missing-note": part(
        "One.[x](../knowledge/cache/none.md)", "Sources: [x](../knowledge/cache/none.md)"
    ),
    "shown-number-with-a-reference": part(f"One [1] two.[LRU]({LRU})", CITED),
    "shown-number-alone": part("An array a[0] holds it."),
}


@pytest.mark.parametrize("case", list(REFUSED_ADD))
def test_a_part_whose_references_python_refuses_is_refused_as_python_does(
    case, lone, machine, tmp_path
):
    refused((lone, machine, tmp_path), add(), REFUSED_ADD[case])


# Parts with code, carriage returns, accents and escaped brackets, judged by Python's `validate_section` and by the
# binary alone: `compare` fails unless both give the same files, output and error, so a pass is a native verdict. The
# flag is the verdict both reach (True: refused).
FENCE = "```\nx = a[1]\n[LRU](" + LRU + ")\n```"
JUDGED_ADD = {
    "code-span": (part("Use `queue.put`."), False),
    "code-span-hides-a-shown-number": (part("Index `a[1]` here."), False),
    "number-beside-a-code-span": (part("Index `a` and [2] here."), True),
    "code-span-over-two-parts-of-the-line": (part("A `b` and `c[3]` d."), False),
    "number-between-two-spans": (part("A `b`[4]`c` d."), True),
    "span-joined-by-removal": (part("A [5`x`] d."), True),
    "double-backtick-span": (part("Use ``a ` b[6]`` here."), False),
    "unclosed-backtick": (part("A ` tick [7] here."), True),
    "fence-backticks": (part(f"Run:\n\n{FENCE}\n\nDone."), False),
    "fence-tildes": (part("Run:\n\n~~~\nx[8]\n~~~\n\nDone."), False),
    "fence-closed-by-the-other-marker": (part("```\nx[9]\n~~~\n\nDone."), False),
    "unclosed-fence": (part("```\nx[10]\n\nDone."), True),
    "fence-closing-line-with-text": (part("```\nx[11]\n``` and more\n\nDone."), False),
    "fence-indented-three-is-no-code-for-the-numbers": (part("   ```\nx[12]\n   ```\n"), True),
    "fence-indented-four-is-text": (part("    ```\nx[13]\n    ```\n"), True),
    "link-in-a-code-span-is-no-reference": (part(f"Use `[LRU]({LRU})` raw.", UNLISTED), False),
    "link-in-a-code-span-and-one-outside": (
        part(f"One.[LRU]({LRU}) and `[Paper]({PAPER})` raw.", CITED),
        False,
    ),
    "link-outside-a-code-span-unlisted": (
        part(f"One.[LRU]({LRU}) and `x` then [Paper]({PAPER}) there.", CITED),
        True,
    ),
    "link-in-a-fence-is-no-reference": (part(f"Text.\n\n{FENCE}\n", UNLISTED), False),
    "link-after-an-unclosed-backtick": (part(f"A ` tick.[LRU]({LRU})", UNLISTED), True),
    "reference-after-a-code-span": (part(f"`code` [LRU]({LRU}) text.", CITED), False),
    "reference-after-code-in-a-sentence": (part(f"Use `a.b` here.[LRU]({LRU})", CITED), False),
    "code-in-a-table-row": (
        f"| `a` | b |\n|---|---|\n| `c` [LRU]({LRU}) | d |\n\n{CITED}\n",
        False,
    ),
    "code-in-the-sources-line": (part(f"One.[LRU]({LRU})", CITED + " `x`"), False),
    "two-tildes-are-no-fence": (part("A ~~ b [14] ~~ c."), True),
    "escaped-bracket-is-a-shown-number": (part("Write \\[15] here."), True),
    "escaped-invalid-utf8-is-a-replacement-character": (
        part("One.[x](../knowledge/cache/l%ffu.md)", CITED),
        True,
    ),
    "escaped-percent-is-a-percent": (part("One.[x](../knowledge/cache/l%25u.md)", CITED), True),
    "escaped-link-is-a-link": (part(f"Write \\[x\\]({LRU}) here.", CITED), False),
    "accent-with-a-reference": (part(f"Líneas.[LRU]({LRU})", CITED), False),
    "accent-after-a-reference": (part(f"One.[LRU]({LRU}) Línea dos.", CITED), False),
    "accent-beside-an-orphan": (
        part(f"Ñandú [LRU]({LRU}) eviction.\n\n[LRU]({LRU}) Orphan.", CITED),
        True,
    ),
    "closing-quotes": (
        part(f"\u201cCaches evict.\u201d[LRU]({LRU}) \u00abOther.\u00bb[LRU]({LRU})", CITED),
        False,
    ),
    "no-break-space-before-a-reference": (part(f"Caches evict.\u00a0[LRU]({LRU})", CITED), False),
    "unicode-spaces-between-sentences": (part(f"One.\u2003Two.\u202f[LRU]({LRU})", CITED), False),
    "abbreviation-after-an-accent": (part(f"Café e.g. by age.[LRU]({LRU})", CITED), False),
    "accent-in-a-label": (part(f"One.[Línea]({LRU})", CITED), False),
    "accent-in-the-sources-line": (part(f"One.[LRU]({LRU})", f"Sources: [Línea]({LRU})"), False),
    "experience-before-an-accent": (part("Texto.", "Sources: experience 2026-12-01é"), True),
    "experience-after-an-accent": (part("Texto.", "Sources: éexperience 2026-12-01"), True),
    "experience-beside-punctuation": (
        part("Texto.", "Sources: \u201cexperience 2026-12-01\u201d"),
        False,
    ),
    "shown-number-beside-accents": (part("Línea [16] más."), True),
    "word-like-symbols": (part("Un m\u00b2 y \u00bd litro.[LRU](" + LRU + ")", CITED), False),
    "escaped-reference": (part("One.[x](../knowledge/cache/l%72u.md)", CITED), False),
    "escaped-reference-unlisted": (part("One.[x](%2e%2e/knowledge/cache/lru.md)", UNLISTED), True),
    "escaped-source": (part("One.", "Sources: [x](../knowledge/cache/l%72u.md)"), False),
    "escaped-source-missing": (part("One.", "Sources: [x](../knowledge/cache/n%6fne.md)"), True),
    "escaped-same-note-twice": (
        part(f"One.[a](../knowledge/cache/lru%2emd) Two.[b]({LRU})", CITED),
        False,
    ),
    "escaped-name-with-a-space": (part("One.[a](../knowledge/cache/a%20b.md)", CITED), True),
    "escaped-orphan": (part("[a](%2e%2e/knowledge/cache/lru.md) One.", CITED), True),
    "escaped-link-in-code": (part("One `[a](../knowledge/cache/l%ffu.md)` here."), False),
    "escaped-accented-name": (part("One.[a](../knowledge/cache/%C3%A9.md)", CITED), True),
    "lone-cr": (part("A\rB lone carriage return."), False),
    "lone-cr-in-a-reference-line": (part(f"One.\rTwo.[LRU]({LRU})", CITED), False),
    "cr-ends-a-line-before-a-reference": (part(f"One.\r\n[LRU]({LRU}) Two.", CITED), True),
    "cr-in-a-fence": (part("```\r\nx[17]\r\n```\r\n\r\nDone."), False),
    "cr-after-a-sources-line": (part("Texto.", "Sources: experience 2026-12-01\r"), False),
    "cr-in-a-table-row": (
        f"| a | b |\r\n|---|---|\r\n| x [LRU]({LRU}) | y |\r\n\n{CITED}\n",
        False,
    ),
    "cr-in-a-number-line": (part("One [18]\rtwo."), True),
}


@pytest.mark.parametrize("case", list(JUDGED_ADD))
def test_a_part_with_code_accents_or_carriage_returns_is_judged_as_python_judges_it(
    case, lone, machine, tmp_path
):
    text, is_refused = JUDGED_ADD[case]
    code, out, err = run_one(lone, machine, tmp_path, add(), text)
    assert (code != 0) == is_refused, (code, out, err)


# `%23` makes a `#` in the file name, and Python unquotes a reference twice (`references()` then `_resolved`)
ESCAPED_ADD = {
    "escaped-into-a-hash": part("One.[x](../knowledge/cache/lru.md%23x)", CITED),
    "reference-escaped-twice-names-a-listed-note": part(
        "One.[x](../knowledge/cache/l%2572u.md)", CITED
    ),
    "reference-escaped-twice-names-an-unlisted-note": part(
        "One.[x](../knowledge/cache/l%2572u.md)", UNLISTED
    ),
    "escaped-twice-into-a-hash": part("One.[x](../knowledge/cache/lru.md%2523x)", CITED),
    "escaped-source-into-a-hash": part("One.", "Sources: [x](../knowledge/cache/lru.md%23x)"),
}


@pytest.mark.parametrize("case", list(ESCAPED_ADD))
def test_a_part_with_an_escape_that_makes_a_hash_is_judged_as_python_judges_it(
    case, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, add(), ESCAPED_ADD[case])


@pytest.mark.parametrize(
    "text",
    [
        part("One.[x](../knowledge/cache/l%00u.md)", CITED),
        part("One.", "Sources: [x](../knowledge/cache/l%00u.md)"),
    ],
    ids=["reference", "source"],
)
def test_a_link_that_unquotes_to_a_nul_is_refused_where_python_crashes(
    text, lone, beside, machine, tmp_path
):
    refused_naming((lone, beside, machine, tmp_path), add(), together(body(text)), "mem:", "%00")


REFUSED_APPEND = {
    "unlisted-note": (append("s:queues#cited"), f"More.[Paper]({PAPER})\n", {}),
    "orphan": (append(), f"[LRU]({LRU}) More.\n\nSources: [LRU]({LRU})\n", {}),
    "orphan-in-an-old-body": (
        append("s:queues#cited"),
        "More.\n",
        {
            "setup": store_file(
                "syntheses/queues.md",
                QUEUES.replace("Caches evict.", f"[LRU]({LRU}) Caches evict."),
            )
        },
    ),
    "unlisted-in-an-old-body": (
        append("s:queues#cited"),
        "More.\n",
        {
            "setup": store_file(
                "syntheses/queues.md",
                QUEUES.replace("Caches evict.", f"Caches evict.[Paper]({PAPER})"),
            )
        },
    ),
}


@pytest.mark.parametrize("case", list(REFUSED_APPEND))
def test_an_appended_text_whose_references_python_refuses_is_refused_as_python_does(
    case, lone, machine, tmp_path
):
    args, text, options = REFUSED_APPEND[case]
    refused((lone, machine, tmp_path), args, text, **options)


def test_a_read_only_store_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    code, out, err = run_one(lone, machine, tmp_path, add(), part(), setup=read_only)
    assert (code, out, err) == (
        2,
        "",
        'mem: synthesis writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_that_does_not_exist_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", *add()], part())
    assert (code, out) == (2, "")
    assert err.startswith("mem: the store folder does not exist: ")


# --- a text on standard input (Task 12d2b3) ---------------------------------------------------------------------

DASH_ADD = ["synthesis", "add", "s:queues", "--section", "Hot path", "--body-file", "-"]
DASH_APPEND = ["synthesis", "append", "s:queues#basics", "--body-file", "-"]
UTF8 = {
    "PYTHONUTF8": "1"
}  # the binary vouches for non-ASCII input only when Python surely decodes UTF-8


def from_stdin(rig_or_binary, machine, tmp_path, args, text, **options):
    [(code, out, err)] = compare(
        rig_or_binary, machine, tmp_path, [Call(args, stdin=text, **options)]
    )
    return code, out, err


NATIVE_STDIN = {
    "add": (DASH_ADD, part(), {}),
    "append": (DASH_APPEND, "More about queues.\n", {}),
    "no-final-newline": (DASH_ADD, part().rstrip("\n"), {}),
    "bom-and-crlf": (DASH_ADD, "\ufeff" + part("Con BOM.").replace("\n", "\r\n"), {"env": UTF8}),
    "lone-cr-kept-by-python-on-unix": (DASH_ADD, part("A\rB lone carriage return."), {}),
    "accents": (DASH_ADD, part("Líneas con acentos y 日本語."), {"env": UTF8}),
    "accents-append": (DASH_APPEND, "Línea con acento.\n", {"env": UTF8}),
    "add-1mib": (DASH_ADD, part("x" * (1 << 20)), {}),
    "append-1mib": (DASH_APPEND, "y" * (1 << 20) + "\n", {}),
}
# Python's text-mode standard input on Windows turns a lone carriage return into a line break: the binary forwards it
FORWARDED_ON_WINDOWS = (
    {"lone-cr-kept-by-python-on-unix": NATIVE_STDIN.pop("lone-cr-kept-by-python-on-unix")}
    if sys.platform == "win32"
    else {}
)


@pytest.mark.parametrize("case", list(NATIVE_STDIN))
def test_a_text_on_standard_input_is_written_as_python_does(case, lone, machine, tmp_path):
    args, text, options = NATIVE_STDIN[case]
    code, out, err = from_stdin(lone, machine, tmp_path, args, text, **options)
    assert code == 0, err
    assert out.startswith("s:queues#")


FORWARDED: dict[str, tuple[list[str], str, dict[str, Any]]] = {
    "accents-without-utf8-vouched": (
        DASH_ADD,
        part("Línea."),
        {"env": {"LANG": "C", "LC_ALL": "C"}},
    ),
    "other-input-codec": (DASH_ADD, part(), {"env": {"PYTHONIOENCODING": "utf-16"}}),
    "no-store": (DASH_ADD, part(), {"env": {"MEM_STORE": "/nonexistent-store-12d2b3"}}),
    "sandbox": (DASH_ADD, part(), {"env": {"MEM_SANDBOX": "1"}}),
}
FORWARDED.update(FORWARDED_ON_WINDOWS)


REFUSED_FROM_STDIN = {
    "1mib-refused": (DASH_ADD, "z" * (1 << 20) + "\n", {}),
    "brackets": (DASH_ADD, part("An array a[0] holds it."), {}),
    "empty": (DASH_ADD, "  \n\n", {}),
    "existing-handle": (
        ["synthesis", "add", "s:queues", "--section", "Basics", "--body-file", "-"],
        part(),
        {},
    ),
    "fence": (DASH_ADD, "---\nx\n---\n" + part(), {}),
    "heading-in-the-text": (DASH_APPEND, "## Inner\n\nx\n", {}),
    "no-sources": (DASH_ADD, "Just text.\n", {}),
    "no-synthesis": (["synthesis", "add", "s:nowhere", *DASH_ADD[3:]], part(), {}),
    "unknown-section": (["synthesis", "append", "s:queues#nowhere", "--body-file", "-"], "x\n", {}),
    "1mib-secret": (DASH_ADD, part("x" * (1 << 20) + " password: hunter2hunter2"), {}),
    "hard-term": (DASH_ADD, part("A zebra."), {"setup": lambda w: _terms(w, "zebra\n")}),
    "secret": (DASH_ADD, part("password: hunter2hunter2"), {}),
    "secret-append": (DASH_APPEND, "password: hunter2hunter2\n", {}),
}


@pytest.mark.parametrize("case", list(REFUSED_FROM_STDIN))
def test_a_refusal_of_python_for_a_text_on_standard_input_is_answered_as_python_answers_it(
    case, lone, machine, tmp_path
):
    args, text, options = REFUSED_FROM_STDIN[case]
    options = dict(options)
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args, stdin=text, **options)], setup
    )
    assert code != 0 and not out and err.startswith("mem: "), (code, out, err)


@pytest.mark.parametrize("case", list(FORWARDED))
def test_a_text_on_standard_input_that_the_binary_defers_reaches_python(
    case, beside, machine, tmp_path
):
    args, text, options = FORWARDED[case]
    options = dict(options)
    setup = options.pop("setup", None)
    results = compare(beside, machine, tmp_path, [Call(args, stdin=text, **options)], setup)
    [(_, _, err)] = results
    assert "mem-py" not in err


def test_the_input_is_forwarded_whole_and_nothing_is_written_before_the_decision(
    lone, machine, tmp_path
):
    """The launcher beside the binary is a stub that keeps its argv and stdin: no write by the binary, same bytes."""
    if os.name == "nt":
        pytest.skip("the stub launcher is a shell script")
    folder = tmp_path / "stubbed"
    folder.mkdir()
    shutil.copy2(lone[0], folder / "mem")
    write_launcher(
        folder / "mem-py",
        '#!/bin/sh\nprintf "%s\\n" "$@" > "$STUB_OUT.args"\ncat > "$STUB_OUT.stdin"\necho from-python >&2\nexit 5\n',
    )
    work = reset(machine, tmp_path / "work")
    before = snapshot(work)
    # a text the port leaves to Python after reading it: a `##` line beside a code fence
    text = "```\n## Inner\n```\n\n" + part("x" * (1 << 20))
    out = tmp_path / "out"
    calls = [Call(DASH_ADD, env={"STUB_OUT": str(out), **UTF8}, stdin=text)]
    [(code, stdout, err)] = execute([str(folder / "mem")], machine, work, calls)
    assert (code, stdout, err) == (5, "", "from-python\n")
    assert out.with_suffix(".stdin").read_bytes() == text.encode("utf-8")
    assert out.with_suffix(".args").read_text("utf-8").splitlines() == DASH_ADD
    assert snapshot(work) == before


def test_a_refusal_that_needs_no_text_does_not_wait_for_the_end_of_the_input(
    lone, machine, tmp_path
):
    """`add s:nowhere ... --body-file -` is decided before standard input is read: an input that never ends is no wait."""
    work = reset(machine, tmp_path / "work")
    args = ["synthesis", "add", "s:nowhere", "--section", "Hot path", "--body-file", "-"]
    process = subprocess.Popen(
        [*lone, *args],
        stdin=subprocess.PIPE,  # held open: the call must answer without waiting for its end
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=environment(machine, work, {}),
        cwd=work / "home" / "proj",
    )
    try:
        process.wait(
            timeout=30
        )  # a timeout here is the defect: it waited for an end that never comes
    finally:
        process.kill()
        process.communicate()


def test_input_that_is_not_utf8_is_left_to_python(beside, machine, tmp_path):
    data = b"Texto \xff roto.\n\n" + SOURCES.encode() + b"\n"
    outcomes = []
    for command in ([str(LAUNCHER)], beside):
        work = reset(machine, tmp_path / "m")
        done = subprocess.run(
            [*command, *DASH_ADD],
            input=data,
            capture_output=True,
            env=environment(machine, work, {}),
            cwd=work / "home" / "proj",
            check=False,
            timeout=120,
        )
        outcomes.append((done.returncode, done.stdout, done.stderr, snapshot(work)))
    assert outcomes[0] == outcomes[1]
    assert outcomes[0][0] != 0
