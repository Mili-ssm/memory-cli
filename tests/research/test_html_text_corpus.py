"""`html_to_text` over the corpus in `tests/fixtures/html_text`: the Python half of the differential test.

Each `<name>.html` has the text Python 3.12 gives it in `<name>.txt`. This test makes Python itself equal to that
text (so the files cannot drift), and `rust/mem-core/tests/html_text_corpus.rs` makes the Rust port equal to it. The
manifest lists the pages another Python converts differently (the owner's 2026-12-16 ruling: 3.12 is the reference, the
known differences are written down) and the pages whose charset Rust does not decode.

Python's `html.parser` changes between patch releases too (security backports: CI's 3.12.10 and 3.12.16 both differ from
3.12.12 on several pages), so the page comparison runs only on the reference patch release; the Rust test pins the texts
on every platform. Rewrite the expected texts after changing the corpus:
`UPDATE_HTML_TEXT=1 uv run --python 3.12.12 pytest <this file>`.
"""

import json
import os
import sys
from pathlib import Path

import pytest
from memory_cli.commands.sources import html_to_text
from support.paths import ENGINE

CORPUS = ENGINE / "tests" / "fixtures" / "html_text"
REFERENCE = (3, 12, 12)
MANIFEST = json.loads((CORPUS / "manifest.json").read_text(encoding="utf-8"))
PAGES = sorted(CORPUS.glob("*.html"))
MIN_PAGES = 40


def _name(page: Path) -> str:
    return page.stem


def test_the_corpus_has_enough_pages_and_the_manifest_names_real_ones() -> None:
    assert len(PAGES) >= MIN_PAGES
    names = {_name(page) for page in PAGES}
    listed = set(MANIFEST["differs_on_newer_python"]) | set(MANIFEST["unsupported_in_rust"])
    assert listed <= names
    assert {p.stem for p in CORPUS.glob("*.txt")} == names


@pytest.mark.parametrize("page", PAGES, ids=_name)
def test_python_converts_each_page_to_its_expected_text(page: Path) -> None:
    got = html_to_text(page.read_bytes())
    expected = page.with_suffix(".txt")
    if os.environ.get("UPDATE_HTML_TEXT"):
        assert sys.version_info[:3] == REFERENCE, "the expected texts are written by Python 3.12.12"
        expected.write_bytes(got.encode("utf-8"))
    if sys.version_info[:3] != REFERENCE:
        pytest.skip(
            "html.parser differs between patch releases; the expected texts are Python 3.12.12's"
        )
    assert got == expected.read_bytes().decode("utf-8")
