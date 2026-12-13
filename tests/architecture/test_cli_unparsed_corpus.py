"""The argv corpus behind the Rust `cli::unparsed` verdicts, checked against argparse itself.

`rust/mem/src/cli/unparsed.rs` asserts the classifier's verdict for each row; this test asserts the fact the verdict
rests on: a `byte-exact` row ends argparse in `SystemExit` (code 2, or 0 for a help request) with the error its
reason names, an `unported` row parses.
"""

import argparse
import contextlib
import io
import re
from pathlib import Path

import pytest
from memory_cli import mem

CORPUS = Path(__file__).with_name("cli_unparsed_corpus.tsv")
ROWS = [
    tuple(line.split("\t"))
    for line in CORPUS.read_text(encoding="utf-8").splitlines()
    if line and not line.startswith("#")
]


def words_of(argv: str) -> list[str]:
    r"""The argv words of a row: space separated, `\s` standing for a space inside a word."""
    return [word.replace("\\s", " ") for word in argv.split()]


# The error message argparse prints for each reason (a help request prints none): argparse reports an immediate
# error (a missing value, an invalid choice) where it reads it, then what is missing, then what it could not place.
MESSAGES = {
    "no_value": r"expected",
    "bad_choice": r"invalid choice",
    "bad_value": r"invalid .* value|must be",
    "ambiguous": r"ambiguous option",
    "conflict": r"not allowed with",
    # a missing option is named with its dashes, a missing positional without; an unknown option starts with a dash,
    # but so can a stray word (`-5`, `-- y`), so `stray` cannot be told from the message alone
    "no_required": r"arguments are required: (?:.*, )?-",
    "few_words": r"arguments are required: (?!-)(?!.*, -)",
    "stray": r"unrecognized arguments",
    "refused": r"unrecognized arguments: -|ignored explicit argument",
}


def run(words: list[str]) -> tuple[int | None, str]:
    """argparse's exit code for `words` (`None` when it parses them) and what it printed."""
    err = io.StringIO()
    with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
        try:
            mem.build_parser().parse_args(words)
        except SystemExit as stop:
            return int(stop.code or 0), err.getvalue()
    return None, err.getvalue()


def exit_code(words: list[str]) -> int | None:
    """argparse's exit code for `words`, `None` when it parses them."""
    return run(words)[0]


@pytest.mark.parametrize(
    ("path", "argv", "kind", "reason"), ROWS, ids=[" ".join(r[:2]) for r in ROWS]
)
def test_argparse_does_what_the_corpus_row_says(
    path: str, argv: str, kind: str, reason: str
) -> None:
    code, message = run(path.split() + words_of(argv))
    if kind == "unported":
        assert code is None
        return
    assert code == (0 if reason == "help" else 2)
    if reason != "help":
        assert re.search(MESSAGES[reason], message), message.strip().splitlines()[-1]


def test_a_stray_word_is_refused_where_the_table_says_no_positionals() -> None:
    """A command the table gives `max_positionals: Some(0)` refuses any word (the classifier calls it byte-exact);
    the table's other bounds are checked by the `show`, `topics` and `merge-file` rows of the corpus."""
    leaves = [(path, parser) for path, parser in _leaves([], mem.build_parser()) if path]
    assert len(leaves) > 30
    for path, parser in leaves:
        takes_one = any(
            not action.option_strings
            for action in parser._actions  # pyright: ignore[reportPrivateUsage]
        )
        if not takes_one:
            assert exit_code([*path, "stray-word"]) == 2, path


def _leaves(
    path: list[str], parser: argparse.ArgumentParser
) -> list[tuple[list[str], argparse.ArgumentParser]]:
    children = [
        (name, child)
        for action in parser._actions  # pyright: ignore[reportPrivateUsage]
        if isinstance(action, argparse._SubParsersAction)  # pyright: ignore[reportPrivateUsage]
        for name, child in action.choices.items()  # pyright: ignore[reportUnknownVariableType, reportUnknownMemberType]
    ]
    if not children:
        return [(path, parser)]
    return [leaf for name, child in children for leaf in _leaves([*path, str(name)], child)]
