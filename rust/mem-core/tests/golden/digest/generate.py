"""Writes `cases.json`: what the functions of `memory_cli/digest/lessons.py` (and the two answer readers of
`corroborate/digest.py`, `_digest_state` and `_digest_verdicts`) give for seeded random lessons, stored digests,
state files and model answers.

`rust/mem-core/tests/digest_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 python rust/mem-core/tests/golden/digest/generate.py` from the
repository root writes the file; `--check` only compares. Synthetic data only: no store is read.
"""

import argparse
import dataclasses
import datetime
import json
import random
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
RANDOM = random.Random(20261222)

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
# mostly accepted texts, so a ruling often gets as far as the checker
GOOD = ["Use tabs", "Pin it", "Añade el índice", "Tabs may help", "Keep it small"]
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


def random_lessons(count: int, topics: list[str]) -> list[Memory]:
    out = []
    for i in range(count):
        handle = RANDOM.choice(["m", "M", "é-", "z_"]) + f"{RANDOM.randint(0, 99)}-{i}"
        out.append(
            memory(
                handle,
                kind=RANDOM.choice(["lesson", "lesson", "lesson", "decision"]),
                claim=RANDOM.choice(CLAIMS),
                context=RANDOM.choice(CONTEXTS),
                short=RANDOM.choice(SHORTS[:6] * 4 + SHORTS),
                topic=RANDOM.choice([None, *topics, *topics, *topics]),
                load=RANDOM.choice([None, None, None, "index", "no"]),
                weight=RANDOM.choice([None, "light", "strong"]),
                status=RANDOM.choice(["active"] * 12 + ["refuted"]),
                owner_confirmed=RANDOM.choice([TODAY] * 9 + [None]),
            )
        )
    return out


def stored_digest(topics: dict) -> dict:
    """A digest as the step would have left it, part of it gone stale."""
    out = {}
    for topic, lessons in topics.items():
        if RANDOM.random() < 0.4:
            continue
        of = dg.heading_print(lessons) if RANDOM.random() < 0.7 else "0" * 16
        lines = {}
        for m in lessons:
            if RANDOM.random() < 0.5:
                lines[m.handle] = {
                    "text": RANDOM.choice(GOOD),
                    "of": dg.line_print(m) if RANDOM.random() < 0.75 else "1" * 16,
                    "under": of if RANDOM.random() < 0.8 else "2" * 16,
                }
        out[topic] = {"heading": f"About {topic}", "of": of, "lines": lines}
    if RANDOM.random() < 0.4:
        out["gone"] = {"heading": "Gone", "of": "x", "lines": {}}
    return {"topics": out}


def state_value(topics: dict) -> dict:
    tries = {"h:gone@0": 1, "l:gone@0@0": 2}
    for topic, lessons in topics.items():
        if RANDOM.random() < 0.3:
            tries[dg._heading_key(topic, lessons)] = RANDOM.choice([1, 1, 2, 3])
        for m in lessons:
            if RANDOM.random() < 0.3:
                tries[dg._line_key(m, lessons)] = RANDOM.choice([1, 1, 2])
    return {
        "tries": tries,
        "failures": {"count": RANDOM.choice([0, 1, 3]), "fingerprint": RANDOM.choice([None, "f"])},
    }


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


def answered_lines(w) -> list:
    lines = []
    for m in w.lessons:
        if RANDOM.random() < 0.1:
            continue
        entry = {"id": f"g:{m.handle}", "line": RANDOM.choice(GOOD * 8 + TEXTS)}
        if RANDOM.random() < 0.05:
            entry[RANDOM.choice(["id", "line"])] = RANDOM.choice(ODD)
        lines.append(entry)
        if RANDOM.random() < 0.1:
            lines.append({"id": f"g:{m.handle}", "line": "second answer"})
    if RANDOM.random() < 0.15:
        unasked = {"id": w.lessons[0].handle, "line": "no prefix"}
        lines += [RANDOM.choice(ODD), unasked, {"id": "g:none"}]
    return lines


def answered_topic(w) -> list:
    """The items of one topic: none, one, or one and a repeat."""
    if RANDOM.random() < 0.08:
        return []
    item = {
        "topic": w.topic,
        "heading": RANDOM.choice(GOOD * 8 + TEXTS + ODD),
        "lines": answered_lines(w) if RANDOM.random() < 0.93 else RANDOM.choice(ODD),
    }
    if RANDOM.random() < 0.05:
        del item[RANDOM.choice(["heading", "lines"])]
    repeated = RANDOM.random() < 0.1
    return [item, {"topic": w.topic, "heading": "second", "lines": []}] if repeated else [item]


def writer_answer(works: list) -> dict:
    items = [item for w in works for item in answered_topic(w)]
    if RANDOM.random() < 0.3:
        items += [RANDOM.choice(ODD), {"topic": "unasked"}, {"topic": 3}, {"heading": "H"}]
        RANDOM.shuffle(items)
    return {"topics": items}


def checker_answer(pairs: list) -> object:
    rows = []
    for ident, *_ in pairs:
        if RANDOM.random() < 0.1:
            continue
        row = {
            "id": ident,
            "fits": RANDOM.choice([True] * 14 + [False, "true", 1, None]),
            "faithful": RANDOM.choice([True] * 9 + [False, "yes"]),
            "reason": RANDOM.choice(["because", "porque é", 3, None]),
        }
        rows.append(row)
        if RANDOM.random() < 0.1:
            rows.append({"id": ident, "fits": False, "faithful": False})
    if RANDOM.random() < 0.3:
        rows += [RANDOM.choice(ODD), {"id": 3}, {"fits": True}]
    if RANDOM.random() < 0.05:
        return RANDOM.choice([*ODD, {"verdicts": {}}])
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


def asked(count: int, topic_names: list[str]) -> tuple[dict, tuple]:
    """Lessons, a stored digest and a state, with what a run asks for; and the values the ruling starts from."""
    lessons = random_lessons(count, topic_names)
    topics = dg.topics_of(lessons, TODAY)
    digest = stored_digest(topics)
    state_file = state_value(topics)
    state = state_of(state_file)
    works = dg.work(topics, digest, state)
    early, early_state = dg.pruned(digest, state, topics)
    row = {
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
    }
    return row, (topics, works, digest, state)


def ruled(topics: dict, works: list, digest: dict, state: dict) -> dict:
    """The model answers and what comes of them."""
    answer = writer_answer(works)
    proposed = dg.validate(answer, works)
    pairs = dg.pairs(works, proposed)
    checked = checker_answer(pairs)
    read = driver._digest_verdicts(checked)
    verdicts, reasons = read if read is not None else ({}, {})
    new, new_state, counts = dg.decide(works, proposed, verdicts, digest, state)
    cut, cut_state = dg.pruned(new, new_state, topics)
    return {
        "answer": json.dumps(answer),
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


def world(count: int, topic_names: list[str]) -> dict:
    row, start = asked(count, topic_names)
    return {**row, **ruled(*start)}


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
    worlds = [world(RANDOM.randint(2, 14), RANDOM.sample(TOPICS, 2)) for _ in range(120)]
    # past the limit of lines one run asks for
    worlds += [world(90, TOPICS) for _ in range(4)]
    for bad in BAD_ANSWERS:
        try:
            dg.validate(bad, [])
        except dg.DigestFormatError:
            continue
        raise AssertionError(bad)
    probe = [memory(f"c{i}", claim=claim) for i, claim in enumerate(CLAIMS)]
    return {
        "today": TODAY.isoformat(),
        "worlds": worlds,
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
