"""The argv corpus behind the Rust `cli::canonical` rewrite, checked against argparse itself.

`rust/mem/src/cli/canonical.rs` asserts the rewrite of each row's original line; this test asserts the invariant the
rewrite rests on: argparse reads the canonical line exactly as it reads the original (same namespace, or the same
refusal with the same exit code and messages). One spelling differs on purpose: a value written after `=` that starts
with a dash goes after its option, where the Rust parsers take it (argparse would read an option there).
"""

import contextlib
import io
from pathlib import Path

import pytest
from memory_cli import mem

CORPUS = Path(__file__).with_name("cli_canonical_corpus.tsv")
ROWS = [
    tuple(line.split("\t"))
    for line in CORPUS.read_text(encoding="utf-8").splitlines()
    if line and not line.startswith("#")
]


def argv(column: str) -> list[str]:
    """A corpus column as words: space separated, `''` standing for an empty word."""
    return ["" if word == "''" else word for word in column.split()]


def outcome(words: list[str]) -> tuple[str, str]:
    """What argparse makes of `words`: the namespace, or the exit code with what it printed."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            parsed = vars(mem.build_parser().parse_args(words))
        except SystemExit as stop:
            return f"exit {stop.code}", out.getvalue() + err.getvalue()
    return "parsed", repr(sorted(parsed.items(), key=lambda item: item[0]))


def as_argparse_takes(original: list[str], canonical: list[str]) -> list[str]:
    """`canonical` with each dash-led value that `original` wrote after `=` joined back to its option."""
    out: list[str] = []
    for word in canonical:
        if out and word.startswith("-") and f"{out[-1]}={word}" in original:
            out[-1] = f"{out[-1]}={word}"
        else:
            out.append(word)
    return out


@pytest.mark.parametrize(("original", "canonical"), ROWS, ids=[row[0] for row in ROWS])
def test_argparse_reads_the_canonical_line_as_the_original(original: str, canonical: str) -> None:
    words = argv(original)
    assert outcome(as_argparse_takes(words, argv(canonical))) == outcome(words)
