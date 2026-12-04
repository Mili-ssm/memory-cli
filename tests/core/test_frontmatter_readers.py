"""The seven readers of a note's frontmatter block, run on the same inputs.

Each cell is what the reader returns for the input ("refused" when it raises or finds no block). Nine inputs
cross the line endings, a BOM, the closing fence and the body; the table is the contract the readers share.
"""

import pathlib

import pytest
from memory_cli.commands import common, edit, hooks
from memory_cli.memories import parse
from memory_cli.notes import note
from memory_cli.syntheses import document
from memory_cli.synthesize import run as synthesize_run

HEAD = 'part_of: "x"\nsuperseded_by: y'
META = {"part_of": "x", "superseded_by": "y"}
REFUSED = "refused"


def _make(bom: str, eol: str, close: str, body: str) -> str:
    return bom + "---" + eol + HEAD.replace("\n", eol) + eol + close + body


INPUTS = {
    "lf": _make("", "\n", "---\n", "body\n"),
    "crlf": _make("", "\r\n", "---\r\n", "body\r\n"),
    "bom_lf": _make("﻿", "\n", "---\n", "body\n"),
    "bom_crlf": _make("﻿", "\r\n", "---\r\n", "body\r\n"),
    "no_trailing_newline": _make("", "\n", "---", ""),
    "fence_spaces": _make("", "\n", "---  \n", "body\n"),
    "empty_block": "---\n---\nbody\n",
    "no_frontmatter": "body\n",
    "fence_in_body": _make("", "\n", "---\n", "body\n---\nmore\n"),
}


def _note(text: str):
    meta, body, line = note.split_frontmatter(text)
    return meta, body, line


def _memory(text: str):
    return parse._split(text)


def _synthesis(text: str):
    m = document._FRONTMATTER.match(text)
    return (m.group(1), text[m.end() :]) if m else None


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


EDITED = '---\nsuperseded_by: y\npart_of: "P"\npart_of_hash: "H"\n---\n'
SET = '---\npart_of: "x"\nsuperseded_by: y\nk: 1\n---\n'

# reader -> input name -> outcome today; inputs not listed are refused
TODAY = {
    _note: {
        "lf": (META, "body\n", 5),
        "crlf": (META, "body\n", 5),
        "bom_lf": (META, "body\n", 5),
        "bom_crlf": (META, "body\n", 5),
        "no_trailing_newline": (META, "", 5),
        "empty_block": (None, "body\n", 3),
        "fence_in_body": (META, "body\n---\nmore\n", 5),
    },
    _memory: {
        "lf": (META, "body\n"),
        "crlf": (META, "body\r\n"),
        "no_trailing_newline": (META, ""),
        "fence_spaces": (META, "body\n"),
        "fence_in_body": (META, "body\n---\nmore\n"),
    },
    _synthesis: {
        "lf": (HEAD, "body\n"),
        "crlf": (HEAD.replace("\n", "\r\n"), "body\r\n"),
        "bom_lf": None,
        "bom_crlf": None,
        "no_trailing_newline": (HEAD, ""),
        "fence_spaces": (HEAD, "body\n"),
        "empty_block": None,
        "no_frontmatter": None,
        "fence_in_body": (HEAD, "body\n---\nmore\n"),
    },
    _edit_part_of: {
        "lf": EDITED + "body\n",
        "crlf": EDITED + "body\r\n",  # head rewritten with LF, body keeps CRLF
        "no_trailing_newline": EDITED,
        "fence_spaces": EDITED + "body\n",
        "fence_in_body": EDITED + "body\n---\nmore\n",
    },
    _set_field: {
        "lf": SET + "body\n",
        "no_trailing_newline": SET,
        "fence_spaces": SET + "body\n",
        "fence_in_body": SET + "body\n---\nmore\n",
    },
    hooks._is_superseded_file: dict.fromkeys(
        ("lf", "crlf", "no_trailing_newline", "fence_spaces", "fence_in_body"), True
    )
    | dict.fromkeys(("bom_lf", "bom_crlf", "empty_block", "no_frontmatter"), False),
    synthesize_run.part_of: {"lf": "x", "crlf": "x", "fence_in_body": "x"}
    | dict.fromkeys((
        "bom_lf",
        "bom_crlf",
        "no_trailing_newline",
        "fence_spaces",
        "empty_block",
        "no_frontmatter",
    )),
}
# a reader whose "refused" is a return value, not an exception
RETURNS_NONE = {_synthesis, synthesize_run.part_of}


@pytest.mark.parametrize("reader", TODAY, ids=lambda r: r.__name__)
@pytest.mark.parametrize("name", INPUTS)
def test_reader_outcome_per_input(reader, name, tmp_path):
    expected = TODAY[reader].get(name, None if reader in RETURNS_NONE else REFUSED)
    assert _outcome(reader, INPUTS[name], tmp_path) == expected
