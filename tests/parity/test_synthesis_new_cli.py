"""Differential test of the native `mem synthesis new` against the Python launcher (Task 12d2a of the Rust port plan).

Same method as `test_new_cli.py`: one machine (a project, a store with a topic tree and two syntheses, a data folder)
is built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust binary;
exit code, stdout, stderr and every file and folder under the machine (syntheses as their canonical tagged form, the
usage log as bytes) are compared. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show that the binary writes nothing and hands the call over. `--summary-file` (a file or standard
input) is native, and so is every refusal of Python's for the call, worded as Python words it (exit code, message,
and no write but the forbidden-terms list, which Python makes before it scans). What stays Python's: a synthesis in
the store that Python loads with an error the binary cannot tell for certain (broken YAML, a heading with an accent),
a title with a control character, and what argparse answers (a missing, repeated, abbreviated or `=` option, `--help`,
another subcommand: clap's own text comes later, owner ruling).
"""

from __future__ import annotations

from typing import TYPE_CHECKING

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
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = (
    "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nnet: {}\nloose: null\n"
)


def synthesis_text(topics: str, body: str = "## Summary\n\nWhat it says.\n") -> str:
    return f"---\ntitle: Existing\ntopics: {topics}\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n{body}"


EXISTING = {
    "syntheses/queues.md": synthesis_text("[queue]"),
    "syntheses/vaults.md": synthesis_text(
        "[vault, net]", "## Summary\n\n```\n## Not a heading\n```\n"
    ),
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8")
    for rel, text in EXISTING.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-new-cli"))


def new(**changes: str) -> list[str]:
    options = {"title": "Cache design", "topics": "cache", "slug": "cache-design", **changes}
    return ["synthesis", "new", *(w for k, v in options.items() for w in (f"--{k}", v))]


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def store_of(work: Path) -> Path:
    return work / "home" / "store"


# --- what is written -----------------------------------------------------------------------------------------------


def test_a_synthesis_is_written_with_its_summary_slot_and_a_usage_line(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, new())
    assert (code, out, err) == (0, "s:cache-design\tsyntheses/cache-design.md\n", "")
    work = tmp_path / "m"
    assert (
        (store_of(work) / "syntheses" / "cache-design.md")
        .read_text("utf-8")
        .endswith("---\n\n## Summary\n\n\n")
    )
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "synthesis", "action": "new"' in usage


@pytest.mark.parametrize(
    "changes",
    [
        {"title": "Colons: quotes ' and \" in a title #1"},
        {"title": "Título con ñ ✓ y 日本語"},
        {"title": "\U0001f600 end"},
        {"title": "\U0001f600\ufeffx"},
        {"title": "\U0010ffffx"},
        {"title": "yes"},
        {"title": "2026-12-06"},
        {"title": "  padded title  "},
        {"title": "- a dash start"},
        {"title": "-5"},
        {"title": ""},
        {"title": "{summary} slot"},
        {"title": "{frontmatter} slot"},
        {"topics": "shard"},
        {"topics": "shard, cache"},
        {"topics": " cache ,, shard "},
        {"topics": "cache,cache"},
        {"topics": "loose"},
        {"slug": "a"},
        {"slug": "a1-b2-" + "c" * 60},
    ],
    ids=str,
)
def test_every_field_is_dumped_as_python_does(changes, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, new(**changes))
    assert code == 0, err


def test_a_store_without_a_syntheses_folder_gets_one(lone, machine, tmp_path):
    def none(work: Path) -> None:
        for path in (store_of(work) / "syntheses").glob("*.md"):
            path.unlink()
        (store_of(work) / "syntheses").rmdir()

    code, _, err = run_one(lone, machine, tmp_path, new(topics="cache"), setup=none)
    assert code == 0, err


def test_two_syntheses_in_a_row_cover_different_topics(lone, machine, tmp_path):
    calls = [Call(new()), Call(new(topics="shard", slug="shards", title="Shards"))]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


def test_the_forbidden_terms_list_is_made_when_there_is_none(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(new())])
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
        [*new(title="The zebra design"), "--owner-approved"],
        setup=terms("soft: zebra\n"),
    )
    assert code == 0, err


def test_a_usage_log_that_is_turned_off_stays_empty(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(new(), env={"MEM_USAGE_LOG": "0"})])
    assert not (tmp_path / "m" / "home" / "data" / "usage").exists()


def test_the_call_from_another_folder_marks_the_usage_line_outside(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(new(), where="elsewhere")])
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"outside": true' in usage


def test_a_summary_file_fills_the_summary_section(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [*new(), "--summary-file", "summary.txt"],
        setup=summary_of("\n\nFirst line.\n\nSecond: {summary} {frontmatter}.\n\n\n"),
    )
    assert code == 0, err
    text = (store_of(tmp_path / "m") / "syntheses" / "cache-design.md").read_text("utf-8")
    assert text.endswith("## Summary\n\nFirst line.\n\nSecond: {summary} {frontmatter}.\n")


@pytest.mark.parametrize(
    "text",
    ["A summary", "Crlf\r\nlines\r\n", "\ufeffWith a bom\n", "Ñandú ✓\n", "line\n\n\n"],
    ids=repr,
)
def test_a_summary_on_standard_input_is_read_as_python_reads_it(text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, [*new(), "--summary-file", "-"], stdin=text)
    assert code == 0, err


def test_a_title_that_holds_the_summary_slot_receives_the_summary(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [*new(title="{summary} slot"), "--summary-file", "summary.txt"],
        setup=summary_of("Body\n"),
    )
    assert code == 0, err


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


def write_in(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    return setup


def syntheses_is_a_file(work: Path) -> None:
    folder = store_of(work) / "syntheses"
    for path in folder.glob("*.md"):
        path.unlink()
    folder.rmdir()
    folder.write_text("not a folder", encoding="utf-8")


def summary_of(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "summary.txt").write_bytes(text.encode("utf-8"))

    return setup


def both(first: Callable[[Path], None], second: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        first(work)
        second(work)

    return setup


def no_topics_file(work: Path) -> None:
    (store_of(work) / "topics.yaml").unlink()


# What Python refuses, answered by the binary with Python's words, exit code and no write.
REFUSED_NATIVELY = {
    "summary-missing": ([*new(), "--summary-file", "nowhere.txt"], {}, None, None),
    "summary-blank": ([*new(), "--summary-file", "summary.txt"], {}, summary_of("  \n\n"), None),
    "summary-fence": ([*new(), "--summary-file", "summary.txt"], {}, summary_of("---\nx\n"), None),
    "summary-secret": (
        [*new(), "--summary-file", "summary.txt"],
        {},
        summary_of("password: hunter2hunter2\n"),
        None,
    ),
    "summary-hard-term": (
        [*new(), "--summary-file", "summary.txt"],
        {},
        both(summary_of("The zebra\n"), terms("zebra\n")),
        None,
    ),
    "summary-stdin-blank": ([*new(), "--summary-file", "-"], {}, None, " \n"),
    "summary-stdin-fence": ([*new(), "--summary-file", "-"], {}, None, "---\nx\n"),
    "summary-and-bad-topic": (
        [*new(topics="nowhere"), "--summary-file", "-"],
        {},
        None,
        "A summary\n",
    ),
    "secret": (new(title="password: hunter2hunter2"), {}, None, None),
    "hard-term": (new(title="The zebra design"), {}, terms("zebra\n"), None),
    "hard-term-in-slug": (new(slug="zebra-design"), {}, terms("zebra\n"), None),
    "soft-term-unapproved": (new(title="The zebra design"), {}, terms("soft: zebra\n"), None),
    "unknown-topic": (new(topics="nowhere"), {}, None, None),
    "no-topic": (new(topics=" , "), {}, None, None),
    "covered-topic": (new(topics="queue"), {}, None, None),
    "covered-second-topic": (new(topics="cache, net"), {}, None, None),
    "bad-slug": (new(slug="Bad Slug"), {}, None, None),
    "double-hyphen-slug": (new(slug="a--b"), {}, None, None),
    "existing-file": (new(slug="queues", topics="cache"), {}, None, None),
    "syntheses-is-a-file": (new(), {}, syntheses_is_a_file, None),
    "no-topics-file": (new(), {}, no_topics_file, None),
    "empty-slug": (new(slug=""), {}, None, None),
    "uppercase-slug-after-a-secret": (
        new(title="password: hunter2hunter2", slug="Bad"),
        {},
        None,
        None,
    ),
    "bad-topic-before-a-secret": (
        new(title="password: hunter2hunter2", topics="nowhere"),
        {},
        None,
        None,
    ),
    "bad-slug-after-a-soft-term": (
        new(title="The zebra", slug="Bad Slug"),
        {},
        terms("soft: zebra\n"),
        None,
    ),
    "bad-slug-makes-the-terms-list": (new(slug="Bad"), {}, None, None),
    "slug-with-a-quote": (new(slug="it's"), {}, None, None),
}

# What Python accepts that the binary also writes: a synthesis it skips because it does not load.
SKIPPED_SYNTHESES = {
    "synthesis-without-summary": (
        new(),
        {},
        write_in("syntheses/other.md", synthesis_text("[loose]", "## Details\n\ntext\n")),
        None,
    ),
    "broken-synthesis": (
        new(),
        {},
        write_in("syntheses/broken.md", "---\ntitle: [oops\n---\n"),
        None,
    ),
    "synthesis-with-a-tab-heading": (
        new(),
        {},
        write_in("syntheses/other.md", synthesis_text("[loose]", "##\tSummary\n\ntext\n")),
        None,
    ),
    "synthesis-with-a-bad-date": (
        new(),
        {},
        write_in(
            "syntheses/other.md",
            "---\ntitle: T\ntopics: [loose]\ncreated: x\nupdated: 2026-12-01 10:00:00\n---\n\n## Summary\n",
        ),
        None,
    ),
}

# Syntheses whose headings hold non-ASCII letters: Python loads or skips them as the binary does.
UNICODE_SYNTHESES = {
    "an-accented-heading": "## Summary\n\nx\n\n## Résumé\n\ntext\n",
    "a-heading-with-n-and-u-diaeresis": "## Summary\n\nx\n\n## Ñandú ü\n\ntext\n",
    "a-han-heading": "## Summary\n\nx\n\n## 日本語\n\ntext\n",
    "an-emoji-heading": "## Summary\n\nx\n\n## 😀\n\ntext\n",
    "headings-of-one-handle-in-two-cases": "## Summary\n\nx\n\n## Résumé\n\na\n\n## RESUME\n\nb\n",
    "a-summary-with-an-accent": "## Sümmary\n\nx\n",
    "a-full-width-summary": "## \uff33\uff35\uff2d\uff2d\uff21\uff32\uff39\n\nx\n",
}


@pytest.mark.parametrize("case", list(UNICODE_SYNTHESES))
def test_a_synthesis_with_a_unicode_heading_is_read_as_python_reads_it(
    case, lone, machine, tmp_path
):
    setup = write_in("syntheses/other.md", synthesis_text("[loose]", UNICODE_SYNTHESES[case]))
    code, _, err = run_one(lone, machine, tmp_path, new(), setup=setup)
    assert code in {0, 2}, err


# What stays Python's: the binary writes nothing and hands the call over.
DEFERRED = {
    "control-character": (new(title="two\nlines"), {}, None, None),
    "missing-option": (new()[:-2], {}, None, None),
    "equals-form": (["synthesis", "new", "--title=a"], {}, None, None),
    "help": (["synthesis", "new", "--help"], {}, None, None),
}


def test_a_sandboxed_session_writes_what_python_writes(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, new(), env={"MEM_SANDBOX": "1"})
    assert code == 0


def test_a_repeated_option_keeps_its_last_value_as_python_does(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, [*new(), "--slug", "again"])
    assert code == 0, err


def test_an_abbreviated_option_is_written_as_python_writes_it(lone, machine, tmp_path):
    args = [w.replace("--title", "--tit") for w in new()]
    code, _, err = run_one(lone, machine, tmp_path, args)
    assert code == 0, err


def test_another_synthesis_with_a_letter_newer_than_some_pythons_is_read_natively(
    lone, machine, tmp_path
):
    """U+209D has an NFKD in Unicode 18 and none in some Pythons: the binary reads one handle on every OS."""
    setup = write_in("syntheses/other.md", synthesis_text("[loose]", "## Re\u209dume\n\ntext\n"))
    _, _, err = run_one(lone, machine, tmp_path, new(), setup=setup)
    assert "hand-over" not in err


ANSWERED = {
    "control-character": (1, "a control character in the title or a topic"),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env, setup, stdin = DEFERRED[case]
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args, env=env, stdin=stdin), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, env=env, setup=setup, stdin=stdin)


def test_a_read_only_store_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    code, err = refused((lone, machine, tmp_path), new(), setup=read_only)
    assert (code, err) == (
        2,
        'mem: synthesis writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_that_does_not_exist_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, err = refused((lone, machine, tmp_path), ["--root", "NOWHERE", *new()])
    assert code == 2 and err.startswith("mem: the store folder does not exist: ")


def refused(rig, args, **options):
    """The binary answers a refusal of Python's itself: same code, output and files as Python, an error line."""
    lone, machine, tmp_path = rig
    code, out, err = run_one(lone, machine, tmp_path, args, **options)
    assert code != 0 and not out and err.startswith("mem: "), (code, out, err)
    return code, err


@pytest.mark.parametrize("case", list(REFUSED_NATIVELY))
def test_a_refusal_of_python_is_answered_as_python_answers_it(case, lone, machine, tmp_path):
    args, env, setup, stdin = REFUSED_NATIVELY[case]
    refused((lone, machine, tmp_path), args, env=env, setup=setup, stdin=stdin)


def test_the_refusals_keep_python_exit_codes(lone, machine, tmp_path):
    rig = (lone, machine, tmp_path)
    assert refused(rig, new(topics="nowhere"))[0] == 1
    assert refused(rig, new(title="password: hunter2hunter2"))[0] == 4
    soft = refused(rig, new(title="The zebra"), setup=terms("soft: zebra\n"))
    assert soft[0] == 5 and "--owner-approved" in soft[1]


@pytest.mark.parametrize("case", list(SKIPPED_SYNTHESES))
def test_a_synthesis_that_does_not_load_is_skipped_as_python_skips_it(
    case, lone, machine, tmp_path
):
    args, env, setup, stdin = SKIPPED_SYNTHESES[case]
    code, _, err = run_one(lone, machine, tmp_path, args, env=env, setup=setup, stdin=stdin)
    assert code == 0, err
