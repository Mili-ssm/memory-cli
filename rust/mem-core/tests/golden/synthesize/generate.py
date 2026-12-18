"""Writes `cases.json`: what the Python functions of `memory_cli/synthesize/` give for a corpus of hostile texts.

`rust/mem-core/tests/synthesize_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 --with pyyaml python rust/mem-core/tests/golden/synthesize/generate.py`
from the repository root writes the file; `--check` only compares.
"""

import argparse
import json
import re
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[5]
sys.path.insert(0, str(REPO))

from memory_cli.syntheses import document
from memory_cli.synthesize import backfill as bk
from memory_cli.synthesize import pipeline as sp
from memory_cli.synthesize import references as bf
from memory_cli.synthesize import run as sr
from memory_cli.synthesize import topics as tp

OUT = Path(__file__).with_name("cases.json")
A = "../knowledge/x/a.md"
B = "../knowledge/x/b.md"

REPORTS = [
    "COUNTS: checked=3 unsupported=0\n",
    "PARTS: alpha\nCOUNTS: checked=9 unsupported=1\n",
    "gamma | Gamma says one thing | absolute | n | x\nPARTS: gamma\nCOUNTS: checked=9 unsupported=1\n",
    f"REF: s:t#alpha | 1 | missing | {A}\nPARTS: \nCOUNTS: checked=4 unsupported=0\n",
    f"REF: alpha | 3 | wrong {B} | {A}\nPARTS: \nCOUNTS: checked=6 unsupported=2\n",
    f"- `REF: Alpha Part | 2 | missing | {A}.`\n * REF: beta | 1 | wrong {A} | none\nCOUNTS: checked=1 unsupported=1\n",
    "REF: alpha | x | missing | a\nREF: alpha | 1 | maybe | a\nREF: a | b\nCOUNTS: checked=1 unsupported=1\n",
    "REF: alpha | 1 | missing | a | b\nCOUNTS: checked=1 unsupported=3\n",
    "a | b | c | d | e | f | g\nCOUNTS: checked=1 unsupported=1\n",
    "a |  | c |  | \nCOUNTS: checked=1 unsupported=1\n",
    " | b | c | d | e\n a|b|c|d|e\nCOUNTS: checked=1 unsupported=1\n",
    "NOTE: /x/knowledge/a/b.md used\nNOTE: knowledge/c/d.md unused  \nNOTE: knowledge/c/d.md used\nNOTE: e used x\nNOTE:  f used\nCOUNTS: checked=2 unsupported=0\n",
    "NOTE: a/b.md unusedx\nNOTE: z\tused\nNOTE: q unused\u2028NOTE: r used\nCOUNTS: checked=2 unsupported=0 used=1 unused=1\n",
    "COUNTS: checked=2 unsupported=0 used=1 unused=1   \n",
    "COUNTS: checked=2 unsupported=0 used=1\n",
    "COUNTS: checked=2 unsupported=0 trailing\n",
    "COUNTS: checked=2 unsupported=0\nmore text after\n",
    "  COUNTS: checked=2 unsupported=0\n",
    "counts: checked=2 unsupported=0\n",
    "COUNTS: checked=\u0663 unsupported=\u0661\u0662\n",
    "COUNTS: checked=\u00b2 unsupported=1\n",
    "COUNTS: checked=99999999999999999999999999999999999999999999 unsupported=1\n",
    "",
    "\n\n  \n",
    "PARTS: a, B C ,, s:t#d-e,12-30\r\nCOUNTS: checked=1 unsupported=1\r\n",
    "PARTS:alpha\nPARTS: beta\nCOUNTS: checked=1 unsupported=0\n",
    "x PARTS: alpha\nCOUNTS: checked=1 unsupported=0\n",
    "PARTS: Caf\u00e9, \u65e5\u672c\u8a9e, \u00dcber ,\nCOUNTS: checked=1 unsupported=0\n",
    "p | s | k | n | f\rq | s | k | n | f\rCOUNTS: checked=1 unsupported=2\r",
    "p | s | k | n | f\u2028q | s | k | n | f\x0bCOUNTS: checked=1 unsupported=2",
    "`REF: a | 1 | missing | " + A + "`\nCOUNTS: checked=1 unsupported=1\n",
    "REF: a | 1 | wrong  | " + A + "\nREF: a | 1 | wrong x| y\nCOUNTS: checked=1 unsupported=1\n",
    "REF: a | 1 | missing |\nREF: a | 1 | missing | NONE.\nREF: b | 2 | wrong c. | None\nCOUNTS: checked=1 unsupported=1\n",
    "REF: "
    + "a" * 2000
    + " | 1 | missing | "
    + "b" * 2000
    + "\n"
    + "w" * 4000
    + "\nCOUNTS: checked=1 unsupported=1\n",
    "```\nCOUNTS: checked=1 unsupported=1\nPARTS: z\n```\nCOUNTS: checked=0 unsupported=0\n",
    f"REF: alpha | 12345678901234567890 | missing | {A}\nREF: beta | 1234567890123456789012345678901234567890 | wrong {B} | {A}\nCOUNTS: checked=12345678901234567890123456789012345678901234567890 unsupported=1\n",
    f"REF: alpha | 0000000000000000000000000000000000000000007 | missing | {A}\nREF: a | \u0661\u0662\u0663 | wrong {B} | none\nCOUNTS: checked=1 unsupported=1\n",
    "p | s | k | n | f | with | pipes\nREF: [a] | 1 | missing | (b)\nCOUNTS: checked=1 unsupported=1\n",
    "part | start | kind | note | fix\n  indented | start | kind | note | fix\nCOUNTS: checked=1 unsupported=2\n",
]

ANSWERS = [
    "",
    "nothing",
    "  Nothing.\n",
    "NOTHING..",
    "nothing .",
    "noth\u0131ng",
    "NOTH\u0130NG",
    f"alpha | 1 | {A}\nbeta | 2 | none\n",
    f"s:t#alpha | 1 | `{A}`\n```\nalpha | 1 | {A}\n```\n~~~\n",
    f"alpha | 1 | <{A}>.\nalpha | 1 | <{A}>.\nbad line\n\n   \nalpha|1|NONE\nalpha | 1 | None\n",
    f"  `alpha | 1 | {A}` \n`alpha` | 1 | x\nalpha | 1 | `x`` \nalpha | 1 | x`\n",
    "alpha | \u0663 | x\nalpha | 3 | y z\nalpha | 1 |\n| 1 | x\nalpha | 1 | x | y\n",
    f"alpha | 1 | {A}\r\nbeta | 2 | none\r\n",
    f"alpha | 1 | {A}\rbeta | 2 | none\r",
    f"alpha | 1 | {A}\u2028beta | 2 | none\x0bgamma | 3 | x",
    "a#b#c | 1 | x\ns:s:t | 1 | y\nz`z | 1 | w\n",
    "alpha | 99999999999999999999999999999999999999999999 | x\n",
    "alpha | 12345678901234567890 | x\nalpha | 1234567890123456789012345678901234567890 | none\nalpha | 0012 | y\nalpha | 12 | y\n",
    "alpha " + "x" * 3000 + " | 1 | x\n" + "y" * 8000,
    "\t\talpha\t|\t4\t|\tfoo.\n",
    "Nothing else\nalpha | 1 | x\n",
]


def doc(*sections, front=True, summary=True):
    head = (
        "---\ntitle: T\ntopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n"
        if front
        else ""
    )
    body = "## Summary\n\nThe summary.\n\nSources: experience 2026-01-01\n\n" if summary else ""
    return head + body + "".join(sections)


PART_A = (
    f"## Alpha\n\nFirst plain sentence here. Second one is backed. [a]({A})\n\nThird has an [inline]({B}) one in it.\n\n"
    f"| col | val |\n| --- | --- |\n| row | x |\n\nSources: [a]({A}), [b]({B})\n\n"
)
PART_B = f"## Beta\n\nBeta says something plain. [b]({B})\n\nSources: [b]({B})\n\n"
PART_G = (
    "## Gamma\n\nGamma says one thing. Gamma says another.\n\nSources: experience 2026-01-01\n\n"
)

SYNTHESES = [
    doc(PART_A, PART_B, PART_G),
    doc(PART_A, PART_B, PART_G).replace("\n", "\r\n"),
    doc(PART_A, PART_A, PART_B),
    doc(
        "## Caf\u00e9 \u00dcber\n\nCaf\u00e9 sentence. [a](" + A + f")\n\nSources: [a]({A})\n\n",
        f"## \u65e5\u672c\u8a9e\n\nJapanese here.\n\nSources: [b]({B})\n\n",
    ),
    doc(
        "## Fenced\n\n```\n## Not A Part\n```\n\nText before. [a]("
        + A
        + ")\n\n~~~\n## Also Not\n~~~\n\nSources: [a]("
        + A
        + ")\n\n"
    ),
    doc(PART_A, PART_B, summary=False),
    doc(PART_A, front=False),
    doc(
        "## Tail\n\n**Label.** Sentence one. See e.g. this thing. Et al. [a]("
        + A
        + f")\n\n- item one: [b]({B})\n- item two.\n\nSources: [a]({A}), [b]({B}), [c](../knowledge/x/c.md)\n"
    ),
    doc("## Odd\n\nline with lone\rcarriage return. [a](" + A + ")\n\nSources: [a](" + A + ")\n\n"),
    doc(
        "## Percent\n\nEscaped target. [a](../knowledge/x/a%2Eb.md) And more. [h](../knowledge/x/a%23b.md)\n\nSources: [a](../knowledge/x/a%2Eb.md)\n\n"
    ),
    doc("## Long\n\n" + "word " * 3000 + "end. [a](" + A + ")\n\nSources: [a](" + A + ")\n\n"),
    doc(
        "## Questions? Yes!\n\nWhy? Because. [a]("
        + A
        + ")\n\n> quoted. [b]("
        + B
        + ")\n\nSources: https://example.com, [a]("
        + A
        + "), [x](#anchor), [m](mailto:a@b.c)\n\n"
    ),
    "",
    "## Summary\n",
    "---\ntitle: T\n---\n## Summary\n",
    doc("## A\n\ntext\n\n## A\n\nagain\n\n## a\n\nthird\n"),
    "---\rtitle: T\rtopics: [t]\rcreated: 2026-01-01\rupdated: 2026-01-02\r---\r\r## Summary\r\rS.\r",
    "---\ntitle: T\rtopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n",
    "---\ntitle: T\ntopics: [t]\ncreated: 2026-01-01\r\nupdated: 2026-01-02\r\n---\n\n## Summary\n\nS.\n",
    "---\ntitle: T\ntopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n\nS.\n\n## A\n\nfoo\rbar. [l](../a.md)\n\nSources: [l](../a.md)\n",
    "---\ntitle: @x\n---\n\n## Summary\n",
    "---\ntitle: {a\n---\n\n## Summary\n",
    "---\ntitle: *x\n---\n\n## Summary\n",
    "---\ntitle: !!python/object:os.system x\n---\n\n## Summary\n",
    "---\ntitle: &a T\ntopics: *a\n---\n\n## Summary\n",
    "---\ntitle: T\ntitle: U\n---\n\n## Summary\n",
    "---\n- a\n- b\n---\n\n## Summary\n",
    "---\ntitle: T\ntopics: [t]\ncreated: 2026-02-30\nupdated: 2026-01-02\n---\n\n## Summary\n",
    "---\ntitle: '\u00e9\n  x'\ntopics: [t]\n---\n\n## Summary\n",
    "---\na: b: c\n---\n\n## Summary\n",
    "---\ntitle: %x\n---\n\n## Summary\n",
    "---\ntitle: |\n  x\n y\n---\n\n## Summary\n",
    "---\n? a\n? b\n---\n\n## Summary\n",
    '---\ntitle: T\ntopics: ["a", b,]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n',
    "---\ntitle: !!binary x\n---\n\n## Summary\n",
    '---\ntitle: "\\q"\n---\n\n## Summary\n',
    "---\ntitle: T\ntopics: [t\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n",
    '---\ntitle: "T\ntopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n',
    "---\ntitle: T\n\ttopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n",
    "---\ntitle: Caf\u00e9\ntopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n\nS.\n",
    "---\ntitle: T\ntopics: [t]\ncreated: 2026-01-01\nupdated: 2026-01-02\n---\n\n## Summary\n\nS.\n\n## Code\n\n```\nx: [\n```\n\n[l](../a.md)\n",
    doc("##  Spaced   heading  \n\ntext.\n\nSources: experience 2026-01-01\n\n", "##\tTab\n\nx\n"),
]

SPLIT_PAIRS = [
    (0, 0),
    (0, 1),
    (0, 2),
    (0, 4),
    (2, 2),
    (2, 0),
    (3, 3),
    (12, 0),
    (0, 12),
    (14, 16),
]
# Pairs the guard sees through `read_text`: a lone CR that hides a new heading, and a rewrite of line ends only.
GUARD_PAIRS = [
    ("## a\nx\n", "## a\nx\r## new\ry\n"),
    ("## a\nx\n## b\ny\n", "## a\r\nx\r\n## b\r\ny\r\n"),
    ("## a\nx\n## b\ny\n", "## a\rx\r## b\ry\r"),
    ("## a\nx\n## b\ny\n", "## a\rx\r## b\rz\r"),
    ("## a\nx\n## a\ny\n", "## a\nx2\n## a\ny\n"),
    ("## a\nx\n## a\ny\n", "## a\nx\n## a\ny2\n"),
    ("## a\nx\n## a\ny\n", "## a\nx\n"),
]
ALLOWED = [[], ["alpha"], ["beta", "gamma"], ["alpha", "beta", "gamma"]]

DONE_TEXTS = [
    "",
    "{}",
    "[]",
    "null",
    '{"s": {"a": {"p": "abc"}}}',
    '{"s": {"a": {"p": "abc"}}, "t": {}}',
    '{"s": {"a": {"p": 1}}}',
    '{"s": {"a": []}}',
    '{"s": []}',
    '{"s": {"a": {"p": "x", "p": "y"}}, "s": {"b": {"q": "z"}}}',
    '{"s": {"a": {"p": "\\u00e9\\ud83d\\ude00"}}, "\\u00e9": {}}',
    '{"s": {"a": {"p": "\\ud800"}}}',
    '{"s": {"a": {"p": "x"}}} trailing',
    '\ufeff{"s": {}}',
    '{"s": {"a": {"p": "x"}}, NaN}',
    '{"b": {"z": {"k": "1"}, "a": {"k": "2"}}, "a": {}}',
    ' \n{\n "s" : { }\n}\n',
]
SAVES = [
    ("s", "a", {"p": "1"}),
    ("s", "new", {"q": "2", "p": "3"}),
    ("\u00e9", "\u65e5", {"\u00fc": "\ud83d\ude00"}),
    ("s", "a", {}),
]


def read_text(text):
    """What `Path.read_text` gives for the text: universal newlines, as the guard reads the fixer's file."""
    return text.replace("\r\n", "\n").replace("\r", "\n")


def has_repeated(text):
    """Whether two parts of the text share a handle (`changed_outside` keeps only the last of them)."""
    pieces = re.split(r"^(?=## )", read_text(text), flags=re.MULTILINE)[1:]
    handles = [sp.section_handle(p.splitlines()[0][3:]) for p in pieces]
    return len(handles) != len(set(handles))


def parsed_report(text, tmp):
    path = tmp / "report.md"
    path.write_bytes(text.encode("utf-8", "surrogatepass"))
    return sp.parse_report(path)


def run():  # ruff: ignore[complex-structure, too-many-locals, too-many-statements] - one corpus, one pass: split only when it grows
    cases = {}
    tmp = Path(tempfile.mkdtemp(prefix="synth-golden-"))
    reports = []
    for text in REPORTS:
        got = parsed_report(text, tmp)
        entry = {"text": text, "report": got}
        if got is not None:
            entry["scope"] = {
                "": sp.scope_text(got, ""),
                "answer": sp.scope_text(got, "  alpha: sentence one  \n"),
                "long": sp.scope_text(got, "\u00e9" * 2100),
            }
            entry["ref_lines"] = sp._ref_lines(got["refs"])
        reports.append(entry)
    cases["reports"] = reports

    syntheses = []
    document_resolved = document._resolved
    document._resolved = lambda base, target: Path("/R") / document._file_part(target)
    try:
        for text in SYNTHESES:
            path = tmp / "syn.md"
            path.write_bytes(text.encode("utf-8"))
            loaded = document.load_one(path)
            entry = {"text": text, "error": loaded.error, "units_text": sp.units_text(path)}
            entry["parts"] = [
                {"handle": s.handle, "heading": s.heading, "text": s.text, "sources": s.sources}
                for s in loaded.parts
            ]
            chosen_all = bf.select(path, {})
            entry["select"] = [
                {
                    "handle": p["handle"],
                    "units": [[u.n, u.plain, u.refs] for u in p["units"]],
                    "bare": [u.n for u in p["bare"]],
                    "sources": p["sources"],
                    "fingerprint": p["fingerprint"],
                }
                for p in chosen_all
            ]
            if chosen_all:
                done = {chosen_all[0]["handle"]: chosen_all[0]["fingerprint"]}
                entry["select_done"] = [p["handle"] for p in bf.select(path, done)]
                units_file, notes_file = bf.write_input(path, chosen_all[-1:], tmp)
                entry["input_last"] = {
                    "units": units_file.read_text(encoding="utf-8"),
                    "notes": notes_file.read_text(encoding="utf-8"),
                }
                units_file, notes_file = bf.write_input(path, chosen_all, tmp)
                entry["input_all"] = {
                    "units": units_file.read_text(encoding="utf-8"),
                    "notes": notes_file.read_text(encoding="utf-8"),
                }
            entry["count_parts"] = sr.count_parts(path)
            syntheses.append(entry)
    finally:
        document._resolved = document_resolved
    cases["syntheses"] = syntheses

    cases["resolve_parts"] = [
        {
            "parts": parts,
            "text": SYNTHESES[0 if i % 2 == 0 else 1],
            "out": sp.resolve_parts(parts, SYNTHESES[0 if i % 2 == 0 else 1]),
        }
        for i, parts in enumerate([
            ["3-9", "alpha", "x"],
            ["1-2", "01-2", "\u0663-4", "5-"],
            ["alpha", "alpha"],
            [],
            ["9999999999999999999999-1"],
            ["-3", "3-", "3-3-3"],
        ])
    ]
    cases["resolve_parts"].append({
        "parts": ["7-9", "9-9"],
        "text": "x\x0c## Heading A\u2028## B\r\n## C\n",
        "out": sp.resolve_parts(["7-9", "9-9"], "x\x0c## Heading A\u2028## B\r\n## C\n"),
    })
    splits = [{"text": t, "out": list(sp.split_parts(read_text(t)).items())} for t in SYNTHESES]
    splits += [
        {"text": t, "out": list(sp.split_parts(read_text(t)).items())}
        for t in [
            "## ",
            "## a\n## b\r\n## c",
            "x\n## a\x0bq\n",
            "## a\u2028## b\n## b\n",
            "\n\n## \u00e9\n",
            "x\r## hidden\rbody\r",
            "## a\r\nx\r\n## b\r\ny",
        ]
    ]
    cases["split_parts"] = splits
    texts = [(SYNTHESES[a], SYNTHESES[b]) for a, b in SPLIT_PAIRS] + GUARD_PAIRS
    cases["changed_outside"] = [
        {
            "before": before,
            "after": after,
            "allowed": allowed,
            "out": sp.changed_outside(read_text(before), read_text(after), allowed),
            "repeated": has_repeated(before) or has_repeated(after),
        }
        for before, after in texts
        for allowed in ALLOWED
    ]
    cases["answers"] = [{"text": t, "out": list(bf.parse_answer(t))} for t in ANSWERS]

    dones = []
    for text in DONE_TEXTS:
        path = tmp / "done.json"
        path.write_bytes(text.encode("utf-8", "surrogatepass"))
        _data, ok = bf.load_done(path)
        entry = {"text": text, "readable": ok}
        if ok:
            entry["saves"] = []
            for store, handle, entries in SAVES:
                path.write_bytes(text.encode("utf-8", "surrogatepass"))
                bf.save_done(path, store, handle, entries)
                entry["saves"].append(path.read_text(encoding="utf-8"))
        dones.append(entry)
    cases["done"] = dones
    cases["done_saves"] = [[s, h, e] for s, h, e in SAVES]

    curate = [
        "knowledge: 3 notes\nno synthesis:\n  alpha  3 notes\n  beta-two  12 notes  \n   gamma  1 notes\n  delta 4 notes\n  \u00e9t\u00e9  \u0663 notes\n\nother\n  zeta  9 notes\n",
        "no synthesis\n  a  1 notes\r\nno synthesis again\n  b  2 notes\nx\n  c  3 notes\n",
        "",
        "  a  1 notes\n",
        "no synthesis\n\n  a  1 notes\n\x0c  b  2 notes\n  c  1 notes extra\n",
    ]
    cases["curate"] = [{"text": t, "out": sr.topics_without_synthesis(t)} for t in curate]
    attach = [
        (
            "knowledge/a/b.md\ts:t#alpha\nknowledge/a/b.md\ts:t#alpha  \nknowledge/a/b.md s:t#alpha\nknowledge/.md\ts:t#a\n"
            "knowledge/x.md\ts:t#a#b\nknowledge/x.md\ts:#a\nknowledge/x.md\ts:t#\nknowledge/x.md.md\ts:t#a\tx\nliterature/a.md\ts:t#a\n"
            "knowledge/\u00e9.md\ts:\u00e9#\u00fc\nknowledge/a.md\t s:t#a\nknowledge/a.mdx\ts:t#a\n"
        ),
        "knowledge/a/b.md\ts:t#alpha\rknowledge/c.md\ts:u#beta\u2028knowledge/d.md\ts:v#g\n",
        "",
    ]
    cases["attach"] = [{"text": t, "out": sr.attach_lines(t)} for t in attach]
    notes = [
        '---\ntitle: x\npart_of: "t#alpha"\n---\nbody\n',
        "---\npart_of: t#alpha\n---\n",
        '---\npart_of: "t#alpha\n---\n',
        '---\npart_of: t#alpha"\n---\n',
        '---\npart_of: ""\nother: 1\npart_of: second\n---\n',
        "---\r\npart_of: crlf\r\n---\r\n",
        '---\r\npart_of: "crlf"\r\n---\r\n',
        "---\npart_of:  two\n---\n",
        "no frontmatter\npart_of: x\n",
        "---\npart_of:\n---\n",
        '---\npart_of: "a"b"\n---\n',
        "---\nPart_of: a\n x\npart_of: caf\u00e9\n---\n",
    ]
    cases["part_of"] = [{"text": t, "out": part_of_text(t, tmp)} for t in notes]

    def trow(topic, status="ok", **kw):
        row = tp.new_row(topic, status)
        row.update(kw)
        return row

    rows = [
        tp.new_row("alpha"),
        trow(
            "b\u00e9ta",
            "failed: budget spent",
            parts=3,
            attached=2,
            fixed=1,
            deleted=1,
            reverted=0,
            refs=4,
            refs_refused=1,
            refs_none=2,
            mem_check=0,
            cost=0.1235,
        ),
        trow("gamma-long-topic-name", "ok, references not added: x  ", mem_check=1, cost=12.0005),
        trow("d", " ", mem_check="-", cost=0.0005),
    ]
    cases["topic_rows"] = {
        "new": tp.new_row("t", "x"),
        "tables": [tp.table(rows[:i]) for i in range(len(rows) + 1)],
        "rows": rows,
        "dry": [
            {
                "topics": ts,
                "budget": b,
                "references": r,
                "out": tp._dry_run_line(ts, b, references=r),
            }
            for ts in (["a"], ["a", "b", "c"], [], ["x"] * 7)
            for b in (0.0, 1.5, 2.005)
            for r in (True, False)
        ],
    }
    brow = bk._backfill_row
    results = [
        brow("s", 2, 5) | {"applied": 3, "mem_check": 0},
        brow("s", 2, 5) | {"applied": 3, "mem_check": 1},
        brow("s", 2, 5) | {"applied": 3, "mem_check": "-"},
        brow("s", 2, 5) | {"applied": 0, "mem_check": 1, "status": "failed: refs: boom"},
        brow("s", 2, 5) | {"status": "failed: " + "x" * 200},
        brow("s", 2, 5) | {"status": "not started: budget"},
        brow("s", 2, 5) | {"status": "ok, done list not saved: x"},
    ]
    cases["reference_status"] = [
        {"result": r, "topic": "t\u00e9", "out": tp._reference_status(r, "t\u00e9")}
        for r in results
    ]
    brows = [
        brow("one", 2, 5),
        brow("two-\u00e9", 1, 3, "failed: x")
        | {
            "proposed": 2,
            "applied": 1,
            "refused": 1,
            "none": 1,
            "unreadable": 2,
            "repeated": 3,
            "mem_check": 0,
            "cost": 0.0455,
        },
        brow("three", 0, 0, "not started: budget") | {"mem_check": "-", "cost": 1.0005},
    ]
    cases["backfill"] = {
        "row": brow("h", 4, 9),
        "tables": [bk.backfill_table(brows[:i]) for i in range(len(brows) + 1)],
        "rows": brows,
    }
    chosen = bf.select(tmp / "syn.md", {})
    proposals = []
    path = tmp / "syn.md"
    path.write_bytes(SYNTHESES[0].encode("utf-8"))
    chosen = bf.select(path, {})
    founds = [
        [
            ("alpha", 1, "none"),
            ("alpha", 2, A),
            ("beta", 1, "none"),
            ("nope", 1, "none"),
            ("alpha", 99, "none"),
            ("gamma", 1, B),
        ],
        [
            ("alpha", 12345678901234567890, "none"),
            ("beta", 1234567890123456789012345678901234567890, A),
            ("alpha", 1234567890123456789012345678901234567890, "none"),
        ],
        [],
        [("alpha", 3, "x")],
    ]
    for found in founds:
        run_ = object.__new__(bk._BackfillRun)
        logs: list[str] = []
        run_.handle, run_.parts, run_.row, run_.log = "syn", chosen, {"none": 0}, logs.append
        lines = run_._proposals(found)
        proposals.append({"found": found, "lines": lines, "none": run_.row["none"], "logs": logs})
    cases["proposals"] = {
        "parts": [[p["handle"], [[u.n, u.plain] for u in p["units"]]] for p in chosen],
        "runs": proposals,
    }
    sessions = [
        {
            "role": "checker",
            "model": "haiku",
            "costs": {"haiku": 0.5},
            "cost": 0.5,
            "wall": 1.5,
            "writes": 1,
            "write_errors": 0,
            "denied": 0,
            "tool_errors": 2,
            "has_result": True,
            "error": False,
            "extra": 1,
        },
        {
            "role": "fixer",
            "model": "sonnet",
            "costs": {},
            "cost": 0.0,
            "wall": 0.0,
            "writes": 0,
            "write_errors": 0,
            "denied": 1,
            "tool_errors": 0,
            "has_result": True,
            "error": True,
        },
        {
            "role": "writer",
            "model": "haiku",
            "costs": {"a": 1.0, "b": 2.0},
            "cost": 3.0,
            "wall": 2.0,
            "writes": 5,
            "write_errors": 1,
            "denied": 0,
            "tool_errors": 0,
            "has_result": False,
            "error": False,
        },
    ]
    cases["summary"] = [{"session": s, "out": sp.summary(s)} for s in sessions]
    return cases


def part_of_text(text, tmp):
    path = tmp / "note.md"
    path.write_bytes(text.encode("utf-8"))
    return sr.part_of(path)


def bigify(value):
    """An integer past 63 bits as `{"big": "<digits>"}`: JSON readers lose it."""
    if isinstance(value, bool):
        return value
    if isinstance(value, int) and abs(value) >= 2**63:
        return {"big": str(value)}
    if isinstance(value, dict):
        return {k: bigify(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [bigify(v) for v in value]
    return value


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    text = json.dumps(bigify(run()), indent=1, ensure_ascii=True) + "\n"
    if args.check:
        sys.exit(0 if OUT.read_text(encoding="utf-8") == text else "cases.json is stale")
    OUT.write_text(text, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
