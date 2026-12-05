"""A deterministic store for the matching and due-count parity checks (Task 8 of the Rust port plan).

`build(folder, *, extra=0)` writes memories that exercise what `tests/memories/test_pairs.py` and
`tests/commands/test_curation.py` cover (near-copies, negations, refuted pairs, distinct pairs, end dates around
today, standing, moved copies, stale ones) plus `extra` random claims drawn from a small vocabulary so that
near-duplicates are common. Fixed dates, seeded randomness, invented text. `build_notes(root)` writes the topics and
notes the due counts read.
"""

from __future__ import annotations

import datetime
import json
import random
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

TODAY = datetime.date(2026, 12, 5)
BASE = "Retries need idempotency keys on every payment call"
SESSION_A = "session s1"
SESSION_B = "session s2"
SESSION_C = "session s3"
PROJECT_X = "0123456789ab"
PROJECT_Y = "ba9876543210"
VOCABULARY = [
    "cache",
    "build",
    "retry",
    "queue",
    "index",
    "lock",
    "token",
    "render",
    "parse",
    "shard",
    "merge",
    "flush",
    "batch",
    "stream",
    "probe",
    "hash",
    "route",
    "spill",
    "trace",
    "vault",
    "watch",
    "yield",
    "zone",
    "alpha",
    "delta",
    "omega",
    "kiln",
    "glaze",
]


def day(offset: int) -> str:
    """The ISO date `offset` days from `TODAY` (negative: past)."""
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def memory(**fields: object) -> str:
    """The text of a memory file; list values become YAML flow sequences, `None` values are left out."""
    lines = []
    for key, value in fields.items():
        if value is None or key == "body":
            continue
        lines.append(
            f"{key}: {json.dumps(value, ensure_ascii=False) if isinstance(value, (str, list)) else value}"
        )
    return "---\n" + "\n".join(lines) + f"\n---\n{fields.get('body', '')}\n"


def hand_written() -> dict[str, dict[str, object]]:
    """Handle -> fields of the memories that name an edge case."""
    old, month = day(-9), day(-30)
    cases: dict[str, dict[str, object]] = {
        # near-copy, negation, unrelated, forgotten (test_pairs_lists_near_copy_and_negation...)
        "a-copy": {"claim": BASE},
        "a-longer": {"claim": f"{BASE} always"},
        "a-negated": {"claim": "Retries never need idempotency keys on every payment call"},
        "a-unrelated": {"claim": "Pottery glaze firing temperature chart"},
        "a-forgotten": {"claim": BASE, "status": "forgotten"},
        "a-superseded": {"claim": BASE, "superseded_by": "a-copy"},
        # distinct, in either direction
        "b-one": {"claim": "Deploys need a rollback plan before every release window"},
        "b-two": {"claim": "Deploys need a rollback plan before every release window again"},
        "b-three": {
            "claim": "Deploys need a rollback plan before every release window once more",
            "distinct_from": ["b-one"],
        },
        # end dates around today
        "e-today": {
            "claim": "Kiln glaze schedules need a cooling ramp each firing",
            "valid_until": day(0),
        },
        "e-past": {
            "claim": "Kiln glaze schedules need a cooling ramp each firing",
            "valid_until": day(-1),
        },
        "e-future": {
            "claim": "Kiln glaze schedules need a cooling ramp each firing",
            "valid_until": day(1),
        },
        # claims with too few terms, only digits, stop words only, accents, width forms
        "t-short": {"claim": "The cache"},
        "t-short-twin": {"claim": "The cache again"},
        "t-digits": {"claim": "2026 2027 1999 and 42"},
        "t-digits-twin": {"claim": "2026 2027 1999 and 43"},
        "t-stop": {"claim": "It is what it is"},
        "u-accent": {"claim": "García needs the café résumé tokens ÉCOLE naïve"},
        "u-plain": {"claim": "Garcia needs the cafe resume tokens ecole naive"},
        "u-wide": {
            "claim": "\uff27\uff41\uff52\uff43\uff49\uff41 needs the \uff43\uff41f\u00e9 resume tokens ecole naive"
        },
        "u-mixed": {"claim": "ΑΒΓ ΔΕΖ ünïcode ñandú tokens ß straße"},
        # refuted memories and live ones written before, on and after the refutation
        "r-old": {
            "claim": "Queue workers need a visibility timeout longer than the job",
            "status": "refuted",
            "created": old,
            "refuted": day(-3),
        },
        "r-new-live": {
            "claim": "Queue workers need a visibility timeout longer than the job always",
            "created": day(-2),
        },
        "r-same-day": {
            "claim": "Queue workers need a visibility timeout longer than the job today",
            "created": day(-3),
        },
        "r-older-live": {
            "claim": "Queue workers need a visibility timeout longer than the job still",
            "created": day(-4),
        },
        "r-no-refuted-date": {
            "claim": "Shard rebalancing needs a pause on writes during the move",
            "status": "refuted",
            "created": old,
        },
        "r-after-created": {
            "claim": "Shard rebalancing needs a pause on writes during the move now",
            "created": day(-8),
        },
        "r-distinct": {
            "claim": "Shard rebalancing needs a pause on writes during the move later",
            "created": day(-1),
            "distinct_from": ["r-no-refuted-date"],
        },
        "r-undated": {"claim": "Shard rebalancing needs a pause on writes during the move there"},
        # project states: the oldest first, ties by handle
        "s-new": {
            "kind": "state",
            "claim": "The release branch is frozen until the audit ends this week",
            "created": day(-1),
        },
        "s-old": {
            "kind": "state",
            "claim": "The release branch is frozen until the audit ends this month",
            "created": day(-20),
        },
        "s-tie-b": {
            "kind": "state",
            "claim": "The release branch is frozen until the audit ends on friday",
            "created": day(-20),
        },
        "s-lesson": {
            "claim": "The release branch is frozen until the audit ends soon",
            "created": day(-20),
        },
        # seen often, promoted, huge counts
        "f-three": {"claim": "Flaky probes hide real outages in dashboards", "observed": 3},
        "f-two": {"claim": "Slow merges hide stale branches in repositories", "observed": 2},
        "f-promoted": {
            "claim": "Huge batches hide partial failures in pipelines",
            "observed": 5,
            "promote": "done",
        },
        "f-no": {
            "claim": "Odd hashes hide wrong shards in clusters",
            "observed": 5,
            "promote": "no",
        },
        "f-big": {
            "claim": "Wide traces hide narrow causes in systems",
            "observed": 123456789012345678901234567890,
        },
        # stale: 91, 90 and 89 days; refreshed by last_observed; standing kinds never
        "z-91": {"claim": "Vault leases expire quietly in long jobs", "created": day(-91)},
        "z-90": {"claim": "Zone failovers drop sticky sessions in clients", "created": day(-90)},
        "z-89": {
            "claim": "Token refresh races corrupt shared state in workers",
            "created": day(-89),
        },
        "z-seen": {
            "claim": "Stream replays duplicate events in consumers",
            "created": day(-200),
            "last_observed": month,
        },
        "z-old-seen": {
            "claim": "Spill files fill disks in nightly builds",
            "created": day(-200),
            "last_observed": day(-100),
        },
        "z-constraint": {
            "kind": "constraint",
            "claim": "Lock order is index then cache",
            "created": day(-300),
        },
        "z-decision": {
            "kind": "decision",
            "claim": "Parse inputs before routing them",
            "created": day(-300),
        },
        "z-nocreated": {"claim": "Watch queues drain slower after merges"},
        # standing: transcript memories, by sessions, weight and projects
        "w-one": {
            "claim": "Yield points hide long renders in frames",
            "origin": "transcript",
            "created": day(-200),
            "sources": [SESSION_A],
        },
        "w-two": {
            "claim": "Delta pushes hide old tombstones in stores",
            "origin": "transcript",
            "created": day(-200),
            "sources": [SESSION_A, SESSION_B.upper()],
        },
        "w-light": {
            "claim": "Omega probes hide stale routes in meshes",
            "origin": "transcript",
            "weight": "light",
            "created": day(-200),
            "sources": [f"  {SESSION_A} "],
        },
        "w-strong": {
            "claim": "Alpha flushes hide dropped writes in logs",
            "origin": "transcript",
            "weight": "strong",
            "created": day(-200),
            "sources": [SESSION_A, SESSION_B],
        },
        "w-owner": {
            "claim": "Kiln ramps hide cracked glazes in batches",
            "origin": "transcript",
            "owner_confirmed": day(-10),
            "created": day(-200),
        },
        "w-projects": {
            "claim": "Glaze spills hide thin coats in firings",
            "origin": "transcript",
            "created": day(-200),
            "sources": [
                f"{SESSION_A} project {PROJECT_X}",
                f"{SESSION_B} project {PROJECT_Y}",
                f"project {PROJECT_Y} under {PROJECT_X}",
            ],
        },
        "w-siblings": {
            "claim": "Shard spills hide skewed keys in tables",
            "origin": "transcript",
            "created": day(-200),
            "sources": [f"{SESSION_A} project {PROJECT_X}", f"{SESSION_B} project {PROJECT_Y}"],
        },
        "w-bad-key": {
            "claim": "Batch spills hide slow disks in hosts",
            "origin": "transcript",
            "created": day(-200),
            "sources": [f"{SESSION_A} project nothex", SESSION_B, SESSION_C],
        },
        # moved copies: never confirmed, confirmed before and after the move
        "v-never": {
            "claim": "Hash rings hide uneven loads in caches",
            "moved_from": "other/m:old",
            "moved_on": day(-5),
        },
        "v-before": {
            "claim": "Route tables hide dead hops in meshes",
            "moved_from": "other/m:old",
            "moved_on": day(-5),
            "last_observed": day(-9),
        },
        "v-on": {
            "claim": "Trace spans hide queue waits in handlers",
            "moved_from": "other/m:old",
            "moved_on": day(-5),
            "last_observed": day(-5),
        },
        "v-unconfirmed": {
            "claim": "Probe loops hide slow starts in services",
            "origin": "transcript",
            "moved_from": "other/m:old",
            "moved_on": day(-5),
        },
    }
    return cases


def write_memory(folder: Path, handle: str, fields: dict[str, object]) -> Path:
    """One memory file; defaults: kind lesson, created yesterday, observed 1, active."""
    values: dict[str, object] = {
        "kind": "lesson",
        "claim": "",
        "created": day(-1),
        "observed": 1,
        "status": "active",
    }
    values.update(fields)
    path = folder / f"{handle}.md"
    path.write_text(memory(**values), encoding="utf-8")
    return path


def build(folder: Path, *, extra: int = 0) -> list[Path]:
    """Write the hand-written memories and `extra` random ones into `folder`; return the files."""
    folder.mkdir(parents=True, exist_ok=True)
    paths = [write_memory(folder, h, f) for h, f in sorted(hand_written().items())]
    rng = random.Random(8)
    for n in range(extra):
        words = rng.sample(VOCABULARY, rng.randint(4, 9))
        fields: dict[str, object] = {"claim": " ".join(words).capitalize()}
        if rng.random() < 0.05:
            fields["valid_until"] = day(rng.randint(-2, 2))
        if rng.random() < 0.03:
            fields |= {"status": "refuted", "refuted": day(-rng.randint(0, 9))}
        if rng.random() < 0.05:
            fields["created"] = day(-rng.randint(0, 200))
        if rng.random() < 0.1:
            fields["observed"] = rng.randint(1, 5)
        paths.append(write_memory(folder, f"x-{n:05}", fields))
    return paths


def build_notes(root: Path) -> None:
    """A hub with an `llm` domain, a child topic, a cycle and decoys, and notes around the two due thresholds."""
    topics = {
        "llm": {},
        "llm-evals": {"parent": "llm"},
        "llm-deep": {"parent": "llm-evals"},
        "math": {},
        "stats": {"parent": "math"},
        "loop-a": {"parent": "loop-b"},
        "loop-b": {"parent": "loop-a"},
        "orphan": {"parent": "nowhere"},
        "numeric-parent": {"parent": 5},
    }
    (root).mkdir(parents=True, exist_ok=True)
    lines = []
    for topic, entry in topics.items():
        lines.append(
            f"{topic}:" + ("" if not entry else f" {json.dumps(entry)}") + ("" if entry else " {}")
        )
    (root / "topics.yaml").write_text("\n".join(lines) + "\n", encoding="utf-8")
    cases = [
        # (folder, name, topics, updated or added, extra)
        ("knowledge", "llm", "t-edge", ["llm"], day(-365)),
        ("knowledge", "llm", "t-over", ["llm"], day(-366)),
        ("knowledge", "llm", "t-child", ["llm-deep"], day(-500)),
        ("knowledge", "llm", "t-other-topic", ["stats"], day(-500)),
        ("knowledge", "llm", "t-two", ["stats", "llm-evals"], day(-400)),
        ("knowledge", "llm", "t-bad-date", ["llm"], "2026-02-30"),
        ("knowledge", "math", "t-other-domain", ["llm"], day(-500)),
        ("knowledge", "llm", "t-not-list", "llm", day(-500)),
        ("literature", "llm", "l-edge", ["llm"], day(-182)),
        ("literature", "llm", "l-over", ["llm"], day(-183)),
        ("literature", "llm", "l-child", ["llm-evals"], day(-400)),
        ("literature", "math", "l-other-domain", ["llm"], day(-400)),
    ]
    for folder, domain, name, listed, when in cases:
        path = root / folder / domain / f"{name}.md"
        path.parent.mkdir(parents=True, exist_ok=True)
        field = "updated" if folder == "knowledge" else "added"
        kind = "" if folder == "knowledge" else "kind: web\n"
        path.write_text(
            f"---\nclaim: A note\ntopics: {json.dumps(listed)}\n{kind}{field}: '{when}'\n---\nBody\n",
            encoding="utf-8",
        )
    paper = root / "literature" / "llm" / "l-paper.md"
    paper.write_text(
        f"---\nclaim: A paper\ntopics: [llm]\nkind: paper\nadded: '{day(-400)}'\n---\nBody\n",
        encoding="utf-8",
    )
    broken = root / "knowledge" / "llm" / "t-broken.md"
    broken.write_text("---\nclaim: [oops\n---\n", encoding="utf-8")
