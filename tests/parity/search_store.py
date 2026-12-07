"""A deterministic note store for the ranking parity check (Task 10c1 of the Rust port plan).

`build(root, *, extra=0)` writes notes on the edges of the ranking: identical notes (tied scores), titles that hold
a term the body lacks, accents, words in topics and authors, superseded notes, kinds and topics for the filters,
links of every shape (inline, reference, folder, anchor, encoded, in code) and `extra` random notes drawn from a
small vocabulary. Seeded randomness, invented text.
"""

from __future__ import annotations

import random
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\n"
WORDS = [
    "cache",
    "queue",
    "shard",
    "vault",
    "retry",
    "index",
    "lock",
    "token",
    "stream",
    "probe",
    "hash",
    "route",
    "García",
    "naïve",
    "ﬁnal",
    "Zoë",
    "x1",
    "42",
    "o'neil",
    "snake_case",
]


def _write(root: Path, rel: str, text: str) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def _knowledge(title: str, body: str, topics: str = "[cache]", extra: str = "") -> str:
    return f"---\nclaim: {title}\ntopics: {topics}\nconfidence: high\nlevel: basic\n{extra}---\n{body}\n"


def _literature(title: str, body: str, authors: str = "[Ada Lovelace]", extra: str = "") -> str:
    return (
        f"---\ntitle: {title}\nauthors: {authors}\nyear: 2020\nkind: paper\nlevel: basic\n"
        f"topics: [queue]\n{extra}---\n{body}\n"
    )


def _fixed(root: Path) -> None:
    same = "Retry the cache queue with a token"
    for name in ("b-copy", "a-copy", "c-copy"):  # equal scores: ties go by path
        _write(root, f"knowledge/cache/{name}.md", _knowledge(same, "Shared body about cache"))
    _write(root, "knowledge/cache/title-only.md", _knowledge("Vault", "Nothing else here"))
    _write(root, "knowledge/cache/body-only.md", _knowledge("Plain", "A vault in the body"))
    _write(root, "knowledge/cache/accents.md", _knowledge("García naïve ﬁnal", "Zoë and Müller"))
    _write(root, "knowledge/shard/in-shard.md", _knowledge("Shard note", "x", "[shard]"))
    _write(root, "knowledge/vault/in-vault.md", _knowledge("Vault note", "y", "[vault]"))
    _write(
        root,
        "knowledge/cache/old.md",
        _knowledge("Old cache claim", "Old", extra="superseded_by: title-only\n"),
    )
    # Linked by a reference definition only and matching no query, so only the link graph can bring it in.
    _write(
        root, "knowledge/cache/ref-only.md", _knowledge("Reached by reference", "Ref", "[shard]")
    )
    _write(root, "knowledge/cache/not-list.md", _knowledge("Odd topics", "z", "cache"))
    _write(root, "knowledge/cache/empty-body.md", _knowledge("Cache", ""))
    _write(root, "knowledge/cache/unclosed.md", "---\nclaim: cache\n")  # skipped with a warning
    _write(root, "knowledge/cache/list-head.md", "---\n- cache\n---\ncache\n")
    _write(root, "knowledge/cache/plain.md", "no frontmatter about cache\n")
    _write(
        root,
        "literature/queue/paper.md",
        _literature("Queue theory", "TL;DR cache", "[García, Bob]"),
    )
    _write(root, "literature/queue/no-authors.md", _literature("Queue paper", "Body", "nobody"))
    _write(
        root,
        "research/2026-12-cache/README.md",
        "---\ntitle: Cache study\nquestion: Why?\nstatus: active\n"
        "started: '2026-12'\ntopics: [cache]\n---\nCache body\n",
    )
    links = [
        '[a](title-only.md) [b](./body-only.md#top) [c](<accents.md>) [d](../shard/in-shard.md "t")',
        "[e](https://example.org/x.md) [f](mailto:a@b.c) [g](#frag) [h](missing.md) [i](..)",
        "[j](%62ody-only.md) [k](/abs.md) [l](../../outside.md) [m](.) [n](sub%20dir/x.md)",
        "[o][ref] [p](a(b).md) [q][ref2]\n\n[ref]: old.md\n[ref2]: ref-only.md\n",
        "`[q](a-copy.md)` and ``[r](b-copy.md)`` and\n```\n[s](c-copy.md)\n```\n",
        "`open span\n\n[t](empty-body.md) close`",
        "[u](../../literature/queue/paper.md) [v](../../literature/queue)",
    ]
    _write(
        root, "knowledge/cache/links.md", _knowledge("Linking note about cache", "\n".join(links))
    )
    _write(root, "knowledge/cache/linked-back.md", _knowledge("Linked back vault", "[x](links.md)"))
    _write(root, "knowledge/cache/int-topic.md", _knowledge("Integer topic", "n", "[7, cache]"))
    _write(
        root,
        "knowledge/shard/reenter.md",
        _knowledge("Re-entering link", "[r](../../../" + root.name + "/knowledge/cache/old.md)"),
    )
    _write(root, "literature/queue/README.md", "---\ntitle: Folder cache queue\n---\nIndex\n")


def build(root: Path, *, extra: int = 0) -> None:
    """Write the topics and notes into `root` (created when missing; pass an empty folder)."""
    root.mkdir(parents=True, exist_ok=True)
    (root / "topics.yaml").write_text(TOPICS, encoding="utf-8")
    _fixed(root)
    rng = random.Random(10)
    names = []
    for i in range(extra):
        title = " ".join(rng.choices(WORDS, k=rng.randint(1, 5)))
        body = " ".join(rng.choices(WORDS, k=rng.randint(0, 60)))
        topic = rng.choice(["cache", "queue", "shard", "vault"])
        link = f"\n[l]({rng.choice(names)}.md)" if names and rng.random() < 0.5 else ""
        name = f"r{i:03d}"
        _write(root, f"knowledge/{topic}/{name}.md", _knowledge(title, body + link, f"[{topic}]"))
        names.append(f"../{topic}/{name}")
