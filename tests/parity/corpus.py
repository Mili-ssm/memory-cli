"""A deterministic store of records for the Rust port's parity checks (docs/record-contract.md).

`build(root)` writes into `root`: the `tests/fixtures/valid` hub, notes written through `commands.edit.new_note`,
syntheses through `syntheses.edit.render_new`, memories through `memories.write` (`root/memories`), and the
hand-written edge cases. Fixed dates, no clock, no randomness, invented content. Run: `python -m tests.parity.corpus OUT_DIR`.

Which file came from where is told by `classify`: `fixture` (copied), `edge` (hand-written, stem starts with `edge-`),
`updated` (memory only: written then changed by `write.update`, stem starts with `updated-`) or `written` (a pure
engine write: re-rendering it with the writer's emitter gives its bytes back).
"""

from __future__ import annotations

import argparse
import datetime
import os
import shutil
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

ENGINE = Path(__file__).resolve().parents[2]  # the repository root: it holds `memory_cli/`
if str(ENGINE) not in sys.path:
    sys.path.insert(0, str(ENGINE))


from memory_cli.commands import edit
from memory_cli.memories import write
from memory_cli.memories.model import KINDS, ORIGINS, OUTCOMES, REACHES, WEIGHTS
from memory_cli.notes import index as note_index
from memory_cli.syntheses import edit as synthesis_edit

if TYPE_CHECKING:
    from collections.abc import Callable

    from memory_cli.memories.model import Memory

TODAY = datetime.date(2026, 12, 5)
LATER = datetime.date(2026, 12, 6)
FIXTURE = ENGINE / "tests" / "fixtures" / "valid"
TEMPLATES = ENGINE / "memory_cli" / "templates"
MEMORIES = "memories"
SYNTHESES = "syntheses"
EDGE = "edge-"
UPDATED = "updated-"
SESSION = "session s1"
SESSION_PROJECT = "session s2 project 0123456789ab"

# Awkward strings every emitter must quote or keep: YAML 1.1 words, date-likes, indicators, unicode, long lines.
AWKWARD = {
    "yes": "yes",
    "no": "no",
    "on": "on",
    "date": "2026-11-17",
    "number": "1234",
    "null": "null",
    "colon": 'He said: "go" # not a comment',
    "quote": "It's a 'quoted' claim",
    "hash": "# starts with a hash",
    "dash": "- starts with a dash",
    "unicode": "Café ñandú — 日本語 ✓",
    "long": "A long claim that keeps going past eighty characters so that a folding emitter would wrap it. "
    * 2
    + "The end.",
    "multiline": "first line\nsecond line",
    "spaces": "  padded  ",
}

# Hand-written memory files, each with the text its name promises. `\r\n` and BOM are spelled out.
_MEMORY_EDGE = {
    "crlf": "---\r\nkind: lesson\r\nclaim: A CRLF lesson\r\nobserved: 2\r\nstatus: active\r\n---\r\nBody line.\r\n",
    "bom": "﻿---\nkind: lesson\nclaim: A BOM lesson\nobserved: 1\nstatus: active\n---\nBody.\n",
    "bom-crlf": "﻿---\r\nkind: pitfall\r\nclaim: A BOM and CRLF lesson\r\nobserved: 1\r\n---\r\nBody.\r\n",
    "unicode": "---\nkind: lesson\nclaim: Café ñandú — 日本語 ✓\nobserved: 1\nstatus: active\ncontext: señal\n---\nCuerpo ✓\n",
    "date-like": (
        "---\nkind: decision\nclaim: '2026-11-17'\ncreated: 2026-11-17\nobserved: 1\nstatus: active\n"
        "valid_until: 2027-01-01\n---\nBody.\n"
    ),
    "yes-no-on": (
        "---\nkind: lesson\nclaim: Bare booleans\nobserved: 1\nstatus: active\nload: no\npromote: no\n"
        "short_by: on\n---\n"
    ),
    "long-folded": (
        "---\nkind: lesson\nclaim: A plain scalar folded over\n  two continuation lines\n  to the end\n"
        "observed: 1\nstatus: active\ncontext: " + "word " * 40 + "\n---\nBody.\n"
    ),
    "quotes-colons": (
        '---\nkind: lesson\nclaim: "He said: \\"go\\" # not a comment"\nobserved: 1\nstatus: active\n'
        "context: 'it''s: odd'\nsources:\n- https://example.org/a#frag\n- 'a: b'\n---\nBody.\n"
    ),
    "empty-frontmatter": "---\n---\nBody only.\n",
    "duplicate-key": "---\nkind: lesson\nclaim: First\nclaim: Second\nobserved: 1\n---\nBody.\n",
    "unknown-keys": (
        "---\nkind: lesson\nclaim: Unknown keys survive\n# a comment that a rewrite drops\nobserved: 1\n"
        "status: active\nmystery: [1, 2]\nnested:\n  a: 1\n  b: [x, y]\n---\nBody.\n"
    ),
    "no-trailing-newline": "---\nkind: lesson\nclaim: Closing fence ends the file\nobserved: 1\n---",
    "fence-trailing-spaces": "---\nkind: lesson\nclaim: Spaces after the fence\nobserved: 1\n---   \nBody.\n",
    "mark-before-date": (
        "---\nkind: lesson\nclaim: The mark comes first\nobserved: 1\nstatus: active\n"
        "valid_until_set: manual\nvalid_until: 2027-02-01\nsources: [a, b]\n---\nBody.\n"
    ),
    "blank-lines": "---\nkind: lesson\n\nclaim: A blank line inside\n\nobserved: 1\n---\nBody.\n",
    "key-order": "---\nobserved: 2\nstatus: active\nclaim: Keys out of order\nkind: lesson\ncreated: 2026-11-17\n---\nBody.\n",
}

_NOTE_EDGE = {
    "crlf": (
        "---\r\nclaim: A CRLF note\r\ntopics: [computing]\r\nconfidence: low\r\nlevel: basic\r\n"
        "origin: experience\r\nupdated: 2026-11-07\r\n---\r\n\r\n## Claim\r\n\r\nC.\r\n"
    ),
    "bom": (
        "﻿---\nclaim: A BOM note\ntopics: [computing]\nconfidence: low\nlevel: basic\n"
        "origin: experience\nupdated: 2026-11-07\n---\n\n## Claim\n\nC.\n"
    ),
    "unicode": (
        "---\nclaim: Café ñandú — 日本語 ✓\ntopics: [computing]\nconfidence: low\nlevel: basic\n"
        "origin: experience\nupdated: 2026-11-07\n---\n\n## Claim\n\nC ✓\n"
    ),
    "yes-no-on": (
        "---\nclaim: yes\ntopics: [on, no, off]\nconfidence: low\nlevel: basic\norigin: experience\n"
        "updated: 2026-11-07\nextra: no\n---\n\n## Claim\n\nC.\n"
    ),
    "quotes-colons": (
        '---\nclaim: "He said: \\"go\\" # not a comment"\ntopics:\n- computing\n- ml\n'
        "confidence: 'low'\nlevel: basic\norigin: experience\nupdated: '2026-11-07'\n---\n\n## Claim\n\nC.\n"
    ),
    "long-line": (
        "---\nclaim: "
        + "A very long claim written on one line. " * 6
        + "\ntopics: [computing]\nconfidence: low\n"
        "level: basic\norigin: experience\nupdated: 2026-11-07\n---\n\n## Claim\n\nC.\n"
    ),
    "comments": (
        "---\n# a comment\nclaim: A note with comments\ntopics: [computing]  # inline\nconfidence: low\n"
        "level: basic\norigin: experience\nupdated: 2026-11-07\n---\n\n## Claim\n\nC.\n"
    ),
    "duplicate-key": (
        "---\nclaim: First\nclaim: Second\ntopics: [computing]\nconfidence: low\nlevel: basic\n"
        "origin: experience\nupdated: 2026-11-07\n---\n\n## Claim\n\nC.\n"
    ),
    "empty-frontmatter": "---\n---\n\n## Claim\n\nC.\n",
    "no-trailing-newline": (
        "---\nclaim: Closing fence ends the file\ntopics: [computing]\nconfidence: low\nlevel: basic\n"
        "origin: experience\nupdated: 2026-11-07\n---"
    ),
    "part-of": (
        "---\nclaim: A part of a synthesis\ntopics: [computing]\nconfidence: low\nlevel: basic\n"
        "origin: experience\nupdated: 2026-11-07\npart_of: demo-synthesis#intro\npart_of_hash: u:a1b2c3d4e5\n"
        "disputed:\n- date: 2026-11-08\n  fact: A fact\n  source: https://example.org/x\n  quote: A quote\n---\n\n## Claim\n\nC.\n"
    ),
}

_SYNTHESIS_EDGE = {
    "crlf": (
        "---\r\ntitle: A CRLF synthesis\r\ntopics: [computing]\r\ncreated: 2026-11-07\r\nupdated: 2026-11-07\r\n"
        "---\r\n\r\n## Summary\r\n\r\nText.\r\n"
    ),
    "bom": (
        "﻿---\ntitle: A BOM synthesis\ntopics: [computing]\ncreated: 2026-11-07\nupdated: 2026-11-07\n"
        "---\n\n## Summary\n\nText.\n"
    ),
    "unicode-quotes": (
        "---\ntitle: \"Café: 'ñandú' # 日本語\"\ntopics:\n- computing\n- ml\ncreated: '2026-11-07'\n"
        "updated: 2026-11-07\n---\n\n## Summary\n\nText ✓\n"
    ),
    "comments": (
        "---\n# kept by hand edits only\ntitle: Commented\ntopics: [computing]  # inline\ncreated: 2026-11-07\n"
        "updated:   2026-11-07   \n---\n\n## Summary\n\nText.\n"
    ),
    "no-trailing-newline": (
        "---\ntitle: Closing fence ends\ntopics: [computing]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---"
    ),
}


def _write_text(path: Path, text: str) -> None:
    """Exact bytes: no newline translation, parents created."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))


def _copy_fixture(root: Path) -> None:
    shutil.copytree(FIXTURE, root, dirs_exist_ok=True)
    shutil.copytree(TEMPLATES, root / "templates", dirs_exist_ok=True)


SOURCES_REQUIRED = {"finding", "document"}
# Claims the engine would strip (padding) or split over lines: a memory claim gets its name as a prefix, a note
# claim is left out.
_UNSTABLE_CLAIMS = {"multiline", "spaces"}


def _put(folder: Path, **options: Any) -> Memory:
    options.setdefault("body", "Seen in a build.\n")
    return write.write_memory(folder, "global", today=TODAY, **options)


def _enum_memories(folder: Path) -> None:
    for kind in KINDS:
        sources = ["https://example.org/ref"] if kind in SOURCES_REQUIRED else []
        _put(folder, kind=kind, claim=f"Plain {kind} memory", sources=sources)
    for origin in ORIGINS:
        _put(
            folder,
            kind="lesson",
            claim=f"Origin {origin} memory",
            origin=origin,
            sources=[SESSION_PROJECT],
        )
    for reach in REACHES:
        _put(folder, kind="lesson", claim=f"Reach {reach} memory", reach=reach)
    for weight in WEIGHTS:
        _put(folder, kind="lesson", claim=f"Weight {weight} memory", weight=weight)
    for outcome in OUTCOMES:
        _put(
            folder,
            kind="lesson",
            claim=f"Outcome {outcome} memory",
            outcome=outcome,
            sources=[SESSION],
        )


_OPTIONAL_SETS = (
    {
        "claim": "Short form memory",
        "short": "A short form.",
        "short_by": "model",
        "topic": "build tools",
    },
    {
        "kind": "decision",
        "claim": "Manual end memory",
        "valid_until": datetime.date(2027, 3, 1),
        "valid_until_set": "manual",
        "context": "billing service",
        "sources": ["https://example.org/a", "session s9"],
    },
    {"claim": "Manual no end memory", "valid_until_set": "manual"},
    {"kind": "state", "claim": "Empty body memory", "body": ""},
    {
        "claim": "Everything memory",
        "context": "a: b",
        "reach": "project",
        "weight": "strong",
        "origin": "web",
        "short": "Everything set.",
        "topic": "x",
        "sources": ["https://example.org/e", SESSION],
    },
)


def _optional_memories(folder: Path) -> None:
    for options in _OPTIONAL_SETS:
        _put(folder, **{"kind": "lesson", **options})
    for name, text in AWKWARD.items():
        one_line = "\n" not in text and text == text.strip() and len(text) <= write.SHORT_LIMIT
        _put(
            folder,
            kind="lesson",
            claim=f"{name} {text}" if name in _UNSTABLE_CLAIMS else text,
            context=text,
            sources=[text],
            short=text if one_line else None,
        )


_EVERY_FIELD = {
    "last_observed": LATER,
    "distinct_from": ["plain-lesson-memory"],
    "promote": "done",
    "load": "index",
    "owner_confirmed": LATER,
    "triage": "pending",
    "triage_reason": "Held: a reason.",
    "released": LATER,
    "general": "plain-lesson-memory",
    "reviewed": LATER,
    "reworded": LATER,
    "reword_failed": LATER,
    "moved_to": "../other/m:plain-lesson-memory",
    "moved_from": "../src/m:plain-lesson-memory",
    "moved_on": LATER,
    "topic": "build tools",
    "short": "Every field set.",
}


def _updated_memories(folder: Path) -> None:
    """Memories the engine rewrote through `update`: they carry fields that `_render` never writes."""

    def new(name: str, **options: Any) -> Memory:
        return _put(folder, kind="lesson", claim=f"{UPDATED}{name} memory", **options)

    write.observe(new("observed", sources=[SESSION]), LATER)
    write.update(
        new("refuted"), LATER, status="refuted", refuted=LATER, superseded_by="plain-lesson-memory"
    )
    write.add_case(new("cases", sources=[SESSION]), "session s1", LATER, "worked", LATER)
    write.update(new("superseded"), LATER, status="superseded", superseded_by="plain-lesson-memory")
    write.update(new("forgotten"), LATER, status="forgotten")
    write.update(new("every field"), LATER, **_EVERY_FIELD)


def _write_memories(folder: Path) -> None:
    _enum_memories(folder)
    _optional_memories(folder)
    _updated_memories(folder)


LITERATURE_KINDS = ("paper", "book", "article", "web", "talk", "repo", "dataset")
_CONFIDENCES = ("high", "medium", "low")
_NOTE_ORIGINS = ("literature", "research", "experience")
_BASE = {"confidence": "medium", "level": "intermediate", "origin": "research"}
_DISPUTE = {
    "date": "2026-12-01",
    "fact": "A fact: with colon",
    "source": "https://example.org/x",
    "quote": "A quote",
}


def _knowledge_notes(new: Callable[..., None]) -> None:
    new("knowledge", "plain-knowledge-note", ["computing"], claim="A plain claim", **_BASE)
    for confidence in _CONFIDENCES:
        new(
            "knowledge",
            f"confidence-{confidence}-note",
            ["ml"],
            claim=f"Confidence {confidence}",
            **{**_BASE, "confidence": confidence, "level": "basic", "origin": "experience"},
        )
    for origin in _NOTE_ORIGINS:
        new(
            "knowledge",
            f"origin-{origin}-note",
            ["algorithms"],
            claim=f"Origin {origin}",
            **{**_BASE, "origin": origin},
        )
    new(
        "knowledge",
        "linked-knowledge-note",
        ["llm"],
        claim="A linked claim",
        part_of="demo-synthesis#intro",
        part_of_hash="u:a1b2c3d4e5",
        superseded_by="plain-knowledge-note",
        distinct_from=["origin-web-note"],
        **_BASE,
    )
    new(
        "knowledge",
        "disputed-knowledge-note",
        ["llm"],
        claim="A disputed claim",
        disputed=[_DISPUTE],
        part_of="demo-synthesis#intro",
        part_of_hash="a1b2c3d4e5",
        **_BASE,
    )
    for name, text in AWKWARD.items():
        if name not in _UNSTABLE_CLAIMS:
            new("knowledge", f"awkward-{name}-note", ["computing"], claim=text, **_BASE)


def _other_notes(new: Callable[..., None]) -> None:
    for kind in LITERATURE_KINDS:
        new(
            "literature",
            f"{kind}-source",
            ["computing"],
            title=f"A {kind} title",
            author="Ada Lovelace, Bob Stone",
            year=2020,
            kind=kind,
            level="basic",
            url=f"https://example.org/{kind}",
        )
    new(
        "literature",
        "awkward-title",
        ["ml"],
        title=AWKWARD["colon"],
        author="Zoë Müller",
        year=2019,
        kind="paper",
        level="niche",
        url="https://example.org/a?b=c#d",
    )
    new("research", "plain-research", ["llm"], title="A research title", question="What is asked?")
    new(
        "research", "awkward-research", ["llm"], title=AWKWARD["unicode"], question=AWKWARD["colon"]
    )


def _write_notes(root: Path) -> None:
    def new(note_type: str, slug: str, topics: list[str], **fields: Any) -> None:
        edit.new_note(root, note_type, slug=slug, topics=topics, today=TODAY, **fields)

    _knowledge_notes(new)
    _other_notes(new)


def _write_syntheses(root: Path) -> None:
    template = (TEMPLATES / "synthesis.md").read_text(encoding="utf-8")
    folder = root / SYNTHESES

    def make(
        slug: str, title: str, topics: list[str], summary: str, today: datetime.date = TODAY
    ) -> None:
        text = synthesis_edit.render_new(
            template, title=title, topics=topics, summary=summary, today=TODAY
        )
        synthesis_edit.create(
            folder, slug, synthesis_edit.bumped(text, today) if today != TODAY else text
        )

    make("demo-synthesis", "Demo synthesis", ["computing", "ml"], "A summary of the demo.")
    make("bumped-synthesis", "Bumped synthesis", ["computing"], "A bumped summary.", LATER)
    make("awkward-title", AWKWARD["colon"], ["computing"], "Summary.")
    make("unicode-title", AWKWARD["unicode"], ["computing"], "Resumen ✓")
    make("yes-title", "yes", ["on", "no"], "Summary.")
    make("date-title", "2026-11-17", [], "Summary.")
    make("long-title", AWKWARD["long"], ["a-" + "b" * 90], "Summary.")


def _write_edges(root: Path) -> None:
    for name, text in _MEMORY_EDGE.items():
        _write_text(root / MEMORIES / f"{EDGE}{name}.md", text)
    for name, text in _NOTE_EDGE.items():
        _write_text(root / "knowledge" / "computing" / f"{EDGE}{name}.md", text)
    _write_text(
        root / "literature" / "computing" / f"{EDGE}2018-crlf-paper.md",
        "---\r\ntitle: A CRLF paper\r\nauthors:\r\n- Ada\r\nyear: 2018\r\nkind: paper\r\nlevel: basic\r\n"
        "url: https://example.org/p\r\ntopics: [computing]\r\nadded: 2026-11-07\r\n---\r\n\r\n## TL;DR\r\n\r\nT.\r\n",
    )
    _write_text(
        root / "research" / "2026-12-edge-crlf" / "README.md",
        "﻿---\r\ntitle: A BOM and CRLF investigation\r\nquestion: Why?\r\nstatus: active\r\nstarted: '2026-12'\r\n"
        "topics: [computing]\r\n---\r\n\r\n## Question\r\n\r\nWhy?\r\n",
    )
    for name, text in _SYNTHESIS_EDGE.items():
        _write_text(root / SYNTHESES / f"{EDGE}{name}.md", text)


def build(root: Path) -> None:
    """Build the corpus store into `root` (created when missing, never cleaned: pass an empty folder)."""
    root.mkdir(parents=True, exist_ok=True)
    _copy_fixture(root)
    _write_notes(root)
    _write_syntheses(root)
    # `write_memory` reads `os.environ` only to find parent projects of transcript sightings (`edge_entries`), which
    # needs two project keys; the corpus has one, and the sandbox flag makes that independent of the host anyway.
    saved = os.environ.get("MEM_SANDBOX")
    os.environ["MEM_SANDBOX"] = "1"
    try:
        _write_memories(root / MEMORIES)
    finally:
        if saved is None:
            os.environ.pop("MEM_SANDBOX", None)
        else:
            os.environ["MEM_SANDBOX"] = saved
    _write_edges(root)
    note_index.apply_index(root)


def classify(root: Path) -> dict[str, list[Path]]:
    """Record files of a built store by origin: `fixture`, `edge`, `updated`, `written`, each sorted."""
    fixture = {p.relative_to(FIXTURE).as_posix() for p in FIXTURE.rglob("*.md")}
    found: dict[str, list[Path]] = {"fixture": [], "edge": [], "updated": [], "written": []}
    folders = [root / MEMORIES, root / SYNTHESES, *(root / k for k in ("literature", "knowledge"))]
    paths = [p for f in folders for p in f.rglob("*.md")] + list(
        (root / "research").glob("*/README.md")
    )
    for path in sorted(paths):
        rel = path.relative_to(root).as_posix()
        if path.name == "README.md" and rel.split("/")[0] != "research":
            continue  # a generated index
        if rel in fixture:
            found["fixture"].append(path)
        elif path.stem.startswith(EDGE) or path.parent.name.startswith("2026-12-edge-"):
            found["edge"].append(path)
        elif path.stem.startswith(UPDATED):
            found["updated"].append(path)
        else:
            found["written"].append(path)
    return found


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m tests.parity.corpus", description=(__doc__ or "").splitlines()[0]
    )
    parser.add_argument("out_dir", type=Path, help="an empty folder to build the store in")
    args = parser.parse_args(argv)
    if args.out_dir.exists() and any(args.out_dir.iterdir()):
        parser.error(f"{args.out_dir} is not empty")
    build(args.out_dir)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
