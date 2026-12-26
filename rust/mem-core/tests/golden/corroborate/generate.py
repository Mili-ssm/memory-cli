"""Writes `cases.json`: what the functions of `memory_cli/corroborate/decide.py` (through `actions`) and the session
command lines of `run.py` give for hand-picked lessons, model answers and registries.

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


def project_lesson(n: int, handle: str, **over) -> decide.Lesson:
    """A lesson of the n-th project."""
    project = Path(["/w/a", "/w/a-b", "/w/a/b"][n - 1])
    return decide.Lesson(f"p{n}:{handle}", "project", project, memory(handle, "project", **over))


def global_lesson(handle: str, **over) -> decide.Lesson:
    return decide.Lesson(f"g:{handle}", "global", None, memory(handle, "global", **over))


def every_field() -> list[decide.Lesson]:
    """One lesson per text, the other fields the model is shown varying with it."""
    contexts = [None, *TEXTS]
    out = []
    for i, text in enumerate(TEXTS):
        over = {
            "claim": text,
            "context": contexts[(i + 1) % len(contexts)],
            "sources": SESSIONS[i % 3 : i % 3 + [0, 1, 2, 3, 5][i % 5]],
            "reach": [None, "project", "general"][i % 3],
        }
        lesson = (
            global_lesson if i % 4 == 0 else lambda h, n=1 + i % 3, **kw: project_lesson(n, h, **kw)
        )
        out.append(lesson(f"t{i}", **over))
    return out


def fingerprint_cases() -> list[dict]:
    odd = project_lesson(
        1,
        "ó\U0001f600",
        claim="",
        context="",
        sources=["b", "a", "\U00010000", "\uffff", "B", "á"],
    )
    sets = [[], every_field(), list(reversed(every_field())), [odd]]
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


def action_sets() -> list[tuple[list[decide.Lesson], str]]:
    """(the members of one group, the group's context)."""
    a, b, c = "session a", "session b", "session c"
    key = key_of(Path("/w/a"))

    def general(n, handle, *sources, **over):
        return project_lesson(n, handle, reach="general", sources=list(sources), **over)

    log = [
        "2026-12-02 session a worked",
        "2026-13-01 session a worked",
        "2026-12-01 session a failed",
        "2026-12-02 session b seen",
        "2026-12-01 session z worked",
    ]
    return [
        # one project: the oldest stays, a tie by handle, an undated record never
        (
            [
                project_lesson(1, "new", created=day(1)),
                project_lesson(1, "old-b", created=day(9)),
                project_lesson(1, "old-a", created=day(9)),
                project_lesson(1, "undated", created=None),
            ],
            "context",
        ),
        # two projects of general reach: one global record from both
        (
            [
                general(2, "two", b, c, weight="strong", created=day(2)),
                general(1, "one", a, b, weight="light", kind="pitfall", created=day(20), log=log),
            ],
            "",
        ),
        ([project_lesson(1, "own", sources=[a]), project_lesson(2, "other", sources=[b])], ""),
        # a member with no session holds no evidence
        ([general(1, "bare"), general(2, "seen", a)], "context"),
        ([general(1, "bare"), general(2, "bare-too")], ""),
        # a merged record is general when one dropped into it is, and holds the union of the sessions
        (
            [
                project_lesson(1, "kept", sources=[a], created=day(30)),
                general(1, "dropped", b, created=day(3), weight="strong", log=log),
            ],
            "",
        ),
        # a global target: a sighting it lacks, a case it lacks of one it counts, and nothing new
        (
            [
                global_lesson(
                    "target",
                    sources=[f"{a} project {key}", b, f"{c} project {key}"],
                    log=["2026-12-02 session a worked", "2026-12-03 session c worked"],
                ),
                general(
                    1,
                    "carries",
                    a,
                    b,
                    c,
                    "session d",
                    log=[
                        "2026-12-02 session a worked",
                        "2026-12-04 session a failed",
                        "2026-12-05 session c seen",
                        "2026-12-06 session d failed",
                    ],
                ),
            ],
            "",
        ),
        # the target counts the session but under no project, the member under one
        ([global_lesson("flat", sources=[a]), general(1, "keyed", a)], ""),
        (
            [
                global_lesson("late", created=day(1)),
                global_lesson("early", created=day(5), sources=[a]),
                global_lesson("middle", created=day(3)),
                general(1, "linked", a),
                project_lesson(2, "stays", sources=[b]),
            ],
            "context",
        ),
        ([global_lesson("x"), global_lesson("y")], ""),
        ([general(3, "alone", c, a)], ""),
    ]


def action_cases() -> list[dict]:
    out = []
    with mock.patch.object(records, "project_key", key_of):
        for lessons, context in action_sets():
            by_id = {x.id: x for x in lessons}
            group = decide.Group(list(by_id), "claim", context)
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


FAILED = [
    "2026-12-06 session a failed",
    "2026-12-07 session b failed",
    "2026-12-08 session c failed",
]
TWO_VERSIONS = ["2026-12-01 first wording", "2026-12-05 Use tabs."]
BODY_LINES = [
    "- Seen again (rework): quote",
    "Seen again (delegation_failed)\u2028Seen again (rework)",
    "- Seen again (owner_approval): quote",
    "Seen again (unknown) Seen again (owner_correction)",
    "Seen again (owner_correction)",
    "Seen again (rework",
    "plain line",
]
BODY = "\r\n".join(BODY_LINES)

Store = tuple[list[tuple[Path, list[Memory], "list[str] | None"]], list[Memory]]


def loaded_memory(handle: str, scope: str = "project", **over) -> Memory:
    """Able to load as a rule, with a short form and no topic, unless `over` says otherwise."""
    base = {
        "claim": "Always use tabs",
        "created": day(30),
        "sources": SESSIONS[:3],
        "short": f"short of {handle}",
        "owner_confirmed": day(3),
    }
    return memory(handle, scope, **{**base, **over})


def fill_stores() -> list[tuple[Store, dict]]:
    """(store, attempts of the automatic fill)."""
    lack = [
        loaded_memory(
            f"s{i:02d}", short=short, context=TEXTS[i % len(TEXTS)], claim=TEXTS[i % len(TEXTS)]
        )
        for i, short in enumerate(SHORTS)
    ]
    project = [
        *lack,
        loaded_memory("no-topic"),
        loaded_memory("bad-topic", short=None, topic="Bad"),
        loaded_memory("other-topic", topic="other"),
        loaded_memory("complete", topic="two words"),
        loaded_memory("unconfirmed", short=None, owner_confirmed=None, sources=SESSIONS[:1]),
        loaded_memory(
            "strong", short=None, weight="strong", owner_confirmed=None, sources=SESSIONS
        ),
        loaded_memory("strong-confirmed", short=None, weight="strong"),
        loaded_memory("index", short=None, load="index"),
        loaded_memory("never", short=None, load="no"),
        loaded_memory("pending", short=None, triage="pending"),
        loaded_memory("broken", short=None, error="bad"),
        loaded_memory("tracked", short=None),
        loaded_memory("tried", short=None),
        loaded_memory("tried-once", short=None),
        loaded_memory("tried-before", short=None),
        loaded_memory(
            "two-projects",
            short=None,
            sources=["session c project 0123456789ab", "session d project ffffffffffff"],
        ),
        loaded_memory("Z", short=None, owner_confirmed=None, sources=SESSIONS),
    ]
    global_ = [
        loaded_memory("plain", "global", short=None),
        loaded_memory("tried", "global", short=None),
        loaded_memory("seen", "global", short=None, owner_confirmed=None, sources=SESSIONS),
    ]
    a, b = Path("/w/a"), Path("/w/b")
    attempts = {
        f"{key_of(a)}:tried": {"digest": decide.claim_digest(project[0 - 6]), "count": 2},
        f"{key_of(a)}:tried-once": {"digest": decide.claim_digest(project[0 - 6]), "count": 1},
        f"{key_of(a)}:tried-before": {"digest": "stale", "count": 9},
        "g:tried": {"digest": decide.claim_digest(global_[1]), "count": 3},
    }
    first = ([(a, project, ["tracked"]), (b, [loaded_memory("hidden", short=None)], None)], global_)
    return [(first, attempts), (([], []), {})]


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


def fill_cases() -> list[dict]:
    out = []
    for store, attempts in fill_stores():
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
        {"id": i, "short": s, "topic": topics[n % len(topics)]}
        for n, (i, s) in enumerate(zip(ids, SHORTS, strict=False))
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
    held = [
        worse("m0", claim="it may help"),
        worse("m1", "global"),
        worse("m2", versions=["2026-12-01 first wording"], context="con\ntext", body=""),
        worse("m3", versions=[], short=None),
        worse("m4"),
    ]
    items = [(f"p1:{m.handle}", m) for m in held]
    odd = [None, 3, {}, {"id": 1}, {"id": "nope", "short": "x"}]
    for n in range(0, len(wordings), len(items)):
        listed: list[object] = [
            {"id": i, "short": short} for (i, _), short in zip(items, wordings[n:], strict=False)
        ]
        listed = [*odd, *listed[1:], listed[0], {"id": "p1:m1", "short": "second"}]
        raw = {"items": listed}
        out.append(reword_answer(items, raw, lambda kept: [i for i, _, _ in kept[::2]]))
    wrong = {"items": [{"id": "p1:m0", "short": 4}, {"id": "p1:m1"}]}
    out += [
        reword_answer(items, wrong, lambda kept: []),
        reword_answer([], {"items": []}, lambda kept: []),
    ]
    return out


def reword_answer(items: list, raw: dict, accept) -> dict:
    proposed = decide.validate_reword(raw, items)
    kept, refused = decide.reword_survivors(proposed, items)
    accepted = accept(kept)
    return {
        "items": [[i, m.scope, shown(m)] for i, m in items],
        "raw": answer_row(raw),
        "proposed": [{"id": i, **p} for i, p in proposed.items()],
        "kept": [[i, s] for i, _, s in kept],
        "refused": list(refused.items()),
        "accepted": accepted,
        "outcome": list(decide.reword_outcome(items, proposed, accepted).items()),
        "blocks": decide.reword_blocks(items),
    }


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


def worse(handle: str, scope: str = "project", **over) -> Memory:
    """Loaded, and worse since its present wording."""
    base = {"versions": TWO_VERSIONS, "log": FAILED, "short": "Use tabs.", "body": BODY}
    return loaded_memory(handle, scope, **{**base, **over})


def reword_stores() -> list[tuple[Store, dict]]:
    """(store, state of the step)."""
    a, b = Path("/w/a"), Path("/w/b")
    more = [*FAILED, "2026-12-09 session d failed", "2026-12-10 session e failed"]
    last = datetime.date(2026, 12, 5)
    project = [
        worse("plain"),
        worse("most", log=more),
        worse("fine", log=["2026-12-06 session a worked"]),
        worse("seen", log=[x.replace("failed", "seen") for x in FAILED]),
        worse("own", reworded=last),
        worse("kept", reviewed=last),
        worse("kept-before", reviewed=day(17)),
        worse("given-up", reword_failed=last),
        worse("spent"),
        worse("spent-before"),
        worse("twice"),
        worse("once"),
        worse("odd-count"),
        worse("odd-entry"),
        worse("unversioned", versions=[], released=day(12)),
        worse("no-short", versions=[], short=None),
        worse("never", load="no"),
        worse("twin", general="m:twin-global"),
        worse("broken", error="bad"),
        worse("pending", triage="pending"),
        worse("index", load="index"),
        worse(
            "sighted",
            owner_confirmed=None,
            short="Use tabs; seen once",
            last_observed=day(2),
            log=[],
        ),
        worse("sighted-bare", owner_confirmed=None, log=[]),
        worse("bad-versions", versions=[3, "not a version", "2026-13-01 x", *TWO_VERSIONS]),
    ]
    global_ = [worse("twin-global", "global"), worse("glob", "global", owner_confirmed=day(2))]
    key = key_of(a)

    def entry(count, spent=False, version="2026-12-05"):
        return {"version": version, "count": count, "spent": spent}

    state = {
        "first": [1, None],
        "lessons": {
            f"{key}:spent": entry(0, True),
            f"{key}:spent-before": entry(2, True, "2026-12-01"),
            f"{key}:twice": entry(2),
            f"{key}:once": entry(1, "true"),
            f"{key}:odd-count": entry("2", 1),
            f"{key}:odd-entry": ["2026-12-05"],
            "g:glob": entry(True),
            "other:key": entry(1, True, "2026-01-01"),
        },
        "last": "é",
    }
    one = ([(a, project, []), (b, [worse("second")], [])], global_)
    few = ([(a, [worse("plain"), worse("most", log=more)], [])], [])
    only_global = ([], global_)
    return [
        (one, state),
        (few, {}),
        (only_global, {"lessons": None}),
        (few, {"lessons": {}, "x": 1}),
    ]


def reword_cases() -> list[dict]:
    out = []
    for store, state in reword_stores():
        with loaded(store) as paths:
            found = decide.fill_records(paths, None)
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


def state_after_sets() -> list[tuple[list, dict, dict, list]]:
    """(items as (scope, folder, memory), where, state, outcome per item) of one step."""

    def item(handle, scope="project", folder="a", **over):
        path = Path(f"/w/{folder}") / ".memory" / f"{handle}.md"
        return (scope, dataclasses.replace(worse(handle, scope, **over), path=path))

    words = ["written", "same_text", "refused_code", "refused_check", "no_proposal", "changed",
             "failed_edit"]  # fmt: skip
    every = [item(f"m{i}", folder="ab"[i % 2]) for i in range(len(words))]
    a = key_of(Path("/w/a"))

    def entry(count, spent=False, version="2026-12-05"):
        return {"version": version, "count": count, "spent": spent}

    counted = [
        item("again"),
        item("newer"),
        item("done"),
        item("global", "global"),
        item("moved"),
        item("unnamed"),
        item("unversioned", versions=[], short=None),
        item("unanswered"),
    ]
    state = {
        "first": [1, None],
        "lessons": {
            f"{a}:again": entry(1, "true"),
            f"{a}:newer": entry(5, True, "2026-12-01"),
            f"{a}:done": entry(1, True),
            "g:global": entry("2"),
            "other:key": entry(1),
            "not:a-map": [1],
        },
        "last": "é",
    }
    where = {"x3": None, "x4": Path("/w/c"), "x5": None}
    outcomes = ["refused_code", "refused_check", "written", "same_text", "no_proposal", "written",
                "refused_code", None]  # fmt: skip
    return [
        (every, {}, {}, words),
        (counted, where, state, outcomes),
        (every, {}, {"lessons": None}, words),
        ([], {}, {"lessons": {}, "x": 1}, []),
    ]


def state_after_cases() -> list[dict]:
    out = []
    for held, where, state, words in state_after_sets():
        items = [(f"x{i}", m) for i, (_, m) in enumerate(held)]
        outcome = {f"x{i}": word for i, word in enumerate(words) if word is not None}
        before = json.dumps(state)
        with fake(records, "project_key", key_of):
            new, giveup = decide.reword_state_after(state, items, outcome, TODAY, where)
        assert before == json.dumps(state)
        out.append({
            "items": [[f"x{i}", scope, shown(m), str(m.path)] for i, (scope, m) in enumerate(held)],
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
