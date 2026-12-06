"""Differential test of the Rust pair search and due counts against the engine's own (Task 8 of the Rust port plan).

The hidden `mem __pairs-by` and `mem __due-counts` entries print the canonical JSON of what `mem-core` finds in the
folders given; the same shape comes from `matching.pairs_by`, `matching.refuted_pairs`, `curate._decisions` and
`notes.due.due_counts`. Both must agree on the parity corpus and on a deterministic store whose memories sit on the
edges of every rule (see `matching_store`). Skipped when the Rust binary cannot be built or found (`MEM_RUST_BIN`).

Both sides read a file's write day in the local zone; `test_since_limits_the_pairs_to_changed_memories` pins `TZ` for
both where `time.tzset` exists. The "no short form" kind needs the fill attempts, which these entries do not take
(Python leaves it out without `attempts`): `test_due_counts.py` covers it.
"""

from __future__ import annotations

import datetime
import os
import time
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.commands import curate
from memory_cli.memories import matching, parse
from memory_cli.notes import due
from parity import corpus, matching_store

if TYPE_CHECKING:
    from collections.abc import Iterator
    from pathlib import Path

pytestmark = pytest.mark.slow

# Left out of both sides: the "no short form" kind needs the fill attempts that `__due-counts` does not take.
NOT_PORTED_KIND = curate._DECISION_LABELS["nofill"]
TODAY = matching_store.TODAY
DAYS = [TODAY, TODAY + datetime.timedelta(days=1), TODAY + datetime.timedelta(days=-1)]
SECONDS_PER_DAY = 86_400
NOON = 12 * 3_600


@pytest.fixture
def zone(monkeypatch, request) -> Iterator[None]:
    """Pin the local zone (`request.param`) for the Python side and, through the environment, the Rust side."""
    monkeypatch.setenv("TZ", request.param)
    time.tzset()
    yield
    monkeypatch.undo()
    time.tzset()


@pytest.fixture(scope="module")
def folders(tmp_path_factory) -> dict[str, Path]:
    """The memory folders compared: the parity corpus, the edge cases, and a larger store with random near-copies."""
    root = tmp_path_factory.mktemp("matching")
    corpus.build(root / "corpus")
    matching_store.build(root / "edges")
    matching_store.build(root / "crowd", extra=300)
    return {
        "corpus": root / "corpus" / "memories",
        "edges": root / "edges",
        "crowd": root / "crowd",
    }


@pytest.fixture(scope="module")
def notes_root(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("due-notes")
    matching_store.build_notes(root)
    return root


def load(folder: Path, scope: str) -> list[Any]:
    return parse.load_memories(folder, scope)


def search_args(options: dict[str, Any]) -> list[str]:
    args: list[str] = []
    for handle in options.get("among") or []:
        args += ["--among", handle]
    if (budget := options.get("budget")) is not None:
        args += ["--budget", str(budget)]
    if (floor := options.get("floor")) is not None:
        args += ["--floor", repr(floor)]
    return args


def python_pairs(memories, today, options, *, refuted: bool) -> dict[str, Any]:
    budget = matching.Budget(options["budget"]) if options.get("budget") is not None else None
    among = options.get("among")
    if refuted:
        found = matching.refuted_pairs(
            memories, today, tokenize=matching.tokenize, among=among, budget=budget
        )
    else:
        how = matching.PairSearch(
            among=among, budget=budget, floor=options.get("floor", matching.STRONG)
        )
        found = matching.pairs_by(memories, today, matching.tokenize, how)
    return {
        "pairs": [[a.handle, b.handle, score] for a, b, score in found],
        "budget": {"left": budget.left, "exhausted": budget.exhausted} if budget else None,
    }


OPTIONS = [
    {},
    {"floor": 0.5},
    {"floor": 1.0},
    {"floor": 0.0},
    {"among": ["a-longer"]},
    {"among": ["s-new", "nobody", "a-copy", "s-new", "r-old"]},
    {"among": ["a-copy", "b-one"], "budget": 17},
    {"budget": 1},
    {"budget": 40},
    {"budget": 0},
    {"budget": 100_000},
]


@pytest.mark.parametrize("name", ["corpus", "edges", "crowd"])
@pytest.mark.parametrize("refuted", [False, True], ids=["pairs", "refuted"])
@pytest.mark.parametrize(
    "options", OPTIONS, ids=lambda o: ",".join(f"{k}={v}" for k, v in o.items()) or "plain"
)
def test_pairs_agree(run_rust, folders, name, refuted, options):
    if refuted and options.get("floor") is not None:
        pytest.skip("refuted pairs have no floor")
    memories = load(folders[name], "project")
    for today in DAYS:
        rust = run_rust(
            "__pairs-by",
            "--today",
            today.isoformat(),
            "--scope",
            "project",
            *(["--refuted"] if refuted else []),
            *search_args(options),
            folders[name],
        )
        assert rust == python_pairs(memories, today, options, refuted=refuted)


def test_the_stores_hold_what_the_comparison_needs(folders):
    edges = load(folders["edges"], "project")
    found = python_pairs(edges, TODAY, {}, refuted=False)["pairs"]
    names = {(a, b) for a, b, _ in found}
    assert ("a-copy", "a-longer") in names
    assert not any("a-forgotten" in n for n in names)  # dead
    assert ("a-copy", "a-superseded") in names  # `pairs` keeps it; the decisions leave it out
    assert not any("a-superseded" in key for key in python_decisions(edges, TODAY)["keys"])
    assert ("b-one", "b-three") not in names  # recorded as distinct
    assert python_pairs(edges, TODAY, {}, refuted=True)["pairs"]
    assert (
        len(python_pairs(load(folders["crowd"], "project"), TODAY, {}, refuted=False)["pairs"])
        > 100
    )


# --- the due counts ----------------------------------------------------------------------------------------


def python_decisions(
    memories, today, *, since=None, budget=None, known=frozenset()
) -> dict[str, Any]:
    spent = matching.Budget(budget) if budget is not None else None
    found = curate._decisions(memories, today, since=since, budget=spent)
    counts: dict[str, int] = {}
    for key, label in found.keys().items():
        if label == NOT_PORTED_KIND:
            continue
        if key not in known:
            counts[label] = counts.get(label, 0) + 1
    return {
        "keys": {key: label for key, label in found.keys().items() if label != NOT_PORTED_KIND},
        "counts": counts,
        "pairs_checked": found.pairs_checked,
        "budget": {"left": spent.left, "exhausted": spent.exhausted} if spent else None,
    }


def stamp_files(folder: Path) -> None:
    """Give every file of `folder` a write day: one for each handle's hash, within 40 days before `TODAY`."""
    for index, path in enumerate(sorted(folder.glob("*.md"))):
        written = datetime.datetime.combine(
            TODAY - datetime.timedelta(days=index % 40), datetime.time(), tzinfo=datetime.UTC
        )
        stamp = written.timestamp() + NOON
        os.utime(path, (stamp, stamp))


@pytest.mark.parametrize("scope", ["project", "global"])
@pytest.mark.parametrize("name", ["corpus", "edges", "crowd"])
def test_decisions_agree(run_rust, folders, name, scope):
    memories = load(folders[name], scope)
    for today in DAYS:
        rust = run_rust(
            "__due-counts", "--today", today.isoformat(), "--scope", scope, folders[name]
        )
        assert rust["notes"] is None
        del rust["notes"]
        assert rust == python_decisions(memories, today)


def test_every_kind_of_item_is_counted(folders):
    labels = set()
    for scope in ("project", "global"):
        found = python_decisions(load(folders["edges"], scope), TODAY)
        assert found["pairs_checked"]
        labels |= set(found["counts"])
    kinds = set(curate._DECISION_LABELS.values()) - {NOT_PORTED_KIND}
    assert labels == kinds


@pytest.mark.parametrize("budget", [None, 0, 5, 30, 100_000])
@pytest.mark.parametrize("known", [[], ["pair:a-copy|a-longer", "stale:z-91", "moved:v-never"]])
def test_budget_and_known_marks_agree(run_rust, folders, budget, known):
    memories = load(folders["edges"], "project")
    args = [arg for key in known for arg in ("--known", key)]
    if budget is not None:
        args += ["--budget", str(budget)]
    rust = run_rust(
        "__due-counts", "--today", TODAY.isoformat(), "--scope", "project", *args, folders["edges"]
    )
    del rust["notes"]
    assert rust == python_decisions(memories, TODAY, budget=budget, known=frozenset(known))
    if budget is not None and budget < 5:
        assert not rust["pairs_checked"]


@pytest.mark.skipif(not hasattr(time, "tzset"), reason="the local zone cannot be pinned")
@pytest.mark.parametrize(
    "zone", ["UTC", "Pacific/Auckland", "America/Los_Angeles"], indirect=True
)  # files are stamped at noon UTC: a day later in Auckland, the same one in Los Angeles
@pytest.mark.parametrize("since_days", [0, 1, 5, 20, 45])
@pytest.mark.parametrize("budget", [None, 12])
def test_since_limits_the_pairs_to_changed_memories(run_rust, zone, tmp_path, since_days, budget):
    folder = tmp_path / "memories"
    matching_store.build(folder)
    stamp_files(folder)
    memories = load(folder, "project")
    since = TODAY - datetime.timedelta(days=since_days)
    args = ["--budget", str(budget)] if budget is not None else []
    rust = run_rust(
        "__due-counts", "--today", TODAY.isoformat(), "--scope", "project",
        "--since", since.isoformat(), *args, folder,
    )  # fmt: skip
    del rust["notes"]
    assert rust == python_decisions(memories, TODAY, since=since, budget=budget)


# --- the note counts ---------------------------------------------------------------------------------------


@pytest.mark.parametrize("today", [*DAYS, TODAY + datetime.timedelta(days=400)])
def test_note_counts_agree(run_rust, notes_root, tmp_path, today):
    rust = run_rust("__due-counts", "--today", today.isoformat(), "--notes", notes_root, tmp_path)
    assert rust["notes"] == list(due.due_counts(notes_root, today))


def test_note_counts_on_the_thresholds(notes_root):
    assert due.due_counts(notes_root, TODAY) == (3, 2)  # t-over, t-child, t-two; l-over, l-child


def test_a_topic_id_that_is_not_text_does_not_stop_the_counts(run_rust, tmp_path):
    root = tmp_path / "hub"
    matching_store.build_notes(root)
    topics = root / "topics.yaml"
    topics.write_text(topics.read_text(encoding="utf-8") + "7: {parent: llm}\n", encoding="utf-8")
    rust = run_rust("__due-counts", "--today", TODAY.isoformat(), "--notes", root, tmp_path)
    assert rust["notes"] == list(due.due_counts(root, TODAY)) == [3, 2]


@pytest.mark.parametrize("breakage", ["missing", "not-a-mapping", "no-llm", "yaml-error", "empty"])
def test_a_topics_file_that_cannot_be_used_counts_nothing(run_rust, notes_root, tmp_path, breakage):
    root = tmp_path / "hub"
    matching_store.build_notes(root)
    topics = root / "topics.yaml"
    texts = {
        "not-a-mapping": "- llm\n",
        "no-llm": "math: {}\n",
        "yaml-error": "llm: [\n",
        "empty": "",
    }
    if breakage == "missing":
        topics.unlink()
    else:
        topics.write_text(texts[breakage], encoding="utf-8")
    rust = run_rust("__due-counts", "--today", TODAY.isoformat(), "--notes", root, tmp_path)
    assert rust["notes"] == list(due.due_counts(root, TODAY)) == [0, 0]


def test_the_corpus_notes_agree(run_rust, tmp_path_factory):
    root = tmp_path_factory.mktemp("due-corpus") / "store"
    corpus.build(root)
    for today in (TODAY, TODAY + datetime.timedelta(days=1000)):
        rust = run_rust(
            "__due-counts", "--today", today.isoformat(), "--notes", root, root / "memories"
        )
        assert rust["notes"] == list(due.due_counts(root, today))
