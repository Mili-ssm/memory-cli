"""Deterministic stores for the session rules parity check (Task 10d1 of the Rust port plan).

`write(folder, handle, **fields)` writes one memory file. `layouts_store` is hand written: every condition of
`rules.eligible`, `choose` and the layouts has a lesson that decides it. `big_store` is seeded and overflows the
three limits (`RULES_LIMIT`, `HEADINGS_LIMIT`, `INDEX_LIMIT`). `write_digest` writes the digest file from the
loaded lessons, fresh, stale or partial. Fixed dates, invented text.
"""

from __future__ import annotations

import datetime
import json
import random
from typing import TYPE_CHECKING

from memory_cli.digest import lessons as digest_lessons
from memory_cli.memories import fingerprints, records

if TYPE_CHECKING:
    from pathlib import Path

TODAY = datetime.date(2026, 12, 5)
KEYS = ["0123456789ab", "ba9876543210", "aaaaaaaaaaaa", "0000000000cc"]


def day(offset: int) -> datetime.date:
    return TODAY + datetime.timedelta(days=offset)


def _value(value: object) -> str:
    if isinstance(value, datetime.date):
        return value.isoformat()
    if isinstance(value, (str, list)):
        return json.dumps(value, ensure_ascii=False)
    return str(value)


def write(folder: Path, handle: str, **fields: object) -> None:
    """A memory file with the fields given (dates unquoted, text quoted, `None` left out)."""
    folder.mkdir(parents=True, exist_ok=True)
    lines = [f"{k}: {_value(v)}" for k, v in fields.items() if v is not None]
    (folder / f"{handle}.md").write_text(
        "---\n" + "\n".join(lines) + "\n---\nBody.\n", encoding="utf-8"
    )


def sources(projects: int, sessions: int | None = None, *, tag: str = "s") -> list[str]:
    """Sighting entries of `sessions` sessions spread over `projects` project keys."""
    count = sessions if sessions is not None else projects
    return [f"session {tag}{i} project {KEYS[i % projects]}" for i in range(count)]


def lesson(
    claim: str,
    short: str | None,
    *,
    projects: int = 2,
    sessions: int | None = None,
    **extra: object,
) -> dict[str, object]:
    """The fields of a transcript lesson that `eligible` accepts, plus `extra`."""
    base: dict[str, object] = {
        "kind": "lesson",
        "claim": claim,
        "created": day(-40),
        "observed": 3,
        "status": "active",
        "origin": "transcript",
        "short": short,
        "sources": sources(projects, sessions),
        "last_observed": day(-3),
    }
    return base | extra


def layouts_store(project: Path, global_: Path) -> None:
    """Every rule of `eligible`/`choose`/`block` in a small store, `project` and `global_` being memory folders."""
    g = global_
    topics = [("api design", "api", 3), ("database", "db", 2)]
    for topic, prefix, count in topics:
        for n in range(1, count + 1):
            write(
                g,
                f"{prefix}-{n}",
                **lesson(
                    f"Claim of {prefix} {n} about {topic}",
                    f"Short {prefix} {n}: keep {topic} stable",
                    topic=topic,
                    projects=2 + n % 2,
                    last_observed=day(-n),
                    owner_confirmed=day(-9) if n == 1 else None,
                    weight=("strong", "light", "medium")[n % 3],
                ),
            )
    write(
        g,
        "api-index",
        **lesson("An index only lesson", "Index only api", topic="api design", load="index"),
    )
    write(
        g,
        "api-pending",
        **lesson(
            "Waits for triage",
            "Pending api",
            topic="api design",
            triage="pending",
            triage_reason="a reason",
        ),
    )
    write(g, "solo-1", **lesson("A single topic lesson", "Solo lesson", topic="solo"))
    write(g, "plain-1", **lesson("No topic one", "Plain one café ñandú — 日本語 ✓"))
    write(g, "plain-2", **lesson("No topic two", "Plain two, " + "x" * 100))
    write(g, "off-1", **lesson("Turned off", "Off lesson", load="no"))
    write(g, "noshort-1", **lesson("No short form", None))
    write(g, "badshort-1", **lesson("Bad short form", "two\nlines"))
    write(
        g,
        "quarantined-1",
        **lesson("One project only", "Quarantined lesson", projects=1, sessions=3),
    )
    write(g, "expired-1", **lesson("Expired lesson", "Expired", valid_until=day(-1)))
    write(g, "forgotten-1", **lesson("Forgotten lesson", "Forgotten", status="forgotten"))
    write(g, "web-1", **lesson("Not from a transcript", "Web lesson", origin="web"))
    write(g, "broken-1")  # no claim: a record with an error
    for n, short in enumerate([
        "Pin the version; seen once",
        "Pin the digest, this is provisional and seen once.",
        "Pin the lock ; provisional .",
        "Pin the tag; this is provisional",
        "; seen once",
        "Pin it;provisional;seen once",
        "Keep it, seen once  ",
        "Ünï; SEEN ONCE",
        "Stop. ; seen once",
        "Wait..., seen once.",
    ]):
        write(
            g,
            f"hedge-{n}",
            **lesson(f"Hedge claim {n}", short.strip(), projects=2 + n % 2, topic="hedges"),
        )
    write(g, "twin-g", **lesson("Twin lesson in the store", "Twin global", topic="twins"))
    write(g, "twin-g-index", **lesson("Twin index only", "Twin index", topic="twins", load="index"))
    # project lessons: confirmed, two sessions, one session, the order of the first three, a twin, got worse
    p = project
    write(
        p,
        "p-confirmed",
        **lesson(
            "Project confirmed",
            "Project confirmed rule",
            projects=1,
            sessions=1,
            owner_confirmed=day(-2),
            topic="api design",
        ),
    )
    write(
        p,
        "p-two",
        **lesson(
            "Project two sessions",
            "Project two sessions rule; seen once",
            projects=1,
            sessions=2,
            topic="api design",
        ),
    )
    write(
        p,
        "p-one",
        **lesson("Project one session", "Project one session rule", projects=1, sessions=1),
    )
    for n in range(5):
        write(
            p,
            f"p-fill-{n}",
            **lesson(
                f"Project fill {n}",
                f"Project fill {n}",
                projects=1,
                sessions=2 + n,
                last_observed=day(-n * 3),
                weight=("light", "strong", "medium", None, "strong")[n],
            ),
        )
    write(
        p,
        "twin-g",
        **lesson(
            "Twin lesson in the project", "Twin project", projects=1, sessions=2, general="m:twin-g"
        ),
    )
    write(
        p,
        "twin-p-index",
        **lesson(
            "Twin of an index only lesson",
            "Twin of index",
            projects=1,
            sessions=2,
            general="m:twin-g-index",
        ),
    )
    write(
        p,
        "p-worse",
        **lesson(
            "A lesson that got worse",
            "Worse lesson",
            projects=1,
            sessions=3,
            versions=["2026-10-01 First form", "2026-11-10 Second form"],
            log=[f"2026-11-{d:02d} session w{d} failed" for d in (12, 15, 20)]
            + ["2026-11-02 session w1 worked"],
            reviewed=day(-80),
        ),
    )
    write(
        p,
        "p-worse-balance",
        **lesson(
            "A lesson below its previous version",
            "Worse by balance",
            projects=1,
            sessions=3,
            versions=["2026-10-01 First form", "2026-11-10 Second form"],
            log=[
                "2026-10-05 session b1 worked",
                "2026-10-06 session b2 worked",
                "2026-11-12 session b3 failed",
                "2026-11-13 session b4 failed",
                "2026-11-14 session b5 worked",
            ],
        ),
    )
    write(
        p,
        "p-fine",
        **lesson(
            "A lesson that did well",
            "Fine lesson",
            projects=1,
            sessions=3,
            log=["2026-11-12 session f1 failed", "2026-11-13 session f2 worked"],
            created=day(-30),
        ),
    )
    write(
        p,
        "p-implicit",
        **lesson(
            "Implicit version",
            "Implicit version rule",
            projects=1,
            sessions=2,
            released=day(-60),
            log=["2026-11-01 session i1 failed", "2026-11-02 session i2 failed"],
        ),
    )
    write(
        p,
        "p-seen-old",
        **lesson(
            "Reviewed after the failures",
            "Reviewed rule",
            projects=1,
            sessions=2,
            reviewed=day(-1),
            log=["2026-11-01 session r1 failed", "2026-11-02 session r2 failed"],
        ),
    )


def big_store(project: Path, global_: Path, seed: int = 7) -> None:
    """Seeded: 40 topics of 2 to 4 lessons and 140 topics of one overflow every limit."""
    rng = random.Random(seed)
    words = [
        "cache",
        "queue",
        "retry",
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
    ]

    def short() -> str:
        text = " ".join(rng.choice(words) for _ in range(rng.randint(8, 18))).capitalize()
        text += rng.choice(["", "; seen once", ", this is provisional", "; provisional."])
        return text[:120].rstrip()

    for t in range(40):
        for n in range(rng.randint(2, 4)):
            write(
                global_,
                f"big-{t:02d}-{n}",
                **lesson(
                    f"Big claim {t} {n} {rng.choice(words)}",
                    short(),
                    topic=f"area {t:02d}" if t % 2 else f"area-{t:02d}",
                    projects=rng.randint(2, 4),
                    sessions=rng.randint(2, 6),
                    weight=rng.choice(["light", "medium", "strong", None]),
                    owner_confirmed=day(-rng.randint(1, 30)) if rng.random() < 0.3 else None,
                    last_observed=day(-rng.randint(0, 200)) if rng.random() < 0.9 else None,
                ),
            )
    for t in range(140):
        write(
            global_,
            f"one-{t:03d}",
            **lesson(
                f"Single claim {t}",
                short(),
                topic=f"single-{t:03d}",
                weight=rng.choice(["light", "medium"]),
            ),
        )
    for n in range(40):
        write(
            project,
            f"pb-{n:02d}",
            **lesson(
                f"Project big {n}",
                short(),
                projects=1,
                sessions=rng.randint(2, 5),
                topic=f"area-{n % 8:02d}" if n % 3 else None,
                weight=rng.choice(["light", "medium", "strong", None]),
                owner_confirmed=day(-n) if n % 7 == 0 else None,
                last_observed=day(-rng.randint(0, 100)),
            ),
        )


def write_digest(data: Path, global_: Path, mode: str, seed: int = 3) -> None:
    """The digest file for the lessons of `global_`: `fresh` (every topic and line), `partial` (some headings,
    some lines, some stale, some fingerprints of another claim), `long-headings` (80 characters each, so the
    heading limit bites), or a damaged file (`broken`, `empty`, `list`, `bad-entries`)."""
    data.mkdir(parents=True, exist_ok=True)
    target = data / digest_lessons.FILE
    damaged = {
        "broken": '{"topics": {"api',
        "empty": '{"topics": {}}',
        "list": "[1, 2]",
        "bad-entries": json.dumps({
            "topics": {
                "api design": {"heading": "two\nlines", "of": "x", "lines": {}},
                "database": {"heading": "ok", "of": "x", "lines": []},
                "solo": 3,
            }
        }),
    }
    if mode in damaged:
        target.write_text(damaged[mode], encoding="utf-8")
        return
    digest_lessons.write(data, _digest_of(global_, mode, seed))


def _digest_of(global_: Path, mode: str, seed: int) -> dict:
    rng = random.Random(seed)
    loaded = records.load_memories(global_, "global")
    topics = digest_lessons.topics_of(loaded, TODAY)
    out: dict = {"topics": {}}
    for topic, found in sorted(topics.items()):
        if mode == "partial" and rng.random() < 0.3:
            continue
        of = fingerprints.heading_print(found)
        if mode == "partial" and rng.random() < 0.2:
            of = "0" * 16  # a heading written for other claims
        heading = (f"Heading about {topic} " + "w" * 80)[
            : 80 if mode == "long-headings" else rng.randint(20, 60)
        ]
        lines = {}
        for m in found:
            if mode == "partial" and rng.random() < 0.3:
                continue
            under = of if not (mode == "partial" and rng.random() < 0.15) else "1" * 16
            lines[m.handle] = {
                "text": f"Digest line for {m.handle}; seen once"
                if rng.random() < 0.3
                else f"Digest line for {m.handle}",
                "of": fingerprints.line_print(m)
                if not (mode == "partial" and rng.random() < 0.15)
                else "2" * 16,
                "under": under,
            }
        out["topics"][topic] = {"heading": heading, "of": of, "lines": lines}
    return out
