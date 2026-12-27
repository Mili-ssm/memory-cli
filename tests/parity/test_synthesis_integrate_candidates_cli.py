"""Differential test of the native `mem synthesis integrate --candidates` against the Python launcher (Task 14, P4).

Same method as `test_synthesis_split_cli.py`: one machine (a project, a store with a topic tree, two syntheses and
knowledge notes in every state the listing sorts out) is built once; each case resets a copy, runs the command
through `mem-py`, resets again and runs the Rust binary; exit code, stdout bytes, stderr and every file and folder
under the machine are compared. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show that the binary writes nothing and hands the call over. A part the
units parser does not read as Python does (a character whose class the port does not know, an escape that
Python decodes into a `#`), a note or synthesis that does not load and every refusal of
Python's are Python's. A rows file is a different call: native for `append` and `unit N` rows
(`test_synthesis_integrate_cli.py`).
"""

from __future__ import annotations

import json
import random
from typing import TYPE_CHECKING

import pytest
from integrate.integrate_store import EXISTING, PART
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

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nloose: null\n"
CANDIDATES = ["synthesis", "integrate", "--candidates"]
LINK = "../knowledge/queue/n1.md"


def synthesis(title: str, topics: str, *parts: tuple[str, str]) -> str:
    sections = "".join(f"## {heading}\n\n{text}\n\n" for heading, text in parts)
    return (
        f"---\ntitle: {title}\ntopics: [{topics}]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
        f"## Summary\n\nWhat it says.\n\n{sections}"
    )


def note(claim: str, topics: str = "queue", extra: str = "") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [{topics}]\nconfidence: high\nlevel: basic\n{extra}"
        "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nA claim.\n"
    )


QUEUES = synthesis(
    "Queues",
    "queue",
    ("Basics", PART),
    (
        "Tables",
        f"| a | b |\n| --- | :-: |\n| x. | y [n]({LINK}) |\n\nSources: experience 2026-11-30",
    ),
    ("Empty", "Sources: experience 2026-11-30"),
)
CACHES = synthesis("Caches", "cache", ("Evictions", f"Evict the oldest entry first.[n]({LINK})"))
NOTES = {
    "knowledge/queue/n1.md": note('"A  claim\\twith \\"quotes\\" and \\\\ back"'),
    "knowledge/queue/n2.md": note("Second claim", "queue, cache"),
    "knowledge/queue/n3.md": note("Joined already", extra="part_of: queues#basics\n"),
    "knowledge/queue/n4.md": note("Superseded", extra="superseded_by: n1\n"),
    "knowledge/queue/n5.md": note("Disputed", extra="disputed: true\n"),
    "knowledge/queue/n6.md": note('""'),
    "knowledge/cache/c1.md": note("Cache claim", "cache"),
    "knowledge/vault/v1.md": note("No synthesis lists it", "vault"),
    "knowledge/queue/README.md": note("A readme"),
    "knowledge/.hidden/h1.md": note("Hidden"),
    "literature/queue/paper.md": "---\ntitle: A paper\ntopics: [queue]\n---\n\nx\n",
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    files = {"syntheses/queues.md": QUEUES, "syntheses/caches.md": CACHES, **NOTES}
    for rel, text in files.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("integrate-candidates-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def store_file(rel: str, text: str = "x") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def with_part(text: str, *, topics: str = "queue") -> Callable[[Path], None]:
    return store_file("syntheses/queues.md", synthesis("Queues", topics, ("Basics", text)))


def run_one(lone, machine, tmp_path, args=CANDIDATES, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- what is printed -----------------------------------------------------------------------------------------------


def test_the_listing_names_each_synthesis_its_loose_notes_and_its_parts(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path)
    assert (code, err) == (0, "")
    caches, queues = json.loads(out)
    assert [n["handle"] for n in caches["notes"]] == ["c1"]
    assert [n["handle"] for n in queues["notes"]] == ["n1", "n2"]
    assert queues["notes"][0]["claim"] == 'A claim with "quotes" and \\ back'
    assert [p["section"] for p in queues["parts"]] == ["basics", "tables", "empty"]
    assert queues["parts"][0]["units"][0]["n"] == 1
    assert out.endswith("]\n") and out.count("\n") == 1


def test_a_store_with_nothing_to_join_prints_an_empty_list(lone, machine, tmp_path):
    setup = store_file("syntheses/queues.md", synthesis("Queues", "loose"))
    code, out, err = run_one(lone, machine, tmp_path, setup=setup)
    assert (code, out.count("queues"), err) == (0, 0, "")


def test_a_store_given_by_the_root_option_answers_too(lone, machine, tmp_path):
    root = str(machine.store).replace(str(machine.root), str(tmp_path / "m"))
    code, _, err = run_one(lone, machine, tmp_path, ["--root", root, *CANDIDATES])
    assert code == 0, err


def test_a_store_without_syntheses_or_topics_prints_an_empty_list(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        for rel in ("syntheses/queues.md", "syntheses/caches.md", "topics.yaml"):
            (store_of(work) / rel).unlink()

    assert run_one(lone, machine, tmp_path, setup=setup) == (0, "[]\n", "")


def test_a_topic_file_that_is_no_mapping_leaves_every_topic_as_its_own(lone, machine, tmp_path):
    said = "listed without the topic tree: topics.yaml must be a mapping"
    setup = store_file("topics.yaml", "- a\n- b\n")
    out, _ = answered(lone, machine, tmp_path, Call(CANDIDATES), setup, 0, said)
    assert [n["handle"] for n in json.loads(out)[-1]["notes"]] == [
        "n1"
    ]  # n2 lists cache: `caches` takes it


def test_a_note_covered_by_two_syntheses_goes_under_the_first(lone, machine, tmp_path):
    setup = store_file("syntheses/aaa.md", synthesis("Aaa", "queue", ("Basics", "One fact.")))
    code, out, _ = run_one(lone, machine, tmp_path, setup=setup)
    assert code == 0
    first = json.loads(out)[0]
    assert first["synthesis"] == "aaa" and [n["handle"] for n in first["notes"]] == ["n1", "n2"]


PARTS = [
    PART,
    f"Fact one.[a]({LINK}) Fact two [b]({LINK}) goes on.\n\nSources: [x]({EXISTING})",
    f"Fact.\n\n[a]({LINK}), [b]({LINK})\n\nSources: experience",
    f"**What it is.** First fact.[a]({LINK})\n\n**Label [x]({LINK}).** Second.",
    f"- One item.[a]({LINK})\n- Two items, see e.g. other.[b]({LINK})\n1. Third.\n2) Fourth; yes.",
    f"Introduces a list:[a]({LINK})\n- one\n- two\n\nPlain: [a]({LINK})\n\nSources: x",
    f"Intro:[a]({LINK})\n\n| a | b |\n| --- | --- |\n| 1 | 2. [n]({LINK}) |",
    f"Quoted. \"Fact.\"[a]({LINK}) 'Next?'[b]({LINK})!\n> A quote. Next one.",
    "A.B.C. 3.14 is not a break. Is it? Yes!! Maybe...",
    "Cf. the other one.\nvs. this one. et al. Smith.\n\n\n  Indented line.  \n\t- tab item.",
    f"Trailing space [a]({LINK}) , [b]({LINK}) ;\n## not a heading here? no",
    "# Heading line.\n### Third.\n####### seven\n> > nested. quote.",
    "Only words",
    "",
    f"[a]({LINK})",
    "[a](http://example.org/knowledge/x.md) and [b](mailto:x@y.z) [c](#frag) [d](/knowledge/a/b.md).",
    "[a](../knowledge/queue/n1.md#frag). [b](../research/q/README.md) [c](../knowledge/a.md) [d](../x/knowledge/a/b.md)",
    "Before.\n\n\n\nSources: a\n\nAfter sources. More.",
    "Text.\n\nSources:\n",
    "Text without final newline.[a](../literature/x/y.md)",
    "Tab\tseparated.\x0bVertical tab. \x0cForm feed. Done \x1c.",
    "a | not a table. b",
    "|only pipes|\n| : - |\n|:-:|-|\n|---|---|---|",
]


@pytest.mark.parametrize(
    "text",
    PARTS,
    ids=lambda text: f"part-{PARTS.index(text)}",
)
def test_the_units_and_fingerprint_of_a_part_match_python(text, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, setup=with_part(text))
    assert (code, err) == (0, "")
    assert json.loads(out)[-1]["parts"][0]["section"] == "basics"


CODE_AND_ACCENT_PARTS = {
    "non-ascii": f"Ñandú is a bird. Él dijo «hola». Luego \u201cvino\u201d.\u00a0Fin.[a]({LINK})",
    "accent-before-a-link": f"Ünïcode fact.[a]({LINK}) Más, e.g. éste. Fin; ñu.",
    "accented-word-only": "É.\n\nñ... ¿Qué? ¡Sí!",
    "accented-abbreviation-context": f"Voilà et al. café.[a]({LINK}) Cf. ça va.",
    "code-span": f"Use `code. here` and more.[a]({LINK}) Next.",
    "code-span-with-link": f"See `[a]({LINK})` then [b]({LINK}). End.",
    "code-span-unclosed": "A lone ` tick. Second sentence.",
    "double-tick-span": "Use ``a ` b. c`` ok. Done.",
    "code-fence": f"Fact.[a]({LINK})\n\n```\ncode. here.\n[x]({LINK}). more\n```\n\nMore. Words.\n\nSources: x",
    "code-fence-unclosed": "Fact.\n\n```\nnever closed. text.",
    "indented-fence": "Fact.\n   ~~~ python\n   code. here.\n   ~~~\nAfter. it.",
    "tilde-fence": "Fact.\n\n~~~\ncode. here.\n~~~\n",
    "mixed-fences": "A.\n```\n~~~\nstill code.\n```\nB. c.",
    "escaped-link": "Fact.[a](../knowledge/queue/n%31.md)",
    "escaped-slash-and-dots": "Fact.[a](%2E%2E/knowledge/queue/n%31.md) Two.[b](..%2Fknowledge%2Fqueue%2Fn1.md#f)",
    "escaped-space-and-accent": "One.[a](../knowledge/queue/caf%C3%A9%20x.md) Two.",
    "escaped-outside-a-note-folder": "One.[a](../other/x%20y.md) [b](http://x.org/%7Euser). Two.",
    "escaped-percent": "One.[a](../knowledge/queue/100%25.md) Two [b](../knowledge/queue/n1.md%20) three.",
    "escaped-invalid-utf8": "Fact.[a](../knowledge/queue/n%ff.md) Two.[b](../knowledge/queue/n%C3.md)",
    "escaped-twice": "One.[a](../knowledge/queue/n%2531.md) Two.",
    "escaped-in-a-table": "| a | b |\n| --- | --- |\n| x. | y [n](../knowledge/queue/n%31.md) |",
    "escaped-hash-in-the-fragment": "One.[a](../knowledge/queue/n1.md#a%23b) Two.",
    "accent-code-and-escape": "Ñu `c. d` hecho.[a](../knowledge/queue/n%31.md)\n\n~~~\nx. y\n~~~\nSources: é",
}


@pytest.mark.parametrize("case", CODE_AND_ACCENT_PARTS, ids=str)
def test_the_units_and_fingerprint_of_a_part_with_code_accents_or_escapes_match_python(
    case, lone, machine, tmp_path
):
    text = CODE_AND_ACCENT_PARTS[case].replace("{LINK}", LINK)
    code, out, err = run_one(lone, machine, tmp_path, setup=with_part(text))
    assert (code, err) == (0, "")
    part = json.loads(out)[-1]["parts"][0]
    assert part["section"] == "basics" and part["units"] is not None


def test_a_part_without_code_or_accents_keeps_the_stamp_it_had(lone, machine, tmp_path):
    """Stored `part_of_hash` stamps are the fingerprint of the part: this one was stamped by the engine before."""
    code, out, err = run_one(
        lone, machine, tmp_path, setup=with_part("Values have one owner. Borrowing lends it.")
    )
    assert (code, err) == (0, "")
    assert json.loads(out)[-1]["parts"][0]["fingerprint"] == "d124cce79a"


def test_a_part_that_two_headings_share_is_left_out_and_the_summary_never_listed(
    lone, machine, tmp_path
):
    text = QUEUES + "## Basics\n\nAgain.\n"
    code, out, _ = run_one(lone, machine, tmp_path, setup=store_file("syntheses/queues.md", text))
    assert code == 0
    assert [p["section"] for p in json.loads(out)[-1]["parts"]] == ["tables", "empty"]


def test_a_part_the_parser_cannot_read_is_harmless_when_the_synthesis_lists_no_note(
    lone, machine, tmp_path
):
    code, out, _ = run_one(
        lone, machine, tmp_path, setup=with_part("Ñandú `code`.", topics="loose")
    )
    assert (code, out.count("queues")) == (0, 0)


@pytest.mark.parametrize(
    "claim",
    ["Ñandú ñ 日本 \U0001f600", "'tab\\there'", '"line\\u2028sep and \\x7f del"', "plain"],
    ids=["non-ascii", "single-quoted", "controls", "plain"],
)
def test_a_claim_is_printed_as_python_prints_it(claim, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, setup=store_file("knowledge/queue/n1.md", note(claim))
    )
    assert (code, err) == (0, "")
    assert json.loads(out)


@pytest.mark.parametrize(
    "setup",
    [
        store_file("knowledge/queue/n1.md", "﻿" + note("Bom note")),
        store_file("knowledge/queue/n1.md", note("A claim", "queue, 3, cache")),
        store_file("knowledge/queue/n1.md", note("A claim", "shard")),
        store_file("knowledge/queue/n1.md", note("A claim", extra="part_of:\n")),
        store_file("knowledge/queue/n1.md", note("A claim", extra="disputed: false\n")),
        store_file("literature/queue/paper.md", "no frontmatter\n"),
        store_file("knowledge/queue/n1.md", note("[not, text]")),
        store_file("knowledge/queue/n1.md", note("A claim") + "\nMore text after.\n"),
        store_file(
            "syntheses/queues.md", QUEUES.replace("topics: [queue]", "topics: [queue, shard]")
        ),
        store_file("syntheses/queues.md", QUEUES.replace("topics: [queue]", "topics: []")),
        store_file("topics.yaml", "queue: {parent: queue}\nshard: {parent: queue}\n"),
        store_file("topics.yaml", "queue: {parent: shard}\nshard: {parent: queue}\n"),
        store_file("knowledge/queue/n1.md", note("A claim", "queue, shard, cache")),
        store_file("syntheses/queues.md", QUEUES.replace("## Empty", "## Vacío")),
        store_file("syntheses/queues.md", QUEUES.replace("## Empty", "## 日本語 ü 😀")),
    ],
    ids=[
        "bom-note",
        "odd-topic-items",
        "uncovered-topic",
        "empty-part-of",
        "false-disputed",
        "broken-literature",
        "claim-is-a-list",
        "trailing-text",
        "two-topics",
        "no-topics",
        "self-parent",
        "cycle",
        "three-topics",
        "an-accented-heading",
        "han-and-emoji-heading",
    ],
)
def test_the_notes_states_and_topic_trees_match_python(setup, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, setup=setup)
    assert (code, err) == (0, "")
    assert json.loads(out) is not None


@pytest.mark.parametrize(
    "text",
    [
        note("Crlf note").replace("\n", "\r\n"),
        "\ufeff" + note("Bom note"),
        "\ufeff" + note("Bom and crlf").replace("\n", "\r\n"),
    ],
    ids=["crlf", "bom", "bom-and-crlf"],
)
def test_a_note_is_hashed_as_the_bytes_on_disk(text, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, setup=store_file("knowledge/queue/n1.md", text)
    )
    assert (code, err) == (0, "")
    assert json.loads(out)[-1]["notes"][0]["digest"]


def test_random_ascii_parts_give_the_units_and_fingerprints_python_gives(lone, machine, tmp_path):
    """A fixed-seed fuzz: 300 parts from the pieces a part is made of, in every order and spacing."""
    rng = random.Random(14)
    pieces = [
        "Fact", "word", "e.g.", "et al.", "A.B.", "3.14", ".", "!", "?", "...", ";", ",", ":", " ", "  ",
        "\n", "\n\n", "\n- ", "\n1. ", "\n> ", "\n| a | b |\n| --- | --- |\n", "| ", "**", "#", "Sources: x",
        "\nSources: y\n", f"[a]({LINK})", f"[b]({EXISTING})", "[c](http://x.org/y.md)", "\t", '"', "'", "(", ")",
    ]  # fmt: skip
    parts = tuple(
        (f"Part {i}", "".join(rng.choice(pieces) for _ in range(rng.randint(1, 14))))
        for i in range(300)
    )
    text = synthesis("Queues", "queue", *parts)
    code, out, err = run_one(lone, machine, tmp_path, setup=store_file("syntheses/queues.md", text))
    assert (code, err) == (0, "")
    assert len(json.loads(out)[-1]["parts"]) > 100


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


# Text whose reading depends on Unicode tables or line ends: native, equal to Python's answer.
READ_AS_PYTHON_READS_IT = {
    "a-combining-accent": with_part("A\u0301 bird."),
    "a-han-part": with_part("\u65e5\u672c fact."),
    "a-dotless-i": with_part("\u0131 bird."),
    "a-carriage-return": with_part("Fact one.\r\nFact two."),
}

# Stores Python reads or refuses in its own way: native, equal to Python's answer.
BROKEN_STORES = {
    "a-broken-synthesis": (CANDIDATES, store_file("syntheses/broken.md", "no frontmatter\n")),
    "a-broken-knowledge-note": (
        CANDIDATES,
        store_file("knowledge/queue/n7.md", "no frontmatter\n"),
    ),
    "a-note-with-a-duplicate-key": (
        CANDIDATES,
        store_file("knowledge/queue/n1.md", note("A claim", extra="claim: dup\n")),
    ),
    "a-note-with-bad-yaml": (
        CANDIDATES,
        store_file("knowledge/queue/n7.md", "---\nclaim: [unclosed\n---\nbody\n"),
    ),
    "a-note-with-topics-as-text": (
        CANDIDATES,
        store_file("knowledge/queue/n1.md", note("A claim").replace("[queue]", "queue")),
    ),
    "a-note-with-no-topics-value": (
        CANDIDATES,
        store_file("knowledge/queue/n1.md", note("A claim").replace("[queue]", "")),
    ),
    # Python iterates whatever YAML gives: a number refuses (`TypeError`), a map gives its keys, a list its items
    **{
        f"a-note-with-topics-{name}": (
            CANDIDATES,
            store_file("knowledge/queue/n1.md", note("A claim").replace("[queue]", value)),
        )
        for name, value in {
            "an-int": "1",
            "a-float": "1.5",
            "a-map": "{queue: x, 1: y}",
            "a-nested-list": "[[queue]]",
        }.items()
    },
}


DEFERRED = {
    "a-topic-file-with-bad-yaml": (CANDIDATES, store_file("topics.yaml", "a: [unclosed\n")),
    "a-topic-file-with-odd-keys": (CANDIDATES, store_file("topics.yaml", "1: {}\nqueue: {}\n")),
    "a-rows-file-that-is-not-there": (["synthesis", "integrate", "rows.txt"], None),
    # argparse's own refusals: only its wording (3.12 and 3.15 lay it out differently) is Python's
    "help": (["synthesis", "integrate", "--help"], None),
    "a-flag-with-a-value": (["synthesis", "integrate", "--candidates=1"], None),
    "two-rows-files": (["synthesis", "integrate", "a.txt", "b.txt"], None),
    "an-unknown-option": (["synthesis", "integrate", "--candidates", "--nope"], None),
    "a-group-without-its-value": (["synthesis", "integrate", "--candidates", "--group"], None),
}


def test_an_empty_rows_file_name_is_no_rows_file(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [*CANDIDATES, ""])
    assert (code, err) == (0, "")
    assert (code, out, err) == run_one(lone, machine, tmp_path)


def test_an_abbreviated_option_lists_as_the_whole_option_does(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["synthesis", "integrate", "--cand"])
    assert (code, err) == (0, "")
    assert (code, out, err) == run_one(lone, machine, tmp_path)


def test_a_store_that_is_not_there_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", *CANDIDATES])
    assert (code, out) == (2, "") and err.startswith("mem: the store folder does not exist"), err


# Python's own refusal (not argparse's): the count of file, `--candidates` and `--recover`, and a group or expected
# notes without a file. Native, byte for byte, with nothing written.
MIXED = {
    "no-choice": ["synthesis", "integrate"],
    "candidates-with-a-group": ["synthesis", "integrate", "--candidates", "--group", "g"],
    "candidates-with-a-file": ["synthesis", "integrate", "--candidates", "rows.txt"],
    "a-file-before-the-flag": ["synthesis", "integrate", "rows.txt", "--candidates"],
    "candidates-with-expected-notes": [
        "synthesis",
        "integrate",
        "--candidates",
        "--expect-notes",
        "e",
    ],
    "candidates-with-recover": ["synthesis", "integrate", "--candidates", "--recover"],
    "a-group-alone": ["synthesis", "integrate", "--group", "g"],
    "a-joined-group": ["synthesis", "integrate", "--candidates", "--group=g"],
    "an-abbreviated-group": ["synthesis", "integrate", "--candidates", "--grou", "g"],
}


@pytest.mark.parametrize("case", MIXED, ids=str)
def test_a_mixed_or_empty_choice_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, MIXED[case])
    assert (code, out, err) == (2, "", "mem: give a rows file or --candidates, not both\n")


@pytest.mark.parametrize(
    "args",
    [
        ["--candidates", "--group", ""],
        ["--candidates", "--expect-notes", ""],
        ["--group", "g", "--candidates", "--group", ""],
    ],
    ids=" ".join,
)
def test_an_empty_group_or_expected_notes_is_no_option_at_all(args, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["synthesis", "integrate", *args])
    assert (code, err) == (0, "") and out == run_one(lone, machine, tmp_path)[1]


@pytest.mark.parametrize("case", READ_AS_PYTHON_READS_IT, ids=str)
def test_text_that_depends_on_unicode_or_line_ends_is_read_as_python_reads_it(
    case, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, setup=READ_AS_PYTHON_READS_IT[case])
    assert (code, err) == (0, "") and json.loads(out) is not None


def test_a_heading_with_a_letter_unassigned_in_unicode_15_gets_the_handle_python_3_12_gave(
    lone, machine, tmp_path
):
    """U+209D has an NFKD in Unicode 18 and none in Python 3.12 (Unicode 15.0), which wrote the existing stores: the
    handle drops it on every OS. `run_one` holds the output equal to Python's."""
    setup = store_file("syntheses/queues.md", QUEUES.replace("## Empty", "## Vac\u209do"))
    code, out, err = run_one(lone, machine, tmp_path, setup=setup)
    assert (code, err) == (0, "")
    sections = [part["section"] for syn in json.loads(out) for part in syn["parts"]]
    assert "vaco" in sections


@pytest.mark.parametrize("case", BROKEN_STORES, ids=str)
def test_a_store_python_reads_or_refuses_is_answered_as_python_answers(
    case, lone, machine, tmp_path
):
    args, setup = BROKEN_STORES[case]
    run_one(lone, machine, tmp_path, args, setup=setup)


ANSWERED = {
    "a-rows-file-that-is-not-there": (2, "rows.txt"),
    "a-topic-file-with-bad-yaml": (0, '"synthesis"'),
    "a-topic-file-with-odd-keys": (0, '"synthesis"'),
}


@pytest.mark.parametrize("case", DEFERRED, ids=str)
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, setup = DEFERRED[case]
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, setup=setup)


def test_a_sandboxed_session_is_answered_as_python_answers(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, CANDIDATES, env={"MEM_SANDBOX": "1"})
