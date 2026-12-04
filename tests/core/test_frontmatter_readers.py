"""The seven readers of a note's frontmatter block, run on the same inputs (one grammar, `core.frontmatter`).

Each reader accepts LF or CRLF endings, a BOM, trailing spaces after the closing fence and a closing fence with
no newline after it. A writer that edits one field keeps the BOM, the line endings and the closing fence.
"""

import pathlib
from typing import NamedTuple

import pytest
from memory_cli.commands import common, edit, hooks
from memory_cli.core import frontmatter
from memory_cli.memories import parse
from memory_cli.notes import note
from memory_cli.syntheses import document
from memory_cli.synthesize import run as synthesize_run

HEAD = 'part_of: "x"\nsuperseded_by: y'
META = {"part_of": "x", "superseded_by": "y"}
REFUSED = "refused"
BOM = "﻿"


class Case(NamedTuple):
    bom: str
    eol: str
    close: str
    body: str

    def text(self, head: str = HEAD) -> str:
        return f"{self.bom}---{self.eol}{head.replace(chr(10), self.eol)}{self.eol}{self.close}{self.body}"


VALID = {
    "lf": Case("", "\n", "---\n", "body\n"),
    "crlf": Case("", "\r\n", "---\r\n", "body\r\n"),
    "bom_lf": Case(BOM, "\n", "---\n", "body\n"),
    "bom_crlf": Case(BOM, "\r\n", "---\r\n", "body\r\n"),
    "no_trailing_newline": Case("", "\n", "---", ""),
    "fence_spaces": Case("", "\n", "---  \n", "body\n"),
    "fence_in_body": Case("", "\n", "---\n", "body\n---\nmore\n"),
}
INPUTS = {
    **{name: case.text() for name, case in VALID.items()},
    "empty_block": "---\n---\nbody\n",
    "no_frontmatter": "body\n",
}


def _note(text: str):
    return note.split_frontmatter(text)


def _memory(text: str):
    return parse._split(text)


def _synthesis(text: str):
    return document._meta_of(text)


def _edit_part_of(text: str):
    return edit._set_part_of(text, "P", "H")


def _set_field(text: str):
    return common._set_field(text, "k", 1)


def _on_file(reader, text: str, tmp_path: pathlib.Path):
    path = tmp_path / "n.md"
    path.write_bytes(text.encode())
    return reader(path)


def _outcome(reader, text: str, tmp_path: pathlib.Path):
    try:
        if reader in {hooks._is_superseded_file, synthesize_run.part_of}:
            return _on_file(reader, text, tmp_path)
        return reader(text)
    except (ValueError, note.FrontmatterError):
        return REFUSED


PART_OF_LINES = 'superseded_by: y\npart_of: "P"\npart_of_hash: "H"'
SET_LINES = HEAD + "\nk: 1"


def _note_special(name: str):
    return (None, "body\n", 3) if name == "empty_block" else REFUSED


def _edit_special(lines: str):
    # an empty block takes the new lines; a text with no block is refused
    return lambda name: f"---\n{lines}\n---\nbody\n" if name == "empty_block" else REFUSED


def _refused(_name: str):
    return REFUSED


# reader -> (outcome for a valid block, outcome for the empty block and the text with no block)
EXPECTED = {
    _note: (
        lambda c: (META, c.body.replace("\r\n", "\n"), 5),
        _note_special,
    ),  # `note` reads LF text
    _memory: (lambda c: (META, c.body), _refused),
    _synthesis: (lambda _c: META, _refused),
    _edit_part_of: (
        lambda c: c.text(PART_OF_LINES),
        _edit_special('part_of: "P"\npart_of_hash: "H"'),
    ),
    _set_field: (lambda c: c.text(SET_LINES), _edit_special("k: 1")),
    hooks._is_superseded_file: (lambda _c: True, lambda _n: False),
    synthesize_run.part_of: (lambda _c: "x", lambda _n: None),
}


def _expected(reader, name: str):
    valid, special = EXPECTED[reader]
    return valid(VALID[name]) if name in VALID else special(name)


@pytest.mark.parametrize("reader", EXPECTED, ids=lambda r: r.__name__)
@pytest.mark.parametrize("name", INPUTS)
def test_reader_outcome_per_input(reader, name, tmp_path):
    assert _outcome(reader, INPUTS[name], tmp_path) == _expected(reader, name)


@pytest.mark.parametrize("name", VALID)
def test_editing_one_field_keeps_every_other_byte(name):
    """`_set_field` on a CRLF, BOM or no-newline file changes the one field and nothing else."""
    case = VALID[name]
    assert common._set_field(case.text(), "k", 1) == case.text(SET_LINES)
    assert common._set_field(case.text(), "part_of", None) == case.text("superseded_by: y")


def test_hooks_reads_a_closing_fence_cut_off_by_the_size_limit(tmp_path):
    """The hook reads the first 16 KB, so its closing `---` may be the last characters read."""
    path = tmp_path / "n.md"
    path.write_text("---\nsuperseded_by: y\n---junk", encoding="utf-8")
    assert hooks._is_superseded_file(path) is True


@pytest.mark.parametrize("name", VALID)
def test_join_of_a_split_is_the_same_text(name):
    text = INPUTS[name]
    parts = frontmatter.split(text)
    assert parts is not None
    assert frontmatter.join(parts.head, parts.body, parts) == text
    assert text[: parts.end] + parts.body == text
