"""Writes `cases.json`: what the functions of `memory_cli/corroborate/decide.py` (through `actions`) give for
hand-picked and seeded random lessons, model answers and registries.

`rust/mem-core/tests/corroborate_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 python rust/mem-core/tests/golden/corroborate/generate.py` from
the repository root writes the file; `--check` only compares. Synthetic data only: no store is read.
"""

import argparse
import dataclasses
import datetime
import hashlib
import json
import random
import sys
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[5]
sys.path.insert(0, str(REPO))

from memory_cli.corroborate import decide
from memory_cli.memories import records
from memory_cli.memories.lifetimes import Lifetimes
from memory_cli.memories.model import Memory

OUT = Path(__file__).with_name("cases.json")
TODAY = datetime.date(2026, 12, 18)
RANDOM = random.Random(20261218)

TEXTS = [
    "use tabs",
    "",
    "  spaced \t out \n twice  ",
    "Configuración: añade el índice — ¡ya!",
    "emoji \U0001f600 and \U00020000 outside the plane",
    "quotes \"double\" 'single' back\\slash /",
    "controls \x00\x01\x08\x0b\x0c\r\x1c\x1f\x7f",
    "separators \u2028 \u2029 \x85 \xa0 \u3000 end",
    "e\u0301 decomposed",
]
SESSIONS = [
    "session a",
    "Session  B",
    "session c project 0123456789ab",
    "session c",
    "session d project ffffffffffff",
    "session e project nothex",
    "https://example.org/página",
    "session ñ\U0001f600",
]


def fake(owner, name: str, function):
    """`owner.name` replaced by `function` while the block runs."""
    return mock.patch.object(owner, name, new=function)


def key_of(path: Path) -> str:
    return hashlib.sha1(str(path).encode()).hexdigest()[:12]


def day(back: int | None) -> datetime.date | None:
    return None if back is None else TODAY - datetime.timedelta(days=back)


def memory(handle: str, scope: str = "project", **over) -> Memory:
    base = {
        "scope": scope,
        "handle": handle,
        "kind": "lesson",
        "claim": f"claim of {handle}",
        "created": day(10),
        "observed": 1,
        "status": "active",
        "context": None,
        "valid_until": None,
        "sources": [],
        "body": "",
        "error": None,
        "origin": "transcript",
        "path": None,
    }
    return Memory(**{**base, **over})


def random_log(sources: list[str]) -> list[str]:
    out = []
    for _ in range(RANDOM.choice([0, 0, 1, 2, 4])):
        session = RANDOM.choice(["session a", "session b", "session c", "session d", "session z"])
        out.append(
            f"2026-12-{RANDOM.randint(1, 4):02d} {session} {RANDOM.choice(['worked', 'failed', 'seen'])}"
        )
    if RANDOM.random() < 0.1:
        out.append("2026-13-01 session a worked")
    return out


def random_memory(handle: str, scope: str) -> Memory:
    sources = RANDOM.sample(SESSIONS, RANDOM.choice([0, 1, 1, 2, 3, 5]))
    return memory(
        handle,
        scope,
        kind=RANDOM.choice(["lesson", "pitfall", "decision"]),
        claim=RANDOM.choice(TEXTS),
        context=RANDOM.choice([None, *TEXTS]),
        created=day(RANDOM.choice([None, 0, 1, 1, 2, 30, 738000])),
        sources=sources,
        reach=RANDOM.choice([None, "project", "general", "general"]),
        weight=RANDOM.choice([None, "light", "medium", "strong"]),
        log=random_log(sources),
    )


def shown(m: Memory) -> dict:
    """The fields the Rust test sets on a base record (a date as its ISO text)."""
    out = {}
    for f in dataclasses.fields(Memory):
        value = getattr(m, f.name)
        if f.name in USED and value is not None:
            out[f.name] = value.isoformat() if isinstance(value, datetime.date) else value
    return out


USED = {
    "handle",
    "kind",
    "claim",
    "created",
    "status",
    "context",
    "valid_until",
    "sources",
    "error",
    "promote",
    "origin",
    "reach",
    "weight",
    "owner_confirmed",
    "general",
    "log",
}


def lesson_row(x: decide.Lesson) -> dict:
    return {
        "id": x.id,
        "scope": x.scope,
        "project": None
        if x.project is None
        else {"path": str(x.project), "key": key_of(x.project)},
        "memory": shown(x.memory),
    }


def random_lessons(count: int) -> list[decide.Lesson]:
    out = []
    for i in range(count):
        n = RANDOM.choice([0, 1, 1, 2, 3])
        handle = f"m{RANDOM.randint(0, 9)}-{i}"
        if n == 0:
            out.append(
                decide.Lesson(f"g:{handle}", "global", None, random_memory(handle, "global"))
            )
        else:
            project = Path(["/w/a", "/w/a-b", "/w/a/b"][n - 1])
            m = random_memory(handle, "project")
            out.append(decide.Lesson(f"p{n}:{handle}", "project", project, m))
    return out


def fingerprint_cases() -> list[dict]:
    sets = [[], *[random_lessons(RANDOM.randint(1, 6)) for _ in range(30)]]
    odd = memory(
        "ó\U0001f600",
        "project",
        claim="",
        context="",
        sources=["b", "a", "\U00010000", "\uffff", "B", "á"],
    )
    sets.append([decide.Lesson(f"p1:{odd.handle}", "project", Path("/w/a"), odd)])
    return [
        {
            "lessons": [lesson_row(x) for x in lessons],
            "encoded": [decide._encoded(x) for x in lessons],
            "each": [decide.lesson_fingerprint(x) for x in lessons],
            "all": decide.fingerprint(lessons),
            "lines": decide.lesson_lines(lessons),
        }
        for lessons in sets
    ]


def collect_case(projects: list[tuple], global_memories: list[Memory], lapsed: int | None) -> dict:
    """`projects`: (path, lapsed, memories)."""
    memories = {path: found for path, _, found in projects}
    lifetimes = {path / ".memory": days for path, days, _ in projects}
    with (
        fake(decide, "project_memories", lambda p: memories[p]),
        fake(records, "load_memories", lambda folder, scope: global_memories),
        fake(records, "memory_folder", lambda p, env: p / ".memory"),
        fake(
            decide,
            "load_background",
            lambda env, folder, scope: Lifetimes({"lapsed": lifetimes.get(folder, lapsed)}, {}),
        ),
    ):
        found = decide.collect([path for path, _, _ in projects], None, TODAY)
    return {
        "projects": [
            {
                "path": str(path),
                "key": key_of(path),
                "lapsed": days,
                "memories": [shown(m) for m in ms],
            }
            for path, days, ms in projects
        ],
        "global": [shown(m) for m in global_memories],
        "lapsed": lapsed,
        "lessons": [x.id for x in found],
    }


def collect_cases() -> list[dict]:
    """Every gate of a record, the lapsed window at both ends, ties of date and handle, the cut."""
    gates = [
        memory("plain"),
        memory("broken", error="bad"),
        memory("refuted", status="refuted"),
        memory("web", origin="web"),
        memory("no-origin", origin=None),
        memory("never", promote="no"),
        memory("linked", general="g-1"),
        memory("today", valid_until=day(0)),
        memory("lapsed-1", valid_until=day(1)),
        memory("lapsed-60", valid_until=day(60)),
        memory("lapsed-61", valid_until=day(61)),
        memory("lapsed-established", valid_until=day(1), owner_confirmed=day(5)),
        memory("lapsed-seen", valid_until=day(1), sources=["session a", "session b"]),
        memory("undated", created=None),
        memory("first-day", created=datetime.date(1, 1, 1)),
        memory("á"),
        memory("Z"),
        memory("\U0001f600"),
        memory("\uffff"),
    ]
    global_gates = [
        memory("plain", "global", promote="no", general="g-2"),
        memory("lapsed-7", "global", valid_until=day(7)),
        memory("lapsed-8", "global", valid_until=day(8)),
    ]
    a, b = Path("/w/a"), Path("/w/b")
    out = [
        collect_case([(a, 60, gates), (b, 1, gates)], global_gates, 7),
        collect_case([(a, None, gates)], global_gates, None),
        collect_case([], [], 60),
    ]
    many = [memory(f"m{i:03d}", created=day(i % 3)) for i in range(110)]
    out.append(collect_case([(a, 60, many), (b, 60, many[:45])], global_gates, 60))
    return out


def counted_case(registry: list[str], folders: dict[str, str]) -> dict:
    """`folders`: what each countable path resolves to; a path it lacks does not count."""
    entries = {str(i): {"path": raw} for i, raw in enumerate(registry)}
    with (
        fake(Path, "is_dir", lambda p, **kw: str(p) in folders),
        fake(records, "under_temp", lambda p: False),
        fake(decide, "_memory_folder", lambda p: mock.Mock(resolve=lambda: folders[str(p)])),
    ):
        found = decide.counted_projects(entries)
    return {"registry": registry, "folders": folders, "projects": [str(p) for p in found]}


def counted_cases() -> list[dict]:
    return [
        counted_case(
            ["/w/b", "/w/a-b", "/w/a/b", "/w/a", "/w/a/", "/w//a/./", "", "/w/gone"],
            {"/w/a": "/m/1", "/w/a-b": "/m/2", "/w/a/b": "/m/3", "/w/b": "/m/1"},
        ),
        counted_case(["/w/é", "/w/z", "/w/Z"], {"/w/é": "/m/1", "/w/z": "/m/1", "/w/Z": "/m/1"}),
        counted_case([], {}),
    ]


def tracked_case(tracked: list[str] | None) -> dict:
    handles = ["a", "b", "c"]
    answer = None if tracked is None else frozenset(tracked)
    with (
        fake(records, "tracked_memories", lambda p: answer),
        fake(records, "memory_folder", lambda p, env: p),
        fake(records, "load_memories", lambda folder, scope: [memory(h) for h in handles]),
    ):
        found = decide.project_memories(Path("/w/a"))
    return {"handles": handles, "tracked": tracked, "kept": [m.handle for m in found]}


def tracked_cases() -> list[dict]:
    return [tracked_case(tracked) for tracked in [None, [], ["b"], ["a", "c", "x"]]]


def group_rows(groups: list[decide.Group]) -> list[dict]:
    return [dataclasses.asdict(g) for g in groups]


def group_cases() -> list[dict]:
    lessons = [
        decide.Lesson("g:one", "global", None, memory("one", "global", context="a  b\nc")),
        decide.Lesson("p1:gen", "project", Path("/w/a"), memory("gen", reach="general")),
        decide.Lesson("p1:own", "project", Path("/w/a"), memory("own", reach="project")),
        decide.Lesson("p2:two", "project", Path("/w/b"), memory("two", claim=" x\ty ")),
    ]
    lessons += [
        decide.Lesson(f"p3:n{i}", "project", Path("/w/c"), memory(f"n{i}", reach="general"))
        for i in range(33)
    ]

    def group(*ids, claim="a  claim", **kw):
        return {"ids": list(ids), "claim": claim, **kw}

    items = [
        None,
        [],
        "text",
        3,
        {},
        group(),
        {"ids": "p1:gen", "claim": "x"},
        {"ids": [1], "claim": "x"},
        {"ids": ["p1:gen"]},
        {"ids": ["p1:gen"], "claim": None},
        group("p1:gen", context=5),
        group("p1:gen", context=None),
        group("p1:gen"),
        group("nope", "p1:gen"),
        group("p2:two", "p2:two"),
        group("p2:two", "nope", "nope"),
        group("p2:two", claim=" \n\x1c "),
        group("g:one"),
        group("p1:own"),
        group("g:one", "p2:two", context=" c \n d "),
        group("p1:own", "p2:two"),
    ]
    answers = [
        None,
        [],
        {},
        {"groups": None},
        {"groups": {}},
        {"groups": []},
        {"groups": items},
        {"groups": list(reversed(items))},
        {"groups": [group(f"p3:n{i}") for i in range(33)]},
    ]
    out = []
    for raw in answers:
        kept, reasons = decide.validate_groups(raw, lessons)
        out.append({
            "raw": json.dumps(raw),
            "kept": group_rows(kept),
            "reasons": reasons,
            "lines": decide.verification_lines(kept, {x.id: x for x in lessons}),
        })
    return [{"lessons": [lesson_row(x) for x in lessons], "answers": out}]


def verdict_cases() -> list[dict]:
    groups = [
        decide.Group(["p1:a", "p2:b"], "one", ""),
        decide.Group(["p1:c"], "two", ""),
        decide.Group(["g:d", "p2:e"], "three", ""),
    ]

    def verdict(n, **kw):
        base = {"group": n, "reason": "why", "same": True, "faithful": True, "general": True}
        return {k: v for k, v in {**base, **kw}.items() if v != "absent"}

    good = [verdict(1), verdict(2), verdict(3)]
    lists = [
        good,
        [],
        [verdict(2, same="absent"), verdict(1, same="absent"), verdict(3, faithful="absent")],
        [verdict(2, same=False), verdict(1, faithful=False), verdict(3, faithful=False)],
        [verdict(1, general=1), verdict(2, same=None), verdict(3, general="true")],
        [verdict(1, reason=" \x1c "), verdict(2, reason="absent"), verdict(3, reason=7)],
        [verdict(1), verdict(1), verdict(2, reason="", same="no", general="absent")],
        *[[*good, bad] for bad in [None, "x", {}, verdict(0), verdict(4), verdict(True)]],
        *[[*good, verdict(n)] for n in [1.0, "1", -1, None, 10**30]],
    ]
    answers = [None, [], {}, {"verdicts": {}}, *[{"verdicts": v} for v in lists]]
    out = []
    for raw in answers:
        kept, reasons = decide.validate_verdicts(raw, groups)
        out.append({"raw": json.dumps(raw), "kept": group_rows(kept), "reasons": reasons})
    return [{"groups": group_rows(groups), "answers": out}]


def action_row(a: decide.Action) -> dict:
    row = {k: v for k, v in vars(a).items() if v not in (None, [], "")}
    if "project" in row:
        row["project"] = str(a.project)
    return row


def action_cases() -> list[dict]:
    out = []
    with mock.patch.object(records, "project_key", key_of):
        for _ in range(150):
            lessons = random_lessons(RANDOM.randint(1, 7))
            by_id = {x.id: x for x in lessons}
            ids = RANDOM.sample(list(by_id), RANDOM.randint(1, len(by_id)))
            group = decide.Group(ids, "claim", RANDOM.choice(["", "context"]))
            out.append({
                "lessons": [lesson_row(x) for x in lessons],
                "group": dataclasses.asdict(group),
                "actions": [action_row(a) for a in decide.actions(group, by_id)],
            })
    return out


def build() -> dict:
    return {
        "today": TODAY.isoformat(),
        "fingerprints": fingerprint_cases(),
        "collect": collect_cases(),
        "counted": counted_cases(),
        "tracked": tracked_cases(),
        "groups": group_cases(),
        "verdicts": verdict_cases(),
        "actions": action_cases(),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    # ASCII: a golden with control characters and separators survives any editor and checkout
    text = json.dumps(build(), indent=None, separators=(",", ":")) + "\n"
    if args.check:
        return 0 if OUT.read_text(encoding="utf-8") == text else 1
    OUT.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
