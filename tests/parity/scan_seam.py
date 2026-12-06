"""The Python side and the Rust seam of the scan differential test (`test_scan.py`).

`python_answer` gives what the real functions of `memory_cli.memories.terms` answer for a case, in the shape the hidden
`mem __scan` prints; `ask_rust` runs a batch of cases through the binary. A text goes over the wire as the hex of its
UTF-8 bytes (`surrogatepass`), so a lone surrogate, which the real command line can carry, reaches Rust.
"""

from __future__ import annotations

import json
import subprocess
from typing import TYPE_CHECKING, Any

from memory_cli.memories import terms

if TYPE_CHECKING:
    from collections.abc import Iterable, Sequence
    from pathlib import Path

SURROGATES = range(0xD800, 0xE000)
UNCERTAIN = "uncertain"


def hexed(text: str) -> str:
    return text.encode("utf-8", "surrogatepass").hex()


def wire(case: dict[str, Any]) -> dict[str, Any]:
    """The case as `__scan` reads it."""
    sent = {k: v for k, v in case.items() if k not in {"texts", "before", "after"}}
    sent.update({key: hexed(case[key]) for key in ("before", "after") if key in case})
    if "texts" in case:
        sent["texts"] = [hexed(t) for t in case["texts"]]
    return sent


def ask_rust(binary: Path, cases: Sequence[dict[str, Any]]) -> list[dict[str, Any]]:
    done = subprocess.run(
        [str(binary), "__scan"],
        input=json.dumps({"cases": [wire(c) for c in cases]}).encode(),
        capture_output=True,
        check=False,
        timeout=600,
    )
    assert done.returncode == 0, done.stderr.decode()
    answers = json.loads(done.stdout)
    assert len(answers) == len(cases)
    return answers


def runs(first: int, last: int, answer_of) -> list[list[Any]]:
    """`[first, last, answer]` runs of the code points of the range with the same answer, surrogates left out."""
    found: list[list[Any]] = []
    for n in range(first, last + 1):
        if n in SURROGATES:
            continue
        answer = answer_of(chr(n))
        if found and found[-1][2] == answer and found[-1][1] + 1 == n:
            found[-1][1] = n
        else:
            found.append([n, n, answer])
    return found


def terms_answer(case: dict[str, Any]) -> dict[str, Any]:
    env = {"XDG_CONFIG_HOME": case["config_home"]}
    try:
        hits = terms.term_hits(case["texts"], env, case.get("kind"))
    except terms.ForbiddenListError:
        return {"error": "unreadable"}
    return {
        "hits": [{"line": t.line, "text": t.text, "soft": t.soft, "kind": t.kind} for t in hits]
    }


def python_answer(case: dict[str, Any]) -> dict[str, Any]:
    op = case["op"]
    if op == "secret":
        return {"secret": terms.secret_in(case["texts"])}
    if op == "terms":
        return terms_answer(case)
    if op == "fold":
        return {"fold": terms._fold(case["texts"][0])}
    if op == "fold-range":
        return {"folds": folds(case["first"], case["last"])}
    assert op == "secret-sweep", op
    before, after = case["before"], case["after"]
    return {
        "runs": runs(case["first"], case["last"], lambda c: terms.secret_in([before + c + after]))
    }


def folds(first: int, last: int) -> list[tuple[int, str]]:
    """`(code point, fold)` for every code point of the range whose fold is not itself."""
    every = (chr(n) for n in range(first, last + 1) if n not in SURROGATES)
    return [(ord(c), folded) for c in every if (folded := terms._fold(c)) != c]


def has_surrogate(case: dict[str, Any]) -> bool:
    return any(0xD800 <= ord(c) < 0xE000 for t in case.get("texts", ()) for c in t)


def compare(
    cases: Sequence[dict[str, Any]], answers: Iterable[dict[str, Any]]
) -> tuple[int, list[dict[str, Any]]]:
    """Check each Rust answer against Python's: equal, or `uncertain` (never for a text Python reads as clean while
    Rust says clean wrongly: that is a difference). Returns the count of equal answers and the uncertain cases."""
    equal, uncertain = 0, []
    for case, answer in zip(cases, answers, strict=True):
        if has_surrogate(case):
            assert answer == {UNCERTAIN: "a text is not valid UTF-8"}, case
            uncertain.append(case)
        elif UNCERTAIN in answer:
            uncertain.append(case)
        else:
            assert answer == python_answer(case), case
            equal += 1
    return equal, uncertain
