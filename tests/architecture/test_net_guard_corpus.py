"""`net_guard_corpus.json` still says what Python says (the Rust address guard tests read it).

The corpus holds Python's verdicts on addresses, URLs and redirect joins for CPython 3.12 and for the interpreter that
generated it; this test recomputes the column of the running interpreter. Regenerate with
`python tests/architecture/net_guard_corpus_gen.py write` after an intended change.
"""

from __future__ import annotations

import importlib.util
import ipaddress
import json
import sys
from pathlib import Path

import pytest

HERE = Path(__file__).parent


def _generator(monkeypatch: pytest.MonkeyPatch):
    spec = importlib.util.spec_from_file_location(
        "net_guard_corpus_gen", HERE / "net_guard_corpus_gen.py"
    )
    assert spec is not None
    assert spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)
    spec.loader.exec_module(module)
    return module


def _corpus() -> dict:
    return json.loads((HERE / "net_guard_corpus.json").read_text(encoding="utf-8"))


def _address(text: str) -> object:
    """The address a text names, or the text itself when it names none (e.g. an IPv4 address with a zone)."""
    try:
        return ipaddress.ip_address(text)
    except ValueError:
        return text


def test_the_corpus_is_big_enough_and_made_from_the_generators_inputs(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    corpus = _corpus()
    assert len(corpus["addresses"]) >= 2000
    assert len(corpus["urls"]) >= 500
    assert len(corpus["joins"]) >= 300
    inputs = _generator(monkeypatch).make_inputs()
    # `str(IPv6Address)` spells an IPv4-mapped address differently across patch releases (3.12.10 prints
    # `::ffff:fef2:fd1f`, later ones `::ffff:254.242.253.31`), so addresses are compared as addresses
    assert [_address(a) for a in corpus["addresses"]] == [_address(a) for a in inputs["addresses"]]
    assert {key: corpus[key] for key in inputs if key != "addresses"} == {
        key: value for key, value in inputs.items() if key != "addresses"
    }


def test_the_column_of_this_python_is_what_this_python_says(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    corpus = _corpus()
    version = f"{sys.version_info.major}.{sys.version_info.minor}"
    column = (
        "3.12" if version == "3.12" else "current" if version == corpus["current_python"] else None
    )
    if column is None:
        pytest.skip(f"the corpus holds Python 3.12 and {corpus['current_python']}, not {version}")
    inputs = {key: corpus[key] for key in ("addresses", "urls", "joins")}
    assert _generator(monkeypatch).verdicts(inputs) == corpus["verdicts"][column]
