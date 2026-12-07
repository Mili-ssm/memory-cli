"""Differential test of the secret and forbidden-term scans (Task 12f1 of the Rust port plan).

The hidden `mem __scan` entry runs `mem_core::memories::scan` over cases; the same cases go through the real
`memory_cli.memories.terms` (`secret_in`, `term_hits`, `_fold`) in this process. Both must agree on every case, or
Rust must say `uncertain`, which the caller of a scan answers by deferring to Python. The sweeps put every Unicode
code point into the character classes of the patterns, and the fold is compared for every code point.

Uncertain is allowed only where the Unicode tables of the two sides can differ (a text that is not UTF-8, a character
added to Unicode in Python 3.13 to 3.15), and never on ASCII and Latin-1 prose (`test_realistic_text_is_never_uncertain`).
Skipped when the Rust binary cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import os
import re
from typing import TYPE_CHECKING, Any

import pytest
from parity import scan_corpus as corpus
from parity import scan_seam as seam
from support.privileges import running_as_root

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

KINDS = (None, "rule", "note")
# Added to Unicode after 3.12 with a fold that differs from the tables of the Rust build: Rust may say uncertain.
EXOTIC = ("\U0001e6e3", "\U00016ea0")
MAX_UNCERTAIN_CODE_POINTS = 400


@pytest.fixture(scope="module")
def binary(mem_binary: Path) -> Path:
    return mem_binary


def run(binary: Path, cases: list[dict[str, Any]]) -> tuple[int, list[dict[str, Any]]]:
    equal, uncertain = seam.compare(cases, seam.ask_rust(binary, cases))
    print(f"scan differential: {len(cases)} cases, {equal} equal, {len(uncertain)} uncertain")
    return equal, uncertain


def secret_cases() -> list[dict[str, Any]]:
    texts = [
        *corpus.SECRET_TEXTS,
        *corpus.keyword_variants(),
        *corpus.random_secret_texts(4000),
    ]
    return [
        *({"op": "secret", "texts": [t]} for t in texts),
        *({"op": "secret", "texts": t} for t in corpus.SECRET_TEXT_SETS),
    ]


def test_secret_scan_matches_python(binary):
    cases = secret_cases()
    equal, uncertain = run(binary, cases)
    assert uncertain == []
    assert equal == len(cases)


def test_a_text_that_is_not_utf8_is_uncertain(binary):
    cases = [
        {"op": "secret", "texts": ["token=\udc80abcdefgh1"]},
        {"op": "secret", "texts": ["fine", "\ud800"]},
        {"op": "terms", "texts": ["\udcff"], "kind": None, "config_home": "/nonexistent"},
        {"op": "fold", "texts": ["a\udc80"]},
    ]
    _, uncertain = run(binary, cases)
    assert uncertain == cases


@pytest.mark.parametrize("name", sorted(corpus.SWEEPS))
def test_every_code_point_in_a_pattern_class_is_read_as_python_reads_it(binary, name):
    before, after = corpus.SWEEPS[name]
    case = {"op": "secret-sweep", "first": 0, "last": 0x10FFFF, "before": before, "after": after}
    (answer,) = seam.ask_rust(binary, [case])
    assert answer == seam.python_answer(case)


def test_ignorecase_folds_only_the_known_characters_onto_the_keyword_letters():
    """The Rust classes spell `(?i)` out: Python may fold nothing else onto a letter of a keyword or a placeholder."""
    every = "".join(chr(n) for n in range(0x110000) if n not in seam.SURROGATES)
    letters = set("".join((*corpus.KEYWORDS, *corpus.PLACEHOLDERS))) - {"_", "-"}
    for letter in sorted(letters):
        found = {m.group() for m in re.finditer(f"(?i){letter}", every)} - {letter, letter.upper()}
        assert found == set(corpus.EXTRA_CASES.get(letter, "")), letter


def test_fold_of_every_code_point_matches_python_or_is_uncertain(binary):
    (answer,) = seam.ask_rust(binary, [{"op": "fold-range", "first": 0, "last": 0x10FFFF}])
    rust: dict[int, str | None] = dict(answer["folds"])
    python = dict(seam.folds(0, 0x10FFFF))
    uncertain = {n for n, folded in rust.items() if folded is None}
    for n in (rust.keys() | python.keys()) - uncertain:
        assert rust.get(n, chr(n)) == python.get(n, chr(n)), hex(n)
    print(
        f"fold sweep: {len(rust.keys() | python.keys())} folding code points, {len(uncertain)} uncertain"
    )
    assert 0 < len(uncertain) <= MAX_UNCERTAIN_CODE_POINTS


def fold_cases() -> list[dict[str, Any]]:
    words = [*corpus.TERM_TEXTS, *corpus.random_fold_words(3000)]
    return [{"op": "fold", "texts": [w]} for w in words]


def test_fold_of_texts_matches_python(binary):
    _, uncertain = run(binary, fold_cases())
    assert all(any(e in c["texts"][0] for e in EXOTIC) for c in uncertain)


@pytest.fixture(scope="module")
def homes(tmp_path_factory) -> dict[str, str]:
    """Name -> a config home whose `agent-memory/forbidden-terms` is the named file."""
    root = tmp_path_factory.mktemp("scan")
    found = {}

    def home(name: str) -> Path:
        path = root / name
        (path / "agent-memory").mkdir(parents=True)
        found[name] = str(path)
        return path / "agent-memory" / "forbidden-terms"

    for name, content in corpus.TERM_FILES.items():
        home(name).write_bytes(content)
    home("directory").mkdir()
    (root / "missing").mkdir()
    found["missing"] = str(root / "missing")
    found["no-home"] = str(root / "no-such-folder")
    for i, content in enumerate(corpus.random_term_lists(60, 12)):
        home(f"random-{i}").write_bytes(content)
    # Windows ignores mode 0 and root ignores modes: only elsewhere is the file really unreadable.
    if os.name != "nt" and not running_as_root():
        home("no-access").write_bytes(b"secret project\n")
        (root / "no-access" / "agent-memory" / "forbidden-terms").chmod(0)
    return found


def term_case(home: str, name: str, texts: list[str], kind: str | None) -> dict[str, Any]:
    return {"op": "terms", "texts": texts, "kind": kind, "config_home": home, "file": name}


def exotic(case: dict[str, Any]) -> bool:
    return case["file"] == "unassigned" or any(e in t for t in case["texts"] for e in EXOTIC)


def test_term_files_against_texts_match_python(binary, homes):
    fixed = [name for name in homes if not name.startswith("random-")]
    sets = [["acme", "corp"], ["secret", "project"], ["cafe", "\u0301"], ["a\u00a0", "b"], []]
    cases = [
        term_case(homes[name], name, texts, kind)
        for name in fixed
        for kind in KINDS
        for texts in [*([t] for t in corpus.TERM_TEXTS), *sets]
    ]
    equal, uncertain = run(binary, cases)
    assert all(exotic(c) for c in uncertain)
    # Most cases must be answered natively; the exotic share (the unassigned code point) is about 5 %.
    assert len(uncertain) < len(cases) * 0.1, (equal, len(uncertain))


def test_random_term_lists_against_random_texts_match_python(binary, homes):
    texts = corpus.random_fold_words(40)
    lists = [name for name in homes if name.startswith("random-")]
    cases = [
        term_case(homes[name], name, [text, texts[(i * 7) % 40]], kind)
        for name in lists
        for i, text in enumerate(texts)
        for kind in KINDS[:2]
    ]
    equal, uncertain = run(binary, cases)
    assert uncertain == []
    assert equal == len(cases)


def test_a_list_python_cannot_read_is_unreadable_never_clean(binary, homes):
    unreadable = [
        "invalid-utf8",
        "overlong",
        "surrogate",
        "truncated",
        "latin1",
        "utf16",
        "directory",
    ]
    unreadable += ["no-access"] if "no-access" in homes else []
    cases = [term_case(homes[name], name, ["secret project", "acme"], None) for name in unreadable]
    answers = seam.ask_rust(binary, cases)
    assert answers == [{"error": "unreadable"}] * len(cases)
    assert [seam.python_answer(c) for c in cases] == answers


def test_no_list_means_no_hits(binary, homes):
    cases = [
        term_case(homes[name], name, ["secret project"], None) for name in ("missing", "no-home")
    ]
    assert seam.ask_rust(binary, cases) == [{"hits": []}] * 2


def test_realistic_text_is_never_uncertain(binary, homes):
    cases = [
        *corpus.realistic_cases(),
        *(
            term_case(homes[name], name, corpus.REALISTIC_TEXTS, kind)
            for name in ("plain", "soft", "bom", "crlf", "unicode", "nfd")
            for kind in KINDS
        ),
    ]
    equal, uncertain = run(binary, cases)
    assert uncertain == []
    assert equal == len(cases)
