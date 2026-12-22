"""Writes `cases.json`: what the Python functions of `memory_cli/entry/split_auto.py` give for a corpus of hostile inputs.

`rust/mem-core/tests/split_auto_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 --with pyyaml python rust/mem-core/tests/golden/split_auto/generate.py`
from the repository root writes the file; `--check` only compares.
"""

import argparse
import json
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace
from typing import Any

REPO = Path(__file__).resolve().parents[5]
sys.path.insert(0, str(REPO))

from memory_cli.core import mem_child
from memory_cli.entry import split_auto

OUT = Path(__file__).with_name("cases.json")
GROUP = "ab" * 16

CASES = [
    {"part": "p", "topic": "t", "parent_text": "a", "child_heading": "h", "child_text": "c"},
    {
        "topic": "caf\u00e9",
        "part": "s:x#y",
        "expected": {"b": [1, None, True], "a": 'q"\\\n\t\u2028\u65e5'},
    },
    {"child_text": "\x00\x1f\x7f\U0001f600", "destination": "d", "expected": []},
]
ANSWERS = [
    '{"digest": "d", "verdict": "approve"}',
    '```json\n{"digest": "d", "verdict": "abstain"}\n```',
    '  ```\n{"verdict": "v", "digest": "\u00e9"}\n```  ',
    '```{"digest": "d", "verdict": "v"}```',
    '{"digest": "d", "verdict": "v", "digest": "e"}',
    '{"digest": "d"}',
    '{"digest": "d", "verdict": 1}',
    '{"digest": "d", "verdict": "a", "x": "y"}',
    "[]",
    "prose",
    "",
]
LISTINGS = [
    "x\nsynthesis split candidates\n  s:p#a topic 3 notes\n  s:q topic2 12 notes\nother\n  s:z t 1 notes\n",
    "synthesis split candidates\ns:a b 1 notes\n",
    "  synthesis split candidates  \r\n\ts:a b 1 notes\r\n  s:c d x notes\r\n",
    "synthesis split candidates\n  s:a b 1 notes extra\n",
    "  s:a b 1 notes\n",
    "",
]
INTENTS = [
    None,
    json.dumps({"group": GROUP, "part": "p", "topic": "t", "digest": "d"}),
    json.dumps({"group": GROUP, "part": "\u00e9", "topic": "t", "digest": "d", "more": 1}),
    json.dumps({"group": GROUP.upper(), "part": "p", "topic": "t", "digest": "d"}),
    json.dumps({"group": GROUP[:-1], "part": "p", "topic": "t", "digest": "d"}),
    json.dumps({"group": GROUP, "part": 1, "topic": "t", "digest": "d"}),
    json.dumps({"group": GROUP, "part": "p", "topic": "t"}),
    "[]",
    "{not json",
    "",
]
RECEIPTS = [
    None,
    '{"state": "applied"}',
    '{"state": "undone", "x": 1}',
    '{"state": "half"}',
    "{}",
    "[]",
    "nope",
]
DECLINED = [
    None,
    "[]",
    json.dumps([{"part": "p"}, 1, "x", None, {"topic": "\u00e9"}]),
    '{"part": "p"}',
    "broken",
]
STATUS = [
    '{"pending": true}',
    '{"pending": false}',
    '{"pending": []}',
    '{"pending": ["g"]}',
    "{}",
    "[]",
    "nope",
]
CLAIMS = [
    "claim: A claim.",
    "claim: 'caf\u00e9: x'",
    "claim: 7",
    "claim: 1.5",
    "claim: true",
    "claim: [a, b]",
    "claim: {a: 1}",
    "claim: 2026-01-02",
    "claim:",
    "claim: ''",
    "topics: [x]",
]
BASE = {"part": "s:a#b", "topic": "t", "expected": {"x": "1", "y": "2"}}
INFOS = [
    json.dumps({"proposal": {**BASE, "more": 1}}),
    json.dumps({"proposal": {"topic": "t", "part": "s:a#b", "expected": {"y": "2", "x": "1"}}}),
    json.dumps({"proposal": {"part": "s:a#b", "topic": "t"}}),
    "{}",
]


def stub(**fields) -> Any:
    """A stand-in for the part of `Run` or of a finished `mem` call that the function under test reads."""
    return SimpleNamespace(**fields)


def in_folder(text, name, run):
    """`run(path)` on a file of `text` (no file for None) in a fresh folder."""
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / name
        if text is not None:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")
        return run(path)


def listed(stdout):
    original = mem_child.mem
    mem_child.mem = lambda *_a, **_kw: stub(returncode=0, stdout=stdout, stderr="")
    try:
        return split_auto.candidate_lines(stub(store=None, env={}))
    finally:
        mem_child.mem = original


def intent(path):
    if not path.exists():
        return "missing"  # `run_locked` asks only when the file exists
    found = split_auto.read_intent(stub(intent=path, fail=lambda _text: None))
    return (
        "malformed" if found is None else [found[k] for k in ("group", "part", "topic", "digest")]
    )


def receipt(path):
    try:
        return split_auto.receipt_state(stub(store=path.parents[1]), GROUP) or "none"
    except ValueError:
        return "error"


def pending(stdout):
    recovered = []

    def mem(command, *_):
        recovered.append(command == "--recover")
        return stub(returncode=0, stdout=stdout, stderr="")

    with tempfile.TemporaryDirectory() as tmp:
        try:
            split_auto.settled_state(stub(mem=mem, store=Path(tmp)), GROUP)
        except (ValueError, AttributeError):
            return "error"
    return any(recovered)


def claim(line):
    def read(path):
        run = stub(store=path.parent)
        return split_auto.moved_notes(run, {"moves": [path.name]})[0]["claim"]

    found = in_folder(f"---\n{line}\n---\n\nNote.\n", "n.md", read)
    return "" if line == "claim:" else found  # deliberate: Rust gives "" where Python prints "None"


def key(info):
    try:
        return split_auto.Run.decline_key(json.loads(info))
    except KeyError:
        return "error"


def cases():
    declined = lambda p: split_auto.Run.declined(stub(declined_file=p))
    return {
        "digest": [[json.dumps(c), split_auto.digest_of(c)] for c in CASES],
        "undo": [GROUP, split_auto.undo_command(GROUP)],
        "editor": [[a, split_auto.json_object(a, split_auto.EDITOR_KEYS)] for a in ANSWERS],
        "checker": [[a, split_auto.json_object(a, split_auto.CHECKER_KEYS)] for a in ANSWERS],
        "candidates": [[s, listed(s)] for s in LISTINGS],
        "intent": [[t, in_folder(t, split_auto.INTENT, intent)] for t in INTENTS],
        "receipt": [[t, in_folder(t, f".split-history/{GROUP}.json", receipt)] for t in RECEIPTS],
        "declined": [[t, in_folder(t, split_auto.DECLINED, declined)] for t in DECLINED],
        "pending": [[s, pending(s)] for s in STATUS],
        "claim": [[line, claim(line)] for line in CLAIMS],
        "key": [[i, key(i)] for i in INFOS],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="only compare with the file")
    args = parser.parse_args()
    text = json.dumps(cases(), indent=1) + "\n"
    if args.check:
        return 0 if OUT.read_text(encoding="utf-8") == text else 1
    OUT.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
