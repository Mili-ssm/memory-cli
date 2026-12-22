"""Writes `cases.json`: what the functions of `memory_cli/corroborate/decide.py` (through `actions`) and the session
command lines of `run.py` give for hand-picked and seeded random lessons, model answers and registries.

`rust/mem-core/tests/corroborate_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 python rust/mem-core/tests/golden/corroborate/generate.py` from
the repository root writes the file; `--check` only compares. Synthetic data only: no store is read.
"""

import argparse
import contextlib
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

from memory_cli.core import runner
from memory_cli.corroborate import decide, run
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
    "body",
    "short",
    "topic",
    "triage",
    "load",
    "versions",
    "released",
    "reviewed",
    "reworded",
    "reword_failed",
    "last_observed",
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


def held_set(handles: list[str] | None) -> frozenset[str] | None:
    return None if handles is None else frozenset(handles)


def collect_case(
    projects: list[tuple],
    global_memories: list[Memory],
    lapsed: int | None,
    tracked: dict[Path, list[str] | None] | None = None,
) -> dict:
    """`projects`: (path, lapsed, memories); `tracked` defaults to no tracked handle."""
    tracked = {**{path: [] for path, _, _ in projects}, **(tracked or {})}
    memories = {path / ".memory": found for path, _, found in projects}
    lifetimes = {path / ".memory": days for path, days, _ in projects}
    with (
        fake(records, "tracked_memories", lambda p: held_set(tracked[p])),
        fake(records, "load_memories", lambda folder, scope: memories.get(folder, global_memories)),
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
                "tracked": tracked[path],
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
    # a tracked memory is never read, and an unknown answer from git drops every one of the project
    pair = [(a, 60, gates), (b, 60, gates)]
    out.append(collect_case(pair, global_gates, 7, {a: ["plain", "Z"], b: None}))
    return out


def counted_case(registry: list[str], folders: dict[str, str], temp: tuple[str, ...] = ()) -> dict:
    """`folders`: what each countable path resolves to; a path it lacks does not count. `temp`: the paths under
    a temporary folder."""
    entries = {str(i): {"path": raw} for i, raw in enumerate(registry)}
    with (
        fake(Path, "is_dir", lambda p, **kw: str(p) in folders),
        fake(records, "under_temp", lambda p: str(p) in temp),
        fake(decide, "_memory_folder", lambda p: mock.Mock(resolve=lambda: folders[str(p)])),
    ):
        found = decide.counted_projects(entries)
    return {
        "registry": registry,
        "temp": list(temp),
        "folders": folders,
        "projects": [str(p) for p in found],
    }


def counted_cases() -> list[dict]:
    return [
        counted_case(
            ["/w/b", "/w/a-b", "/w/a/b", "/w/a", "/w/a/", "/w//a/./", "", "/w/gone"],
            {"/w/a": "/m/1", "/w/a-b": "/m/2", "/w/a/b": "/m/3", "/w/b": "/m/1"},
        ),
        counted_case(["/w/é", "/w/z", "/w/Z"], {"/w/é": "/m/1", "/w/z": "/m/1", "/w/Z": "/m/1"}),
        counted_case([], {}),
        # a temporary copy neither counts nor takes the memory folder from a later clone
        counted_case(["/tmp/a", "/w/b"], {"/tmp/a": "/m/1", "/w/b": "/m/1"}, ("/tmp/a",)),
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


# --- the second half: the fill and the rewording ---

SHORTS = [
    None,
    "",
    "   ",
    " padded ",
    "two\nlines",
    "ends with a break\n",
    "sep\u2028arator",
    "Use tabs.",
    "Always use tabs",
    "x" * 120,
    "x" * 121,
    "é" * 120,
    "\U0001f600" * 121,
    "see https://a.b",
    "see HTTP\u017f://a.b",
    "The owner\u2019s view",
    "can\u2019t fail",
]
SIGNALS = ["owner_correction", "rework", "owner_approval", "unknown", "delegation_failed", ""]


def body_text() -> str:
    lines = [
        RANDOM.choice([
            f"- Seen again ({RANDOM.choice(SIGNALS)}): quote",
            f"Seen again ({RANDOM.choice(SIGNALS)}) Seen again (rework)",
            "Seen again (rework",
            "plain line",
        ])
        for _ in range(RANDOM.choice([0, 0, 1, 3, 5]))
    ]
    return RANDOM.choice(["\n", "\r\n", "\u2028"]).join(lines)


def cased_log() -> list[str]:
    return [
        f"2026-12-{RANDOM.randint(1, 17):02d} session {RANDOM.choice('abcdefg')} "
        f"{RANDOM.choice(['failed', 'failed', 'failed', 'worked', 'seen'])}"
        for _ in range(RANDOM.choice([0, 1, 3, 4, 6, 8]))
    ]


def loaded_memory(handle: str, scope: str) -> Memory:
    """Mostly able to load as a rule, so the fill's and the rewording's gates are reached."""
    short = RANDOM.choice([None, f"short of {handle}", f"short of {handle}", *SHORTS])
    versions = RANDOM.choice([
        [],
        [],
        ["2026-12-01 first wording", f"2026-12-05 short of {handle}"],
        ["2026-12-03 Use tabs."],
        ["not a version", "2026-12-02 one"],
    ])
    return memory(
        handle,
        scope,
        claim=RANDOM.choice([*TEXTS, "it may help", "Always use tabs"]),
        context=RANDOM.choice([None, None, *TEXTS]),
        created=day(RANDOM.choice([None, 17, 30])),
        sources=RANDOM.choice([SESSIONS[:1], SESSIONS[:3], SESSIONS, ["session a", "session z"]]),
        short=short,
        topic=RANDOM.choice([None, "git", "two words", "other", "Bad", "x" * 25]),
        owner_confirmed=RANDOM.choice([None, None, day(3)]),
        weight=RANDOM.choice([None, "light", "strong"]),
        triage=RANDOM.choice([None, None, None, "pending"]),
        load=RANDOM.choice([None, None, None, None, "no", "index"]),
        log=cased_log(),
        versions=versions,
        released=RANDOM.choice([None, day(12)]),
        reviewed=RANDOM.choice([None, None, None, day(17), day(2)]),
        reworded=RANDOM.choice([None, None, None, day(13), day(17)]),
        reword_failed=RANDOM.choice([None, None, None, day(13), day(17)]),
        general=RANDOM.choice([None, None, None, "m:g0", "g1"]),
        body=body_text(),
        error=RANDOM.choice([None] * 12 + ["bad"]),
    )


Store = tuple[list[tuple[Path, list[Memory], "list[str] | None"]], list[Memory]]


def random_tracked() -> list[str] | None:
    return RANDOM.choice([[], [], [], ["m0", "m3", "g0"], ["m1", "m2", "m4", "m5"], None])


def random_store() -> Store:
    projects = [
        (
            Path(path),
            [loaded_memory(f"m{i}", "project") for i in range(RANDOM.choice([0, 3, 8, 16]))],
            random_tracked(),
        )
        for path in ["/w/a", "/w/b"][: RANDOM.choice([0, 1, 2, 2])]
    ]
    return projects, [loaded_memory(f"g{i}", "global") for i in range(RANDOM.choice([0, 2, 6]))]


def store_row(store: Store) -> dict:
    projects, global_memories = store
    return {
        "projects": [
            {"path": str(p), "key": key_of(p), "tracked": t, "memories": [shown(m) for m in ms]}
            for p, ms, t in projects
        ],
        "global": [shown(m) for m in global_memories],
    }


@contextlib.contextmanager
def loaded(store: Store):
    """The store as `decide` reads it; yields the project paths."""
    projects, global_memories = store
    held = {p / ".memory": ms for p, ms, _ in projects}
    tracked = {p: t for p, _, t in projects}
    with (
        fake(records, "tracked_memories", lambda p: held_set(tracked[p])),
        fake(records, "memory_folder", lambda p, env: p / ".memory"),
        fake(records, "load_memories", lambda folder, scope: held.get(folder, global_memories)),
        fake(records, "project_key", key_of),
    ):
        yield [p for p, _, _ in projects]


def random_attempts(store: Store) -> dict:
    projects, global_memories = store
    out = {}
    pairs = [(p, m) for p, ms, _ in projects for m in ms] + [(None, m) for m in global_memories]
    for p, m in pairs:
        if RANDOM.random() < 0.5:
            key = f"g:{m.handle}" if p is None else f"{key_of(p)}:{m.handle}"
            out[key] = odd_entry(decide.claim_digest(m))
    return out


def odd_entry(digest: str) -> object:
    return RANDOM.choice([
        {"digest": digest, "count": RANDOM.choice([0, 1, 2, 3, -5, True, False, 2.0, "2", None])},
        {"digest": digest, "count": 2},
        {"digest": "stale", "count": 9},
        {"digest": digest},
        {"count": 2},
        None,
        [digest, 2],
        "2",
    ])


def fill_cases() -> list[dict]:
    out = []
    for _ in range(20):
        store = random_store()
        attempts = random_attempts(store)
        with loaded(store) as paths:
            found = decide.fill_records(paths, None)
            candidates = decide.fill_candidates(paths, None, TODAY, 100)
            automatic = decide.fill_candidates(paths, None, TODAY, 100, attempts)
            capped = decide.fill_candidates(paths, None, TODAY, 2, attempts)
            out.append({
                "store": store_row(store),
                "attempts": attempts,
                "records": [[i, None if p is None else str(p)] for i, p, _ in found],
                "keys": [decide.fill_key(p, m.handle) for _, p, m in found],
                "reword_keys": [decide.reword_key(p, m.handle) for _, p, m in found],
                "digests": [decide.claim_digest(m) for _, _, m in found],
                "candidates": [i for i, _ in candidates],
                "automatic": [i for i, _ in automatic],
                "capped": [i for i, _ in capped],
                "wont_write": [decide.fill_wont_write(m, p, attempts, TODAY) for _, p, m in found],
                "lines": decide.fill_lines(candidates),
            })
    return out


def attempt_cases() -> list[dict]:
    entries = [
        None,
        3,
        "text",
        [],
        {},
        {"digest": "d"},
        {"count": 2},
        {"digest": "e", "count": 2},
        {"digest": 1, "count": 2},
        *[
            {"digest": "d", "count": c}
            for c in [0, 1, 2, 7, -5, True, False, None, "2", 2.0, 2.5, [2], 2**62]
        ],
    ]
    return [{"entry": e, "count": decide.attempt_count(e, "d")} for e in entries]


def answer_row(raw: object) -> str:
    return json.dumps(raw)


def check_cases() -> dict:
    ids = ["a", "b"]

    def verdict(ident, faithful: object = True):
        return {"id": ident, "faithful": faithful, "reason": "why"}

    lists = [
        [verdict("a"), verdict("b")],
        [verdict("b", False), verdict("a", 1)],
        [verdict("a", "true"), {"id": "b"}],
        [verdict("a")],
        [verdict("a"), verdict("a"), verdict("b")],
        [verdict("a"), verdict("b"), verdict("z"), verdict("z"), None, 3, "x", {}, verdict(1)],
        [],
    ]
    raws = [None, [], {}, {"verdicts": {}}, *[{"verdicts": v} for v in lists]]
    items = [
        ("a", "a  claim\n", None, "a short"),
        ("b", "", " ", " two\tspaces "),
        ("c", "claim", "con\u2028text", ""),
    ]
    return {
        "ids": ids,
        "validate": [{"raw": answer_row(r), "seen": decide.validate_check(r, ids)} for r in raws],
        "none_asked": decide.validate_check({"verdicts": [verdict("a")]}, []),
        "items": items,
        "lines": decide.check_lines(items),
        "no_lines": decide.check_lines([]),
    }


def fill_answer_cases() -> dict:
    ids = [f"i{n}" for n in range(len(SHORTS) + 6)]
    texts = [s for s in SHORTS if s is not None]
    topics = ["git", "two words", "three word topic", "other", "", "Bad", "a-1", "x" * 25, " git"]
    problems = [
        {"short": s, "topic": t, "problem": decide.fill_problem(s, t)}
        for s in [*texts, "  x\n", "x" * 301]
        for t in topics
    ]
    items: list[object] = [
        {"id": i, "short": s, "topic": RANDOM.choice(topics)}
        for i, s in zip(ids, SHORTS, strict=False)
    ]
    items += [
        {"id": ids[-1], "short": 5, "topic": True},
        {"id": ids[-2]},
        {"id": ids[-3], "short": "é" * 400, "topic": None},
        {"id": ids[0], "short": "again", "topic": "git"},
        {"id": "nope", "short": "x", "topic": "git"},
        {"id": 1},
        {"id": None},
        {"short": "x"},
        None,
        "text",
        [],
    ]
    raws = [None, [], {}, {"items": {}}, {"items": []}, {"items": items}]
    out = []
    for raw in raws:
        kept, reasons = decide.validate_fill(raw, ids)
        out.append({"raw": answer_row(raw), "kept": list(kept.items()), "reasons": reasons})
    return {"ids": ids, "problems": problems, "validate": out}


def reword_answer_cases() -> list[dict]:
    out = []
    wordings = [
        *[s for s in SHORTS if s is not None],
        "  first WORDING!; ",
        "First   wording",
        "a new wording",
        "it helps",
        "it may help",
        "never fails",
        "x" * 400,
        "\u039f\u0394\u039f\u03a3.",
    ]
    for n in range(24):
        items = []
        for i in range(RANDOM.randint(0, 6)):
            m = loaded_memory(f"m{i}", RANDOM.choice(["project", "global"]))
            if n % 3 == 0:
                m = dataclasses.replace(m, versions=["2026-12-01 first wording"])
            items.append((f"p1:m{i}", m))
        listed: list[object] = [
            {"id": i, "short": RANDOM.choice(wordings)} for i, _ in items if RANDOM.random() < 0.85
        ]
        listed += RANDOM.sample(
            [None, 3, {}, {"id": 1}, {"id": "nope", "short": "x"}, {"id": "p1:m0", "short": 4},
             {"id": "p1:m1"}, {"id": "p1:m0", "short": "second"}],
            RANDOM.randint(0, 4),
        )  # fmt: skip
        RANDOM.shuffle(listed)
        raw = {"items": listed}
        proposed = decide.validate_reword(raw, items)
        kept, refused = decide.reword_survivors(proposed, items)
        accepted = [i for i, _, _ in kept if RANDOM.random() < 0.5]
        out.append({
            "items": [[i, m.scope, shown(m)] for i, m in items],
            "raw": answer_row(raw),
            "proposed": [{"id": i, **p} for i, p in proposed.items()],
            "kept": [[i, s] for i, _, s in kept],
            "refused": list(refused.items()),
            "accepted": accepted,
            "outcome": list(decide.reword_outcome(items, proposed, accepted).items()),
            "blocks": decide.reword_blocks(items),
        })
    return out


def bad_reword_answers() -> list[str]:
    out = []
    for raw in [None, [], {}, {"items": {}}, {"items": "x"}, {"verdicts": []}]:
        try:
            decide.validate_reword(raw, [])
        except ValueError:
            out.append(answer_row(raw))
    return out


def same_cases() -> list[dict]:
    pairs = [
        ("Use tabs.", " use   TABS !; "),
        ("Use tabs", "Use tab"),
        ("ΟΔΟΣ", "οδος"),
        ("İ", "i"),
        ("a\u3000b", "a b"),
        ("a.", "a?"),
        (":a:", "a"),
        ("", " .!"),
    ]
    return [{"a": a, "b": b, "same": decide.same_text(a, b)} for a, b in pairs]


def reword_entry(versions: list[str]) -> object:
    version = RANDOM.choice([*versions, "2026-12-05", "2026-12-01"])
    return RANDOM.choice([
        {
            "version": version,
            "count": RANDOM.choice([0, 1, 1, 2, -3, True, 2.0, "2", None]),
            "spent": RANDOM.choice([True, False, False, 1, "true", None]),
        },
        {"version": version, "count": 1, "spent": False, "extra": 1.5},
        {"version": version},
        {"version": 20261205, "count": 2, "spent": True},
        {},
        None,
        [version],
        "x",
    ])


def random_state(keys: list[tuple[str, list[str]]]) -> dict:
    lessons = {k: reword_entry(v) for k, v in keys if RANDOM.random() < 0.5}
    lessons["other:key"] = {"version": "2026-01-01", "count": 1, "spent": True}
    state = {"first": [1, None], "lessons": lessons, "last": "é"}
    return RANDOM.choice([state, state, state, {}, {"lessons": None}, {"lessons": {}, "x": 1}])


def reword_cases() -> list[dict]:
    out = []
    for _ in range(30):
        store = random_store()
        with loaded(store) as paths:
            found = decide.fill_records(paths, None)
            keys = [
                (
                    decide.reword_key(p, m.handle),
                    [v[0].isoformat() for v in records.version_list(m)],
                )
                for _, p, m in found
            ]
            state = random_state(keys)
            out.append({
                "store": store_row(store),
                "state": json.dumps(state),
                "candidates": [i for i, _ in decide.reword_candidates(paths, None, TODAY, state)],
                "every": [
                    i for i, _ in decide.reword_candidates(paths, None, TODAY, state, every=True)
                ],
                "open": [
                    [decide.reword_open(m, TODAY - datetime.timedelta(back)) for back in (0, 2, 17)]
                    for _, _, m in found
                ],
            })
    return out


def state_after_items() -> tuple[list, dict, list, list]:
    """(items, where, rows for Rust, the state keys with their versions) of one step."""
    items, where, rows, keys = [], {}, [], []
    for i in range(RANDOM.randint(0, 5)):
        scope = RANDOM.choice(["project", "global"])
        m = loaded_memory(f"m{i}", scope)
        folder = Path(f"/w/{RANDOM.choice('ab')}")
        path = folder / ".memory" / f"m{i}.md"
        m = dataclasses.replace(m, path=path)
        ident = f"x{i}"
        items.append((ident, m))
        known = RANDOM.choice(["absent", "none", "other"])
        if known != "absent":
            where[ident] = None if known == "none" else Path("/w/c")
        project = where.get(ident, None if scope == "global" else folder)
        keys.append((
            f"g:m{i}" if project is None else f"{key_of(project)}:m{i}",
            [v[0].isoformat() for v in records.version_list(m)],
        ))
        rows.append([ident, scope, shown(m), str(path)])
    return items, where, rows, keys


def state_after_cases() -> list[dict]:
    words = ["written", "same_text", "refused_code", "refused_check", "no_proposal", "changed",
             "failed_edit"]  # fmt: skip
    out = []
    for _ in range(50):
        items, where, rows, keys = state_after_items()
        state = random_state(keys)
        outcome = {i: RANDOM.choice(words) for i, _ in items if RANDOM.random() < 0.85}
        before = json.dumps(state)
        with fake(records, "project_key", key_of):
            new, giveup = decide.reword_state_after(state, items, outcome, TODAY, where)
        assert before == json.dumps(state)
        out.append({
            "items": rows,
            "where": {k: None if v is None else str(v) for k, v in where.items()},
            "keys": {str(p): key_of(p) for p in map(Path, ["/w/a", "/w/b", "/w/c"])},
            "state": before,
            "outcome": list(outcome.items()),
            "new": json.dumps(new),
            "giveup": giveup,
        })
    return out


def session_cases() -> list:
    """The command lines of the sessions: Claude's, and Codex's with the prompt it reads on stdin."""
    out = []
    for model, budget, brief in (("haiku", 0.5, "Read x.\nWrite y."), ("sonnet", 1 / 3, "é {0}")):
        work, settings = Path("/w/run 1/propose"), Path("/w/run 1/settings.json")
        limits = run.SessionLimits(model, budget)
        spec = run.session_spec("claude", work, brief, settings, limits)
        prompt = f"{brief}\n\n{run.CODEX_IO_ADDENDUM}"
        out.append({
            "brief": brief,
            "model": model,
            "budget": budget,
            "work": str(work),
            "settings": str(settings),
            "claude": run.session_cmd("claude", work, brief, settings, limits),
            "codex": runner.codex_command(spec, "codex", work, writes=True),
            "codex_prompt": prompt,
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
        "fill": fill_cases(),
        "attempts": attempt_cases(),
        "check": check_cases(),
        "fill_answers": fill_answer_cases(),
        "reword": reword_cases(),
        "reword_answers": reword_answer_cases(),
        "bad_reword_answers": bad_reword_answers(),
        "same": same_cases(),
        "state_after": state_after_cases(),
        "sessions": session_cases(),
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
