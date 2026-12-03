"""`corroborate`: what the background corroboration pass reads and what it does with the groups a model returns.

Pure: no model call, no file write, no subprocess. The command builds on it; this module only decides."""

from __future__ import annotations

import datetime
import hashlib
import json
import logging
import os
import re
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.capture import extract as capture_extract
from memory_cli.memories import model, records, rules
from memory_cli.memories.lifetimes import load_background

if TYPE_CHECKING:
    from collections.abc import Collection, Sequence

    from memory_cli.memories.lifetimes import Lifetimes

logger = logging.getLogger(__name__)

MAX_LESSONS = 150
MAX_GROUPS = 30
FILL_CAP = 30  # lessons one `fill` session is asked about
# automatic fills that may fail to give a lesson a short form before it is left alone
FILL_ATTEMPTS = 2
FILL_FAILURES = 3
REWORD_CAP = 5  # lessons one automatic rewording session is asked about
REWORD_ATTEMPTS = 2  # refused proposals for one version before the step gives up on it


def _memory_folder(path: Path) -> Path | None:
    """The project's memory folder when it exists, else None."""
    try:
        folder = records.memory_folder(path, os.environ)
    except records.LinkUnreachableError as exc:  # skipped, as a project that cannot be read
        logger.warning("project skipped: %s", exc)
        return None
    return folder if folder.is_dir() else None


def counted_projects(registry: Mapping[str, Mapping[str, str]]) -> list[Path]:
    """Registered paths that exist, hold a memory folder and are not under a temporary folder; sorted. Clones
    that resolve to one memory folder (a linked project) are one project: the first path in order stands."""
    paths = {
        Path(raw)
        for entry in registry.values()
        if isinstance(entry, Mapping) and isinstance(raw := entry.get("path"), str) and raw
    }
    found: dict[Path, Path] = {}
    for path in sorted(paths):
        if path.is_dir() and not records.under_temp(path):
            folder = _memory_folder(path)
            if folder is not None:
                found.setdefault(folder.resolve(), path)
    return sorted(found.values())


def project_memories(project: Path) -> list[records.Memory]:
    """The project's memories that its repository does not commit: corroboration never lifts a tracked memory into
    a global one, adds a sighting from it or writes into its file."""
    tracked = records.tracked_memories(project)
    if tracked is None:
        return []
    return [
        m
        for m in records.load_memories(records.memory_folder(project, os.environ), "project")
        if m.handle not in tracked
    ]


@dataclass(frozen=True)
class Lesson:
    id: str  # "g:<handle>" or "p<n>:<handle>": no project name reaches the model
    scope: str  # "project" or "global"
    project: Path | None
    memory: records.Memory


def _readable(m: records.Memory, today: datetime.date, lifetimes: Lifetimes) -> bool:
    if m.error is not None or m.status != "active" or m.origin != "transcript":
        return False
    if records.is_live(m, today):
        return True
    return (
        m.valid_until is not None
        and records.standing(m) == "unconfirmed"
        and 0 < (today - m.valid_until).days <= (lifetimes.of("lapsed") or 0)
    )


def _newest_first(lessons: list[Lesson]) -> list[Lesson]:
    lessons.sort(key=lambda x: x.memory.handle)
    lessons.sort(key=lambda x: x.memory.created or datetime.date.min, reverse=True)
    return lessons


def collect(
    projects: Sequence[Path],
    global_folder: Path | None,
    today: datetime.date,
    lifetimes: Lifetimes | None = None,
) -> list[Lesson]:
    """Active transcript lessons, live or unconfirmed and lapsed for at most the `lapsed` lifetime (60 days
    built-in); a project record with `promote: no` or already linked to a global record is left out. Newest
    first, cut at MAX_LESSONS."""
    global_lifetimes = lifetimes or load_background(os.environ, None, "global")
    out: list[Lesson] = []
    for n, project in enumerate(projects, start=1):
        own = lifetimes or load_background(
            os.environ, records.memory_folder(project, os.environ), "project"
        )  # a project's file is its own
        out.extend(
            Lesson(f"p{n}:{m.handle}", "project", project, m)
            for m in project_memories(project)
            if _readable(m, today, own) and m.promote != "no" and not m.general
        )
    out.extend(
        Lesson(f"g:{m.handle}", "global", None, m)
        for m in records.load_memories(global_folder, "global")
        if _readable(m, today, global_lifetimes)
    )
    return _newest_first(out)[:MAX_LESSONS]


def _reach(lesson: Lesson) -> str:
    return "general" if lesson.scope == "global" else (lesson.memory.reach or "project")


def _encoded(lesson: Lesson) -> str:
    """JSON of what the model is shown plus the sources, so two different lessons never give the same text."""
    m = lesson.memory
    return json.dumps(
        [lesson.id, _reach(lesson), m.claim, m.context, sorted(m.sources)], ensure_ascii=False
    )


def lesson_fingerprint(lesson: Lesson) -> str:
    return hashlib.sha1(_encoded(lesson).encode("utf-8", "replace")).hexdigest()


def fingerprint(lessons: Sequence[Lesson]) -> str:
    """Changes when a lesson appears, goes, gains a source or changes what the model is shown (reach, claim,
    context); not with the order of the lessons."""
    text = json.dumps(sorted(_encoded(x) for x in lessons), ensure_ascii=False)
    return hashlib.sha1(text.encode("utf-8", "replace")).hexdigest()


def _line(text: str | None) -> str:
    return " ".join((text or "").split())


def lesson_lines(lessons: Sequence[Lesson]) -> list[str]:
    r"""`<id>\\t<reach, or "general" for a global record>\\t<claim>\\t<context>`, one line each."""
    return [
        f"{x.id}\t{_reach(x)}\t{_line(x.memory.claim)}\t{_line(x.memory.context)}" for x in lessons
    ]


@dataclass(frozen=True)
class Group:
    ids: list[str]
    claim: str
    context: str


def _group_shape(item: object) -> tuple[list[str], str, str] | None:
    """(ids, claim, context) of an item of the shape {"ids": [str], "claim": str, "context": str (optional)}."""
    if not isinstance(item, dict):
        return None
    ids, claim, context = item.get("ids"), item.get("claim"), item.get("context", "")
    if not isinstance(ids, list) or not ids or not all(isinstance(x, str) for x in ids):
        return None
    if not isinstance(claim, str) or not (context is None or isinstance(context, str)):
        return None
    return ids, claim, context or ""


def _id_problem(ids: list[str], by_id: Mapping[str, Lesson], used: set[str]) -> str | None:
    unknown = [x for x in ids if x not in by_id]
    if unknown:
        return f"unknown id {unknown[0]}"
    if len(set(ids)) != len(ids):
        return "names an id more than once"
    if any(x in used for x in ids):
        return "shares an id with an earlier group"
    return None


def _content_problem(
    ids: list[str], claim: str, by_id: Mapping[str, Lesson], kept: int
) -> str | None:
    if not _line(claim):
        return "empty claim"
    if len(ids) == 1 and (by_id[ids[0]].scope == "global" or _reach(by_id[ids[0]]) != "general"):
        return "one member that is global or of reach project"
    if kept >= MAX_GROUPS:
        return f"more than {MAX_GROUPS} groups"
    return None


def _judge_group(
    item: object, by_id: Mapping[str, Lesson], used: set[str], kept: int
) -> Group | str:
    """The group an item makes, or the reason it is dropped."""
    shape = _group_shape(item)
    if shape is None:
        return "not an object with ids, claim and context"
    ids, claim, context = shape
    why = _id_problem(ids, by_id, used) or _content_problem(ids, claim, by_id, kept)
    return why or Group(ids, _line(claim), _line(context))


def validate_groups(raw: object, lessons: Sequence[Lesson]) -> tuple[list[Group], list[str]]:
    """`raw` is the model's whole answer, {"groups": [...]}; anything else keeps nothing and gives one reason.
    The groups that hold and, for each one dropped, a reason. Dropped: not an object of the shape
    {"ids": [str], "claim": str, "context": str (optional)}, an unknown id, an id repeated inside the group, an id
    of an earlier group, an empty claim, or one member that is global or of reach `project`. At most MAX_GROUPS
    are kept."""
    items = raw.get("groups") if isinstance(raw, dict) else None
    if not isinstance(items, list):
        return [], ["the answer is not an object with a list `groups`"]
    by_id = {x.id: x for x in lessons}
    kept: list[Group] = []
    reasons: list[str] = []
    used: set[str] = set()
    for i, item in enumerate(items, start=1):
        judged = _judge_group(item, by_id, used, len(kept))
        if isinstance(judged, str):
            reasons.append(f"group {i}: {judged}")
            continue
        used.update(judged.ids)
        kept.append(judged)
    return kept, reasons


def verification_lines(groups: Sequence[Group], lessons: Mapping[str, Lesson]) -> list[str]:
    r"""For each group a block for the verifying session: `group <n>`, one `<id>\\t<claim>\\t<context>` line per
    member, then `proposed\\t<claim>\\t<context>`. `<n>` counts from 1."""
    out: list[str] = []
    for n, g in enumerate(groups, start=1):
        out.append(f"group {n}")
        for i in g.ids:
            m = lessons[i].memory
            out.append(f"{i}\t{_line(m.claim)}\t{_line(m.context)}")
        out.append(f"proposed\t{_line(g.claim)}\t{_line(g.context)}")
    return out


_ANSWERS = ("same", "faithful", "general")


def _by_group(items: list, count: int) -> dict[int, list[dict]] | None:
    """The verdicts by the number of the group they name; None when one cannot be placed (it may be a refusal of
    any group)."""
    by_group: dict[int, list[dict]] = {}
    for item in items:
        n = item.get("group") if isinstance(item, dict) else None
        if isinstance(n, bool) or not isinstance(n, int) or not 1 <= n <= count:
            return None
        by_group.setdefault(n, []).append(item)
    return by_group


def _verdict_failures(v: dict, g: Group) -> list[str]:
    failed = []
    reason = v.get("reason")
    if not (isinstance(reason, str) and reason.strip()):
        failed.append("reason is empty or missing")
    for key in _ANSWERS:
        if key == "faithful" and any(i.startswith("g:") for i in g.ids):
            continue  # a group with a global member keeps that record's wording: the proposed claim is not used
        answer = v.get(key, True if key == "same" and len(g.ids) == 1 else None)
        if answer is not True:
            failed.append(f"{key} is not true")
    return failed


def _group_failures(found: list[dict], g: Group) -> list[str]:
    if not found:
        return ["no verdict"]
    if len(found) > 1:
        return ["more than one verdict"]
    return _verdict_failures(found[0], g)


def validate_verdicts(raw: object, groups: Sequence[Group]) -> tuple[list[Group], list[str]]:
    """`raw` is {"verdicts": [{"group": n, "reason": str, "same": bool, "faithful": bool, "general": bool}]}.
    A group is kept only with exactly one verdict naming it, a non-empty reason and all three answers exactly
    `true` (a group of one needs no `same`; a group with a global member needs no `faithful`, because the global
    record's wording stays). Every group not kept gives a reason line; a malformed answer keeps
    nothing. Never raises."""
    items = raw.get("verdicts") if isinstance(raw, dict) else None
    if not isinstance(items, list):
        return [], ["the answer is not an object with a list `verdicts`"]
    by_group = _by_group(items, len(groups))
    if by_group is None:
        return [], ["a verdict does not name an existing group by its number: nothing is kept"]
    kept: list[Group] = []
    reasons: list[str] = []
    for n, g in enumerate(groups, start=1):
        failed = _group_failures(by_group.get(n, []), g)
        if failed:
            reasons.append(f"group {n}: " + "; ".join(failed))
        else:
            kept.append(g)
    return kept, reasons


@dataclass(frozen=True)
class Action:
    """What the pass does for one group; `kind` decides which fields are used.

    merge: `keep`, `drop` (lesson ids, one project), `project`.
    merge_global: `keep`, `drop` (lesson ids of two global records).
    write_global: `claim`, `context`, `record_kind`, `weight`, `entries` (sighting entries, each session once with
        the key of the first project that holds it), `members` (ids of the kept project records that stand for it,
        after merges), `cases` (raw `log` entries of the member records for these sessions).
    sighting: `target` (a global handle; None when the target is this group's write_global), `entry`, `cases` (raw
        `log` entries of the member records for its session).
    cases: `target` (a global handle that already counts the session), `entry`, `cases` (only the raw `log` entries of
        the members that the target lacks).
    link: `member` (lesson id), `project`, `target` (as for sighting)."""

    kind: str
    keep: str | None = None
    drop: str | None = None
    project: Path | None = None
    claim: str | None = None
    context: str | None = None
    record_kind: str | None = None
    weight: str | None = None
    entries: list[str] = field(default_factory=list)
    members: list[str] = field(default_factory=list)
    target: str | None = None
    entry: str | None = None
    member: str | None = None
    cases: list[str] = field(default_factory=list)


def _oldest(lessons: Sequence[Lesson]) -> Lesson:
    return min(lessons, key=lambda x: (x.memory.created or datetime.date.max, x.memory.handle))


def _cases_of(lessons: Sequence[Lesson], sessions: set[str]) -> list[str]:
    """The raw `log` entries of `lessons` whose case is for one of `sessions`, each once, by date (stable): of two
    records' entries for one session and outcome, the earlier is applied first."""
    found = ((e, records.case(e)) for y in lessons for e in y.memory.log)
    wanted = {e: c for e, c in found if c and c.session in sessions}
    return sorted(wanted, key=lambda e: wanted[e].on)


def _project_merges(members: Sequence[Lesson]) -> tuple[list[Action], dict[str, list[Lesson]]]:
    """The merges inside each project, and the lessons each kept project lesson stands for."""
    out: list[Action] = []
    stands: dict[str, list[Lesson]] = {}
    by_project: dict[Path, list[Lesson]] = {}
    for x in members:
        if x.scope == "project" and x.project is not None:
            by_project.setdefault(x.project, []).append(x)
    for project in sorted(by_project):
        same = by_project[project]
        keep = _oldest(same)
        stands[keep.id] = list(same)
        dropped = sorted((x for x in same if x is not keep), key=lambda x: x.id)
        out.extend(
            Action("merge", keep=keep.id, drop=other.id, project=project) for other in dropped
        )
    return out, stands


def _global_merges(members: Sequence[Lesson]) -> tuple[list[Action], Lesson | None]:
    """The merges of the global members, and the one that is kept."""
    globals_ = [x for x in members if x.scope == "global"]
    if not globals_:
        return [], None
    gkeep = _oldest(globals_)
    dropped = sorted((x for x in globals_ if x is not gkeep), key=lambda x: x.id)
    return [Action("merge_global", keep=gkeep.id, drop=other.id) for other in dropped], gkeep


def _first_entries(general: Sequence[Lesson], sess_of: Mapping[str, list[str]]) -> dict[str, str]:
    """session -> sighting entry of the first member, in order, that holds it."""
    first: dict[str, str] = {}
    for x in general:
        key = records.project_key(x.project) if x.project is not None else None
        for s in sess_of[x.id]:
            first.setdefault(s, records.sighting_entry(s, key))
    return first


def _write_global(
    group: Group, general: Sequence[Lesson], held: Sequence[Lesson], first: Mapping[str, str]
) -> Action:
    origin = _oldest(held)
    weights = [y.memory.weight or "medium" for y in held]
    return Action(
        "write_global",
        claim=group.claim,
        context=group.context or None,
        record_kind=origin.memory.kind,
        weight=max(weights, key=records.WEIGHTS.index),
        entries=list(first.values()),
        members=[x.id for x in general],
        cases=_cases_of(held, set(first)),
    )


def _target_actions(
    target: records.Memory, entries: Sequence[str], held: Sequence[Lesson]
) -> list[Action]:
    """A sighting for each entry the target lacks, a `cases` action for an entry it counts but lacks cases of."""
    out: list[Action] = []
    for e in entries:
        key = records.session_key(e) or ""
        carried = _cases_of(held, {key})
        if not records.counted(target, e):
            out.append(Action("sighting", target=target.handle, entry=e, cases=carried))
            continue
        missing = [
            r
            for r in carried
            if (c := records.case(r)) and not records.has_case(target, key, c.outcome)
        ]
        if missing:
            out.append(Action("cases", target=target.handle, entry=e, cases=missing))
    return out


def _general_actions(
    group: Group,
    lessons: Mapping[str, Lesson],
    stands: Mapping[str, list[Lesson]],
    gkeep: Lesson | None,
) -> list[Action]:
    sess_of = {
        k: list(dict.fromkeys(s for y in held for s in records.sessions(y.memory)))
        for k, held in stands.items()
    }
    # a member with no session holds no evidence: it is neither written, sighted nor linked
    general = sorted(
        (
            lessons[k]
            for k, held in stands.items()
            if sess_of[k] and any(_reach(y) == "general" for y in held)
        ),
        key=lambda x: x.id,
    )
    if not general:
        return []
    first = _first_entries(general, sess_of)
    held = [y for x in general for y in stands[x.id]]
    if gkeep is None:
        out = [_write_global(group, general, held, first)]
        handle = None
    else:
        handle = gkeep.memory.handle
        out = _target_actions(gkeep.memory, list(first.values()), held)
    out.extend(Action("link", member=x.id, project=x.project, target=handle) for x in general)
    return out


def actions(group: Group, lessons: Mapping[str, Lesson]) -> list[Action]:
    """The steps for one group, in order: merges inside a project, a merge of global members, then for the
    members of reach `general` left: a write_global unless a global record is the target, one sighting per entry
    the target lacks (a `cases` action for an entry it counts but lacks cases of), one link per project member. A merged record stands for the ones dropped into it: its
    sessions are their union, and it is general when any of them is. Members of reach `project` from different
    projects produce no action. Only a global member of the group is a target: a global record that merely shares
    a session with a member may state another lesson of that session, so a pass that stopped half way may write a
    second global record, which a later pass joins with the first as two global members."""
    members = [lessons[i] for i in group.ids]
    out, stands = _project_merges(members)
    merged, gkeep = _global_merges(members)
    return [*out, *merged, *_general_actions(group, lessons, stands, gkeep)]


def fill_records(
    projects: Sequence[Path], global_folder: Path | None
) -> list[tuple[str, Path | None, records.Memory]]:
    """Every readable record, as (id, project path or None, memory), with the ids of `collect`: `p<n>:<handle>` for
    the n-th project and `g:<handle>` for a global record."""
    out: list[tuple[str, Path | None, records.Memory]] = []
    for n, project in enumerate(projects, start=1):
        out += [
            (f"p{n}:{m.handle}", project, m) for m in project_memories(project) if m.error is None
        ]
    out += [
        (f"g:{m.handle}", None, m)
        for m in records.load_memories(global_folder, "global")
        if m.error is None
    ]
    return out


def fill_key(project: Path | None, handle: str) -> str:
    """The name of a lesson that does not change between runs (the ids of `fill_records` depend on the registry)."""
    return f"g:{handle}" if project is None else f"{records.project_key(project)}:{handle}"


def _fill_wanted(m: records.Memory, today: datetime.date) -> bool:
    """Could load as a rule, is not awaiting triage, and lacks a valid short form or topic."""
    if not rules.eligible(m, today) or m.triage == "pending":
        return False
    return not (records.valid_short(m.short) and records.valid_topic(m.topic))


def _fill_left_alone(m: records.Memory, project: Path | None, attempts: dict) -> bool:
    """The automatic fill's view: a lesson it will not try."""
    if attempt_count(attempts.get(fill_key(project, m.handle)), claim_digest(m)) >= FILL_ATTEMPTS:
        return True
    if project is not None and m.weight == "strong" and m.owner_confirmed is None:
        return True
    return records.valid_short(m.short)


def fill_candidates(
    projects: Sequence[Path],
    global_folder: Path | None,
    today: datetime.date,
    cap: int = FILL_CAP,
    attempts: dict | None = None,
) -> list[tuple[str, records.Memory]]:
    """(id, memory) of the lessons that could load as a rule (`rules.eligible`) and are not awaiting triage, but
    lack a valid short form or topic. The confirmed first, then the most corroborated; at most `cap`.
    With `attempts` (`fill_key` -> {"digest", "count"}), the automatic fill's view: a lesson tried `FILL_ATTEMPTS`
    times on its present claim, a strong project lesson the owner has not confirmed, and a lesson that already has
    a valid short form (it may be one the owner read: the pass never replaces a short form), leave before the cap."""
    found = []
    for i, p, m in fill_records(projects, global_folder):
        if not _fill_wanted(m, today):
            continue
        if attempts is not None and _fill_left_alone(m, p, attempts):
            continue
        found.append((i, m))
    found.sort(
        key=lambda x: (
            x[1].owner_confirmed is None,
            -len(records.projects(x[1])),
            -len(records.sessions(x[1])),
            x[0],
        )
    )
    return found[:cap]


def fill_wont_write(
    m: records.Memory, project: Path | None, attempts: dict, today: datetime.date
) -> bool:
    """True when the automatic fill will not write a short form for this lesson, so only the owner can
    (`mem memory edit --short`). The lesson could load as a rule (`rules.eligible`, not awaiting triage, loads in
    full) and has no valid short form, and: the fill gave up after `FILL_ATTEMPTS` failed fills on its present claim,
    or it is a project lesson the fill never attempts (repository-tracked, see `project_memories`; strong and not
    confirmed by the owner, see `fill_candidates`). `m` is marked by `records.mark_repository`; `project` is the
    project root, None for a global lesson."""
    if not (rules.eligible(m, today) and m.triage != "pending" and m.load != "index"):
        return False
    if records.valid_short(m.short):
        return False
    if attempt_count(attempts.get(fill_key(project, m.handle)), claim_digest(m)) >= FILL_ATTEMPTS:
        return True
    return project is not None and (
        m.from_repository or (m.weight == "strong" and m.owner_confirmed is None)
    )


def attempt_count(entry: object, digest: str) -> int:
    """Attempts stored for a lesson on this claim digest; anything malformed (a bool included) reads as zero."""
    if not isinstance(entry, dict) or entry.get("digest") != digest:
        return 0
    count = entry.get("count")
    return count if isinstance(count, int) and not isinstance(count, bool) else 0


def claim_digest(m: records.Memory) -> str:
    """Identifies the claim as stored, so a proposal for an older wording is never written."""
    return hashlib.sha256((m.claim or "").encode("utf-8", "replace")).hexdigest()


def fill_lines(candidates: Sequence[tuple[str, records.Memory]]) -> str:
    """What the model reads: one block per lesson (id, claim, context), blocks separated by a blank line."""
    blocks = []
    for ident, m in candidates:
        block = [f"id: {ident}", f"claim: {_line(m.claim)}"]
        if _line(m.context):
            block.append(f"context: {_line(m.context)}")
        blocks.append("\n".join(block))
    return "\n\n".join(blocks) + ("\n" if blocks else "")


def fill_problem(short: str, topic: str) -> str | None:
    """Why a proposed short form or topic cannot be applied, in English, or None when both can."""
    found = []
    if not short.strip():
        found.append("short is empty")
    elif short != short.strip():
        found.append("short has spaces at its ends")
    elif len(short.splitlines()) != 1:
        found.append("short must be one line")
    elif not records.valid_short(short):
        found.append(f"short has {len(short)} characters, at most {records.SHORT_LIMIT}")
    if not records.valid_topic(topic):
        found.append("topic must be one or two lowercase words")
    return "; ".join(found) or None


def check_lines(items: Sequence[tuple[str, str, str | None, str]]) -> str:
    """What the checking model reads: (id, claim, context, short) as blocks of one line a field, blank line between."""
    blocks = []
    for ident, claim, context, short in items:
        block = [f"id: {ident}", f"claim: {_line(claim)}"]
        if _line(context):
            block.append(f"context: {_line(context)}")
        block.append(f"short: {_line(short)}")
        blocks.append("\n".join(block))
    return "\n\n".join(blocks) + ("\n" if blocks else "")


def validate_check(payload: object, ids: Sequence[str]) -> dict[str, bool] | None:
    """`payload` is {"verdicts": [{"id", "reason", "faithful"}]}: id -> faithful, where only an exact `true` counts.
    None when the answer is unusable: not an object with a list, or not exactly one verdict for every id asked
    (a verdict for an id not asked is ignored)."""
    verdicts = payload.get("verdicts") if isinstance(payload, dict) else None
    if not isinstance(verdicts, list):
        return None
    seen: dict[str, bool] = {}
    known = set(ids)
    for v in verdicts:
        ident = v.get("id") if isinstance(v, dict) else None
        if not isinstance(ident, str) or ident not in known:
            continue
        if ident in seen:
            return None
        seen[ident] = v.get("faithful") is True
    return seen if len(seen) == len(known) else None


def validate_fill(payload: object, ids: Sequence[str]) -> tuple[dict[str, dict], list[str]]:
    """`payload` is the model's whole answer, {"items": [{"id", "short", "topic"}]}. The items by id, as {"short",
    "topic"} plus a "problem" (see `fill_problem`) when either is invalid: that item keeps the model's text (a
    short cut to 300 characters, a value that is not a string as "") so the owner can repair it. The first item of
    a known id decides. A reason for each dropped item: no usable id, unknown id, repeated id."""
    items = payload.get("items") if isinstance(payload, dict) else None
    if not isinstance(items, list):
        return {}, ["the answer is not an object with a list `items`"]
    known = set(ids)
    kept: dict[str, dict] = {}
    reasons: list[str] = []
    for n, item in enumerate(items, start=1):
        ident = item.get("id") if isinstance(item, dict) else None
        if not isinstance(ident, str):
            reasons.append(f"item {n}: not an object with an id")
        elif ident not in known:
            reasons.append(f"item {n}: unknown id {ident}")
        elif ident in kept:
            reasons.append(f"item {n}: repeats {ident}")
        else:
            short, topic = item.get("short"), item.get("topic")
            short = short if isinstance(short, str) else ""
            topic = topic if isinstance(topic, str) else ""
            problem = fill_problem(short, topic)
            kept[ident] = {
                "short": short[:300],
                "topic": topic,
                **({"problem": problem} if problem else {}),
            }
    return kept, reasons


# --- automatic rewording of a loaded lesson that got worse ---


def reword_key(project: Path | None, handle: str) -> str:
    """The key of a lesson in the rewording's state: the fill's, one per lesson."""
    return fill_key(project, handle)


def _entry(state: Mapping, key: str) -> Mapping:
    lessons = state.get("lessons") if isinstance(state, Mapping) else None
    entry = lessons.get(key) if isinstance(lessons, Mapping) else None
    return entry if isinstance(entry, Mapping) else {}


def _count(entry: Mapping, version: datetime.date) -> int:
    count = entry.get("count")
    if (
        entry.get("version") != version.isoformat()
        or not isinstance(count, int)
        or isinstance(count, bool)
    ):
        return 0
    return count


def reword_open(m: records.Memory, last: datetime.date) -> bool:
    """False when the version dated `last` (the present one) is the pass's own rewording or the one the owner kept.
    Versions are one per day: an owner's version of the same day as `reworded` reads as the pass's own."""
    return m.reworded != last and not (m.reviewed is not None and m.reviewed >= last)


def _loading(
    recs: Sequence[tuple[str, Path | None, records.Memory]],
    project: Path | None,
    today: datetime.date,
) -> set[int]:
    """`id()` of the records that load, or are left out only for the size limit, in the view of `project`."""
    glob = [m for _, p, m in recs if p is None]
    mine = [m for _, p, m in recs if p is not None and p == project]
    choice = rules.choose(mine, glob, today)
    return {id(m) for m in choice.loaded} | {id(m) for m, why in choice.left if why == rules.OVER}


def _reword_skipped(m: records.Memory, entry: Mapping, every: bool) -> bool:
    versions = records.version_list(m)
    if (
        not versions
        or (not every and not records.got_worse(m))
        or not reword_open(m, versions[-1][0])
    ):
        return True
    last = versions[-1][0]
    spent = entry.get("spent") is True and entry.get("version") == last.isoformat()
    return m.reword_failed == last or spent or _count(entry, last) >= REWORD_ATTEMPTS


def reword_candidates(
    projects: Sequence[Path],
    gfolder: Path | None,
    today: datetime.date,
    state: Mapping,
    *,
    every: bool = False,
) -> list[tuple[str, records.Memory]]:
    """(id, memory) of the lessons the automatic rewording may take: loading (or left out only for the size limit
    of the block) in some project's view, got worse, whatever its weight, and not: the pass's own rewording
    (`reworded` is the present version's date), the version the owner kept (`reviewed` on or after it), given up
    on, or spent for the present version (`spent` is a fact about the version its entry names). Most failed on the present version first; at most `REWORD_CAP`.
    With `every`, the lessons that did not get worse are taken too, and there is no cap."""
    recs = fill_records(projects, gfolder)
    found: dict[str, tuple[str, records.Memory]] = {}
    for project in projects or [None]:
        taken = _loading(recs, project, today)
        for i, p, m in recs:
            if id(m) in taken and (p is None or p == project):
                found.setdefault(reword_key(p, m.handle), (i, m))
    out = []
    for key, (i, m) in found.items():
        if not _reword_skipped(m, _entry(state, key), every):
            out.append((i, m))
    out.sort(key=lambda x: (-records.tallies(x[1])[-1].failed, x[0]))
    return out if every else out[:REWORD_CAP]


_SEEN_AGAIN = re.compile(r"Seen again \(([^)]*)\)")


def _failure_signals(body: str) -> list[str]:
    seen: list[str] = []
    for text in (body or "").splitlines():
        found = _SEEN_AGAIN.search(text)
        if (
            found
            and capture_extract.outcome(found.group(1)) == "failed"
            and found.group(1) not in seen
        ):
            seen.append(found.group(1))
    return seen


def reword_blocks(items: Sequence[tuple[str, records.Memory]]) -> str:
    """What the writing session reads: one block per lesson (id, claim, context, each version with its tally, the
    failure signals recorded in the body; never an evidence quote), blank line between."""
    blocks = []
    for ident, m in items:
        block = [f"id: {ident}", f"claim: {_line(m.claim)}"]
        if _line(m.context):
            block.append(f"context: {_line(m.context)}")
        found = records.tallies(m)
        for t in found:
            mark = " (present)" if t is found[-1] else ""
            block.append(
                f"version {t.number} (worked {t.worked}, failed {t.failed}): {_line(t.text)}{mark}"
            )
        signals = _failure_signals(m.body)
        block.append(f"failed after it loaded: {', '.join(signals) if signals else 'not recorded'}")
        blocks.append("\n".join(block))
    return "\n\n".join(blocks) + ("\n" if blocks else "")


def same_text(a: str, b: str) -> bool:
    def norm(x: str) -> str:
        return " ".join(x.lower().split()).strip(" .!;:")

    return norm(a) == norm(b)


def reword_problem(short: str, memory: records.Memory) -> str | None:
    """Why a proposed short form cannot be applied, or None."""
    if not short.strip():
        return "short is empty"
    if short != short.strip():
        return "short has spaces at its ends"
    if len(short.splitlines()) != 1:
        return "short must be one line"
    if not records.valid_short(short):
        return f"short has {len(short)} characters, at most {records.SHORT_LIMIT}"
    if any(same_text(short, text) for _, text in records.version_list(memory)):
        return "same as an earlier wording"
    return None


def _items_of(payload: object) -> list | None:
    listed = payload.get("items") if isinstance(payload, dict) else None
    return listed if isinstance(listed, list) else None


def validate_reword(
    payload: object, items: Sequence[tuple[str, records.Memory]]
) -> dict[str, dict]:
    """The writer's answer {"items": [{"id", "short"}]} as {id: {"short", "problem"}} for the ids asked; an id the
    answer lacks is absent; the first item of an id wins. ValueError when the answer is not an object with a list."""
    listed = _items_of(payload)
    if listed is None:
        raise ValueError("the answer is not an object with a list `items`")
    memories = dict(items)
    out: dict[str, dict] = {}
    for item in listed:
        ident = item.get("id") if isinstance(item, dict) else None
        if not isinstance(ident, str) or ident not in memories or ident in out:
            continue
        short = item.get("short")
        short = short if isinstance(short, str) else ""
        out[ident] = {"short": short[:300], "problem": reword_problem(short, memories[ident])}
    return out


def reword_survivors(
    proposed: Mapping[str, dict], items: Sequence[tuple[str, records.Memory]]
) -> tuple[list[tuple[str, records.Memory, str]], dict[str, str]]:
    """The proposals fit to go to the checking session, as (id, memory, short), and a refusal word for each other
    proposal: `same_text` (an earlier wording), `refused_code` (any other problem, or `short_problems`). An id the writer
    did not answer is in neither."""
    kept: list[tuple[str, records.Memory, str]] = []
    refused: dict[str, str] = {}
    for ident, m in items:
        got = proposed.get(ident)
        if got is None:
            continue
        if got.get("problem") == "same as an earlier wording":
            refused[ident] = "same_text"
        elif got.get("problem") or model.short_problems(m.claim, got["short"]):
            refused[ident] = "refused_code"
        else:
            kept.append((ident, m, got["short"]))
    return kept, refused


def reword_outcome(
    items: Sequence[tuple[str, records.Memory]],
    proposed: Mapping[str, dict],
    accepted: Collection[str],
) -> dict[str, str]:
    """One word per candidate: written, same_text, refused_code, refused_check or no_proposal (the writer's answer has
    no item for it). The step itself adds `changed` and `failed_edit`, which count no attempt."""
    kept, refused = reword_survivors(proposed, items)
    survivors = {ident for ident, _, _ in kept}
    out = {}
    for ident, _ in items:
        if ident in refused:
            out[ident] = refused[ident]
        elif ident in survivors:
            out[ident] = "written" if ident in accepted else "refused_check"
        else:
            out[ident] = "no_proposal"
    return out


def _key_of(m: records.Memory, where: Mapping[str, Path | None], ident: str) -> str:
    """The state key of a lesson: its project is `where[ident]`, else the folder above its `.memory/`."""
    if ident in where:
        return reword_key(where[ident], m.handle)
    return reword_key(None if m.scope == "global" else m.path.parent.parent, m.handle)


def reword_state_after(
    state: Mapping,
    items: Sequence[tuple[str, records.Memory]],
    outcome: Mapping[str, str],
    today: datetime.date,
    where: Mapping[str, Path | None] | None = None,
) -> tuple[dict, list[str]]:
    """The state once the step has run, and the ids to give up on (a `reword_failed` mark): `written` spends the
    version it was written from (the present one of `items`, so an undo leaves the lesson skipped and a newer
    version of the owner's takes it once more; `where` maps each id to its project, which a linked folder's records do not show); a refusal or a missing proposal counts an attempt against its present version (a count for another
    version starts again); `changed` and `failed_edit` change nothing. `state` is not mutated."""
    lessons = {
        k: dict(v) for k, v in (state.get("lessons") or {}).items() if isinstance(v, Mapping)
    }
    new = {**{k: v for k, v in state.items() if k != "lessons"}, "lessons": lessons}
    giveup: list[str] = []
    for ident, m in items:
        word = outcome.get(ident, "no_proposal")
        versions = records.version_list(m)
        if word in {"changed", "failed_edit"} or not versions:
            continue
        key, on = _key_of(m, where or {}, ident), versions[-1][0]
        entry = lessons.get(key, {})
        if word == "written":
            lessons[key] = {"version": on.isoformat(), "count": _count(entry, on), "spent": True}
            continue
        count = _count(entry, on) + 1
        lessons[key] = {
            "version": on.isoformat(),
            "count": count,
            "spent": entry.get("spent") is True,
        }
        if count >= REWORD_ATTEMPTS:
            giveup.append(ident)
    return new, giveup
