"""Differential test of the Rust note ranking against `notes.search` (Task 10c1 of the Rust port plan).

The hidden `mem __search-rank` entry prints, per query, the ranked notes with their scores, how many the cut-off
keeps, the linked notes, the IDF of the query terms and the notes holding each term. The same shape is built here
from `build_corpus`, `rank`, `split_by_cutoff`, `linked_notes`, `term_idf` and `holders`, on the parity corpus and
on a generated store (see `search_store`). Scores must be equal as floats, not close: Rust repeats Python's
operations in the same order and both call the C library's `log`. Skipped when the Rust binary is not available.
"""

from __future__ import annotations

import contextlib
import io
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.memories import records
from memory_cli.notes import note as note_files
from memory_cli.notes import search
from parity import corpus, search_store

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

QUERIES = [
    "",
    "!!! ???",
    "cache",
    "cache cache queue",
    "Retry the cache queue with a token",
    "vault",
    "garcia",
    "García naïve final",
    "ZOË muller",
    "x1 42 o'neil snake_case",
    "nothingmatches",
    "cache nothingmatches",
    "ada lovelace",
    "queue theory",
    "shard hash route",
    "links note",
    "llm research computing",
    "claim",
    "title",
]
FILTERS: list[dict[str, Any]] = [
    {},
    {"type": "knowledge"},
    {"type": "literature"},
    {"type": "research"},
    {"topic": "cache"},
    {"topic": "queue"},
    {"topic": "shard"},
    {"superseded": True},
    {"kind": "paper"},
    {"confidence": "high"},
    {"level": "basic"},
    {"level": "advanced"},  # an empty corpus
    {"status": "active", "topic": "cache"},
    {"type": "literature", "confidence": "high"},
]


def python_side(root: Path, filters: dict[str, Any], limit: int) -> dict[str, Any]:
    with contextlib.redirect_stderr(io.StringIO()):
        built = search.build_corpus(root, **filters)
    queries: dict[str, Any] = {}
    for query in QUERIES:
        terms = list(dict.fromkeys(records.tokenize(query)))
        ranked = search.rank(built, query, limit=limit)
        kept, hidden = search.split_by_cutoff(ranked)
        exclude = {n.rel for n, _ in hidden}
        queries[query] = {
            "ranked": [[n.rel, s] for n, s in ranked],
            "kept": len(kept),
            "linked": [
                [n.rel, s] for n, s in search.linked_notes(root, built, ranked, len(kept), exclude)
            ],
            "linked_fixed": [[n.rel, s] for n, s in search.linked_notes(root, built, ranked, 3)],
            "idf": search.term_idf(built, terms),
            "holders": {t: [n.rel for n in ns] for t, ns in search.holders(built, terms).items()},
        }
    return {"notes": len(built.notes), "queries": queries}


def rust_args(filters: dict[str, Any]) -> list[str]:
    args: list[str] = []
    for key, value in filters.items():
        args += ["--superseded"] if key == "superseded" else [f"--{key}", str(value)]
    return args


def same(run_rust, root: Path, filters: dict[str, Any], limit: int = 10) -> dict[str, Any]:
    python = python_side(root, filters, limit)
    rust = run_rust(
        "__search-rank", "--root", root, "--limit", limit, *rust_args(filters), *QUERIES
    )
    assert rust["notes"] == python["notes"]
    for query in QUERIES:
        assert rust["queries"][query] == python["queries"][query], f"{filters} {query!r}"
    return python


@pytest.fixture(scope="module")
def parity_store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("search-corpus") / "store"
    corpus.build(root)
    # PyYAML's wording of a syntax error is Python's to print, so such notes stay out.
    for note in note_files.discover_notes(root):
        error = note.error or ""
        if error.startswith("invalid YAML") and "duplicate key" not in error:
            (root / note.rel).unlink()
    return root


@pytest.fixture(scope="module")
def edge_store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("search-edges")
    search_store.build(root)
    return root


@pytest.fixture(scope="module")
def crowd_store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("search-crowd")
    search_store.build(root, extra=400)
    return root


def test_parity_corpus_ranks_the_same(run_rust, parity_store):
    python = same(run_rust, parity_store, {})
    assert python["notes"] > 20
    assert any(q["ranked"] for q in python["queries"].values())


@pytest.mark.parametrize(
    "filters", FILTERS, ids=lambda f: ",".join(f"{k}={v}" for k, v in f.items()) or "none"
)
def test_edge_store_ranks_the_same_under_every_filter(run_rust, edge_store, filters):
    python = same(run_rust, edge_store, filters)
    if not filters:
        queries = python["queries"]
        assert queries[""]["ranked"] == [] and queries["!!! ???"]["idf"] == {}
        tied = [rel for rel, _ in queries["Retry the cache queue with a token"]["ranked"]]
        assert tied[:3] == [f"knowledge/cache/{n}-copy.md" for n in "abc"]  # a tie, by path
        assert queries["links note"]["linked"] or queries["cache"]["linked"]


def python_links(root: Path, notes: list[Any]) -> dict[str, list[str]]:
    """Link targets that end inside the root (a link may leave it and come back): a target that ends outside
    it names no note, and Rust leaves it out."""
    return {
        n.rel: sorted(t for t in search._link_targets(root, n) if t.split("/")[0] != "..")
        for n in notes
    }


@pytest.mark.parametrize("store", ["edge_store", "parity_store", "crowd_store"])
def test_links_in_every_shape_are_followed_alike(run_rust, request, store):
    root = request.getfixturevalue(store)
    built = search.build_corpus(root)
    python = python_links(root, built.notes)
    rust = run_rust("__search-rank", "--root", root)["links"]
    assert rust == {rel: targets for rel, targets in python.items() if targets}
    if store == "edge_store":
        followed = python["knowledge/cache/links.md"]
        assert "knowledge/cache/title-only.md" in followed  # a plain link
        assert "knowledge/cache/body-only.md" in followed  # percent-encoded, with an anchor
        assert "knowledge/cache/old.md" in followed  # a reference definition
        assert "literature/queue/README.md" in followed  # a folder
        assert "knowledge/cache/a-copy.md" not in followed  # in code
        assert "knowledge/cache/empty-body.md" in followed  # a span never crosses a blank line
        # a link that leaves the root and returns
        assert "knowledge/cache/old.md" in python["knowledge/shard/reenter.md"]


@pytest.mark.parametrize("limit", [1, 3, 50])
def test_crowded_store_ranks_the_same(run_rust, crowd_store, limit):
    python = same(run_rust, crowd_store, {}, limit)
    assert python["notes"] > 400
    same(run_rust, crowd_store, {"topic": "queue"}, limit)


def test_an_unknown_topic_reports_the_same_message(run_rust, edge_store):
    with pytest.raises(note_files.FrontmatterError) as raised:
        search.build_corpus(edge_store, topic="nope")
    assert run_rust("__search-rank", "--root", edge_store, "--topic", "nope", "x") == {
        "error": str(raised.value)
    }
