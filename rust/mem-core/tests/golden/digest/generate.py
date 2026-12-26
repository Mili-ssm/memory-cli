"""Writes `cases.json`: what the functions of `memory_cli/digest/lessons.py` (and the two answer readers of
`corroborate/digest.py`, `_digest_state` and `_digest_verdicts`) give for hand-picked lessons, stored digests, state
files and model answers.

`rust/mem-core/tests/digest_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 python rust/mem-core/tests/golden/digest/generate.py` from the
repository root writes the file; `--check` only compares. Synthetic data only: no store is read.
"""

import argparse
import dataclasses
import datetime
import json
import sys
import tempfile
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[5]
sys.path.insert(0, str(REPO))

from memory_cli.corroborate import digest as driver
from memory_cli.digest import lessons as dg
from memory_cli.memories.model import Memory

OUT = Path(__file__).with_name("cases.json")
TODAY = datetime.date(2026, 12, 18)

TOPICS = ["tabs", "git hooks", "b4", "zz-9", "a"]
CLAIMS = [
    "use tabs",
    "Pinning may help; seen once",
    "Configuración: añade el índice — ¡ya!",
    "spaced \t out \n twice",
    "never  push  without tests",
    "emoji \U0001f600 outside the plane",
    "the owner's files are read only",
    "İstanbul \u017ftraße usually",
]
SHORTS = [
    "Use tabs",
    "Pin it",
    "Añade el índice",
    "Never push untested",
    "x" * 120,
    "ñ" * 120,
    None,
    "",
    " spaced ",
    "two\nlines",
    "y" * 121,
    "a \x00 control",
]
CONTEXTS = [None, None, "", "in  a\ttest", "línea\nuno"]
TEXTS = [
    "Use tabs",
    "Pin it",
    "Always use tabs",
    "Tabs may help",
    "See https://example.org",
    "See WWW.example.org",
    "The owner wants it",
    "Añade el índice",
    "Sometimes never",
    "x" * 80,
    "x" * 81,
    "ñ" * 80,
    "x" * 120,
    "\U0001f600" * 120,
    "x" * 121,
    "",
    "   ",
    " lead",
    "trail ",
    "nbsp\xa0",
    "two\nlines",
    "cr\rhere",
    "end\n",
    "sep\u2028arator",
    "next\x85line",
    "us\x1fsep",
    "bell\x07",
    "tab\tinside",
    "del\x7f",
    "c1\x9b control",
    "zero\u200bwidth",
    "bidi\u202eoverride",
    "ends.",
    "ends:",
    ".",
    'quotes "d" back\\slash /',
]
ODD = [None, True, 0, 1.5, "text", [], {}, ["a"], {"a": 1}]


def memory(handle: str, **over) -> Memory:
    base = {
        "scope": "global",
        "handle": handle,
        "kind": "lesson",
        "claim": f"claim of {handle}",
        "created": TODAY - datetime.timedelta(days=10),
        "observed": 1,
        "status": "active",
        "context": None,
        "valid_until": None,
        "sources": [],
        "body": "",
        "error": None,
        "origin": "transcript",
        "path": None,
    }
    return Memory(**{**base, **over})


def shown(m: Memory) -> dict:
    """The fields the Rust test sets on a base record (a date as its ISO text)."""
    out = {}
    for f in dataclasses.fields(Memory):
        value = getattr(m, f.name)
        if f.name in USED and value is not None:
            out[f.name] = value.isoformat() if isinstance(value, datetime.date) else value
    return out


USED = {
    "handle",
    "kind",
    "claim",
    "created",
    "status",
    "context",
    "short",
    "topic",
    "load",
    "origin",
    "weight",
    "owner_confirmed",
}


def lesson(handle: str, topic: str | None = "tabs", short="Use tabs", **over) -> Memory:
    """A lesson that is ready to load unless `over` says otherwise."""
    return memory(handle, topic=topic, short=short, owner_confirmed=TODAY, **over)


def mixed_lessons() -> list[Memory]:
    """Every gate of the selection, every form of a short text, a context and a claim, and handles that sort by code."""
    forms = [
        lesson(
            f"f{i:02d}",
            short=short,
            claim=CLAIMS[i % len(CLAIMS)],
            context=CONTEXTS[i % len(CONTEXTS)],
        )
        for i, short in enumerate(SHORTS)
    ]
    return [
        *forms,
        lesson("z_3", "git hooks", claim=CLAIMS[2], context=CONTEXTS[4], weight="strong"),
        lesson("\u00e9-1", "git hooks", claim=CLAIMS[5], weight="light"),
        lesson("M2", "git hooks", claim=CLAIMS[7], load="index"),
        lesson("m10", "git hooks", short="Never push untested"),
        lesson("m9", "git hooks", load="no"),
        lesson("decided", "git hooks", kind="decision"),
        lesson("refuted", "git hooks", status="refuted"),
        memory("unconfirmed", topic="git hooks", short="Pin it"),
        lesson("lonely", "b4"),
        lesson("topicless", None),
    ]


def stored_lessons() -> list[Memory]:
    """Four topics: one to keep with work, one with none, one with a stale heading, one the digest lacks."""
    return [
        lesson("keep-fresh", "keep"),
        lesson("keep-stale", "keep"),
        lesson("keep-moved", "keep"),
        lesson("keep-new", "keep"),
        lesson("keep-bare", "keep", short=None, load="index"),
        lesson("done-a", "done"),
        lesson("done-b", "done"),
        lesson("old-fits", "old"),
        lesson("old-unfaithful", "old"),
        lesson("old-unjudged", "old"),
        lesson("old-new", "old"),
        lesson("zz-a", "zz"),
        lesson("zz-b", "zz"),
    ]


def stored_digest(topics: dict, spec: dict) -> dict:
    """`spec`: topic -> (the heading is fresh, {handle: "fresh", "stale" or "moved" (under another heading)})."""
    out = {}
    for topic, (fresh, marks) in spec.items():
        lessons = {m.handle: m for m in topics.get(topic, [])}
        of = dg.heading_print(list(lessons.values())) if fresh else "0" * 16
        lines = {
            handle: {
                "text": f"Stored {handle}",
                "of": "1" * 16 if mark == "stale" else dg.line_print(lessons[handle]),
                "under": "2" * 16 if mark == "moved" else of,
            }
            for handle, mark in marks.items()
            if handle in lessons
        }
        if "left" in marks:
            lines["left"] = {"text": "Left the topic", "of": "x", "under": of}
        out[topic] = {"heading": f"About {topic}", "of": of, "lines": lines}
    return {"topics": out}


STORED = {
    "keep": (
        True,
        {"keep-fresh": "fresh", "keep-stale": "stale", "keep-moved": "moved", "left": ""},
    ),
    "done": (True, {"done-a": "fresh", "done-b": "fresh"}),
    "old": (
        False,
        dict.fromkeys(["old-fits", "old-unfaithful", "old-unjudged"], "fresh"),
    ),
    "gone": (True, {}),
}


def state_value(topics: dict, headings: dict, lines: dict) -> dict:
    """`headings`: topic -> tries of its heading; `lines`: (topic, handle) -> tries of that line."""
    tries = {"h:gone@0": 1, "l:gone@0@0": 2}
    for topic, count in headings.items():
        tries[dg._heading_key(topic, topics[topic])] = count
    for (topic, handle), count in lines.items():
        m = next(m for m in topics[topic] if m.handle == handle)
        tries[dg._line_key(m, topics[topic])] = count
    return {"tries": tries, "failures": {"count": 1, "fingerprint": "f"}}


ODD_STATES = [
    None,
    [],
    "x",
    {},
    {"tries": [], "failures": []},
    {"tries": {"a": "1", "b": 0, "c": -1, "d": 1.5, "e": True, "f": 2, "g": None}},
    {"failures": {"count": "3", "fingerprint": 7}, "extra": 1},
    {"failures": {"count": -2}, "tries": None},
    {"failures": {"count": True, "fingerprint": ["a", "á"]}},
]


def state_of(value) -> dict:
    """What the step holds for a state file with this value (`jobs.read_json` gives {} for a non-object)."""
    found = value if isinstance(value, dict) else {}
    with mock.patch.object(driver.jobs, "read_json", return_value=found):
        return driver._digest_state(Path("unused"))


def as_numbers(state: dict) -> dict:
    """Python keeps a stored `true` as `true` (it counts as 1); the Rust state writes the number, so the golden does."""
    failures = state["failures"]
    return {
        "tries": {k: int(v) for k, v in state["tries"].items()},
        "failures": {**failures, "count": int(failures["count"])},
    }


def text_of_digest(digest: dict) -> str:
    with tempfile.TemporaryDirectory() as folder:
        dg.write(Path(folder), digest)
        return (Path(folder) / dg.FILE).read_text(encoding="utf-8")


def read_text_as_digest(text: str) -> dict:
    with tempfile.TemporaryDirectory() as folder:
        (Path(folder) / dg.FILE).write_text(text, encoding="utf-8", newline="\n")
        return dg.read(Path(folder))


def good_answer(works: list) -> dict:
    """A heading (also where it is kept) and a line for every lesson asked."""
    return {
        "topics": [
            {
                "topic": w.topic,
                "heading": "Keep it small",
                "lines": [{"id": f"g:{m.handle}", "line": "Use tabs"} for m in w.write],
            }
            for w in works
        ]
    }


def passed(pairs: list) -> dict:
    return {
        "verdicts": [{"id": i, "fits": True, "faithful": True, "reason": "ok"} for i, *_ in pairs]
    }


def refused_answer(works: list) -> dict:
    """Odd items before, between and after the answers, and per topic one of each refusal."""
    by_topic = {w.topic: [f"g:{m.handle}" for m in w.write] for w in works}

    def lines(topic, *texts):
        return [{"id": i, "line": t} for i, t in zip(by_topic[topic], texts, strict=False)]

    return {
        "topics": [
            *ODD,
            {"topic": "unasked"},
            {"topic": 3},
            {"heading": "H"},
            {"topic": "ends", "heading": "Ends.", "lines": lines("ends", "Use tabs", "Pin it")},
            {"topic": "missing", "heading": 3, "lines": lines("missing", "Use tabs", "Pin it")},
            {"topic": "no-lines", "heading": "Keep it small", "lines": "text"},
            {
                "topic": "unfit",
                "heading": "Keep it small",
                "lines": lines("unfit", "Use tabs", "Pin it"),
            },
            {"topic": "unfit", "heading": "second", "lines": []},
            {
                "topic": "unjudged",
                "heading": "Keep it small",
                "lines": lines("unjudged", "Use tabs", "Pin it"),
            },
            {
                "topic": "mixed",
                "heading": "Keep it small",
                "lines": [
                    *ODD,
                    {"id": "mixed-a", "line": "no prefix"},
                    {"id": "g:none", "line": "x"},
                    {"id": "g:mixed-a", "line": 3},
                    {"id": 3, "line": "x"},
                    *lines(
                        "mixed",
                        "Use tabs",
                        "Tabs may help",
                        "Pin it",
                        "two\nlines",
                        "Keep it small",
                    ),
                    {"id": "g:mixed-a", "line": "second answer"},
                ],
            },
        ]
    }


def refused_checks(pairs: list) -> dict:
    """By the pair's handle: unfit, unfaithful, no verdict at all, or passed."""
    rows: list = [*ODD, {"id": 3}, {"fits": True}]
    for ident, *_ in pairs:
        if ident.startswith("g:unjudged") or ident == "g:mixed-c":
            continue
        fits = "true" if ident.startswith("g:unfit") else True
        faithful = "yes" if ident == "g:mixed-a" else True
        rows += [
            {"id": ident, "fits": fits, "faithful": faithful, "reason": "porque \u00e9"},
            {"id": ident, "fits": False, "faithful": False, "reason": 3},
        ]
    return {"verdicts": rows}


def kept_checks(pairs: list) -> dict:
    """The verdicts on the carried lines of a rewritten heading: kept, unfaithful, unanswered."""
    rows = []
    for ident, *_ in pairs:
        if ident == "g:old-unjudged":
            continue
        rows.append({
            "id": ident,
            "fits": True,
            "faithful": ident != "g:old-unfaithful",
        })
    return {"verdicts": rows}


def work_row(w) -> dict:
    return {
        "topic": w.topic,
        "lessons": [m.handle for m in w.lessons],
        "heading_state": w.heading_state,
        "heading": w.heading,
        "write": [m.handle for m in w.write],
        "keep": w.keep,
    }


def world(  # ruff: ignore[too-many-arguments, too-many-locals, too-many-positional-arguments] -- one golden row, its inputs spelled out
    lessons: list[Memory],
    spec: dict | None = None,
    headings: dict | None = None,
    lines: dict | None = None,
    answer=good_answer,
    checker=passed,
) -> dict:
    """Lessons, a stored digest and a state, what a run asks for, the model answers and what comes of them."""
    topics = dg.topics_of(lessons, TODAY)
    digest = stored_digest(topics, spec or {})
    state_file = state_value(topics, headings or {}, lines or {})
    state = state_of(state_file)
    works = dg.work(topics, digest, state)
    early, early_state = dg.pruned(digest, state, topics)
    answered = answer(works)
    proposed = dg.validate(answered, works)
    pairs = dg.pairs(works, proposed)
    checked = checker(pairs)
    read = driver._digest_verdicts(checked)
    verdicts, reasons = read if read is not None else ({}, {})
    new, new_state, counts = dg.decide(works, proposed, verdicts, digest, state)
    cut, cut_state = dg.pruned(new, new_state, topics)
    return {
        "lessons": [shown(m) for m in lessons],
        "digest": text_of_digest(digest),
        "state": json.dumps(state_file),
        "topics": {t: [m.handle for m in ls] for t, ls in topics.items()},
        "keys": {
            t: [dg._heading_key(t, ls), *[dg._line_key(m, ls) for m in ls]]
            for t, ls in topics.items()
        },
        "headings": {t: dg.heading(digest, t, ls) for t, ls in topics.items()},
        "lines": {t: [dg.line(digest, t, m, ls) for m in ls] for t, ls in topics.items()},
        "work": [work_row(w) for w in works],
        "blocks": dg.blocks(works),
        "early": text_of_digest(early),
        "early_state": json.dumps(early_state),
        "answer": json.dumps(answered),
        "proposed": proposed,
        "pairs": [[ident, m.handle, head, text] for ident, m, head, text in pairs],
        "checked": json.dumps(checked),
        "verdicts": None
        if read is None
        else {i: {**v, "reason": reasons.get(i)} for i, v in verdicts.items()},
        "new": text_of_digest(new),
        "new_state": json.dumps(new_state),
        "counts": counts,
        "pruned": text_of_digest(cut),
        "pruned_state": json.dumps(cut_state),
    }


def worlds() -> list[dict]:
    refusals = [
        lesson(f"{t}-{x}", t)
        for t in ["ends", "missing", "no-lines", "unfit", "unjudged"]
        for x in "ab"
    ] + [lesson(f"mixed-{x}", "mixed", claim="use tabs") for x in "abcdef"]
    tried = [lesson(f"{t}-{x}", t) for t in ["given-up", "retry", "spent"] for x in "ab"]
    # past the limit of lines one run asks for: a topic is never split
    many = [lesson(f"n{i:02d}", TOPICS[i % len(TOPICS)]) for i in range(90)]
    return [
        world(mixed_lessons()),
        world(stored_lessons(), STORED, checker=kept_checks),
        world(
            tried,
            {"spent": (True, {})},
            headings={"given-up": 2, "retry": 1},
            lines={
                ("retry", "retry-a"): 1,
                ("retry", "retry-b"): 2,
                ("spent", "spent-a"): 2,
                ("spent", "spent-b"): 2,
            },
            answer=lambda works: {"topics": []},
        ),
        world(refusals, answer=refused_answer, checker=refused_checks),
        world(mixed_lessons(), checker=lambda pairs: {"verdicts": {}}),
        world(many, checker=lambda pairs: None),
    ]


ODD_DIGESTS = [
    "",
    "{",
    "[]",
    '"topics"',
    "{}",
    '{"topics": []}',
    '{"topics": {"a": 1, "b": {"heading": 1, "of": "x", "lines": {}}}}',
    '{"topics": {"a": {"heading": "H", "of": 1, "lines": {}}}}',
    '{"topics": {"a": {"heading": "H", "of": "x", "lines": []}}}',
    '{"topics": {"a": {"heading": "H", "of": "x"}}}',
    json.dumps({
        "topics": {
            f"t{i:02d}": {"heading": text, "of": "x", "lines": {}} for i, text in enumerate(TEXTS)
        }
    }),
    json.dumps(
        {
            "topics": {
                "é \U0001f600": {
                    "heading": "H",
                    "of": "",
                    "lines": {
                        **{
                            f"m{i:02d}": {"text": text, "of": "y", "under": "x"}
                            for i, text in enumerate(TEXTS)
                        },
                        "\uffff": {"text": "after the plane", "of": "y", "under": "x"},
                        "\U00010000": {"text": "T", "of": "y", "under": "x"},
                        "n": {"text": "T", "of": "y"},
                        "o": "T",
                    },
                }
            }
        },
        ensure_ascii=False,
    ),
]

BAD_ANSWERS = [None, [], "x", 3, {}, {"topics": None}, {"topics": {}}, {"topic": []}]


def build() -> dict:
    for bad in BAD_ANSWERS:
        try:
            dg.validate(bad, [])
        except dg.DigestFormatError:
            continue
        raise AssertionError(bad)
    probe = [memory(f"c{i}", claim=claim) for i, claim in enumerate(CLAIMS)]
    return {
        "today": TODAY.isoformat(),
        "worlds": worlds(),
        "digests": [
            {"text": t, "written": text_of_digest(read_text_as_digest(t))} for t in ODD_DIGESTS
        ],
        "states": [
            {"file": json.dumps(v), "state": json.dumps(as_numbers(state_of(v)))}
            for v in ODD_STATES
        ],
        "bad_answers": [json.dumps(v) for v in BAD_ANSWERS],
        "heading_problems": [[t, dg.heading_problem(t)] for t in TEXTS],
        "line_problems": [
            {"lesson": shown(m), "found": [[t, dg.line_problem(t, m)] for t in TEXTS]}
            for m in probe
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    # ASCII: a golden with control characters and separators survives any editor and checkout
    text = json.dumps(build(), indent=None, separators=(",", ":")) + "\n"
    if args.check:
        return 0 if OUT.read_text(encoding="utf-8") == text else 1
    OUT.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
