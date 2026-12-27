"""Differential test of the native `mem show m:HANDLE` and `mem show s:HANDLE` (Task 10j of the Rust port plan).

The synthesis cases (below the memory ones) use a store with syntheses of several shapes: sections, a fenced
`## ` line, a link a reader sees as `[n]` (native only with `--stored`), a file that does not load.

One machine is built once: a project with memories of every shape `show` prints (versions and their tallies, the
optional fields, moved and undone records, dead statuses), a project nested in a git workspace whose parent holds
tracked and untracked memories, a store with global memories, and a data folder. Each case runs the command through
`mem-py` and through the lone Rust binary (no `mem-py` beside it, so a deferral fails) on a fresh copy, and compares
exit code, stdout, stderr and every file (the usage line of a shown memory included). The deferral cases show that
the binary writes nothing and hands the call over.
"""

from __future__ import annotations

import dataclasses
import datetime
import json
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import (
    TODAY,
    Call,
    Machine,
    child_project,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

NESTED = "ws/sub"


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(folder: Path, handle: str, *extra: str, claim: str | None = None, body: str = "Body.\n"):
    """A memory file: the required keys, then the `extra` raw lines; LF line ends on every platform."""
    folder.mkdir(parents=True, exist_ok=True)
    front = [
        "kind: lesson",
        f"claim: {claim or 'A claim about ' + handle}",
        f"created: {day(-20)}",
        "observed: 2",
        "status: active",
        *extra,
    ]
    text = "---\n" + "\n".join(front) + "\n---\n" + body
    with (folder / f"{handle}.md").open("w", encoding="utf-8", newline="\n") as out:
        out.write(text)


def project_records(folder: Path) -> None:
    record(folder, "plain")
    record(folder, "dotted.md")  # a handle ending `.md` reads as a note path, never a memory name
    record(
        folder,
        "full",
        "context: during the cache rewrite",
        f"valid_until: {day(40)}",
        "sources:\n- https://example.org/a\n- session s1",
        "short: Keep the cache small",
        f"versions:\n- {day(-18)} First short form\n- {day(-6)} Second short form\n- {day(-1)} Third one",
        f"log:\n- {day(-10)} session s1 worked\n- {day(-9)} session s2 failed\n"
        f"- {day(-3)} session s3 worked\n- {day(-2)} session s4 seen",
        "short_by: model",
        "topic: caches",
        "load: index",
        claim="A   claim\twith  odd   spacing",
        body="First body line.\n\n## Conclusion\nThe end.\n\n\n",
    )
    record(folder, "one-day", "short: Only version", f"released: {day(-1)}")
    record(folder, "pending", "triage: pending", "triage_reason: waiting for an owner")
    record(folder, "dead-forgotten", "status: forgotten", f"forgotten: {day(-4)}")
    record(folder, "refuted", f"refuted: {day(-4)}")
    record(folder, "superseded", "superseded_by: plain")
    record(folder, "ended", f"valid_until: {day(-9)}")
    record(folder, "moved-away", "moved_to: ../other/moved-away", f"moved_on: {day(-2)}")
    record(folder, "moved-here", "moved_from: ../other/moved-here")
    record(folder, "undone", "moved_to: ../other/undone", "moved_from: ../other/undone")
    record(folder, "empty-body", body="")
    record(folder, "unicode", claim="Café ñandú — 日本語 ✓", body="Línea ✓\n")
    record(folder, "caching-a")
    record(folder, "caching-b")
    record(folder, "uniq-prefix-handle")
    record(folder, "shared", claim="the project one")
    record(folder, "web", "origin: web", "sources:\n- https://example.org/w")
    record(folder, "transcript", "origin: transcript", "sources:\n- session s1")
    record(folder, "ended-tight", f"valid_until: {day(0)}")
    (folder / "undated.md").write_text(
        "---\nkind: lesson\nclaim: Without a creation day\nobserved: 1\nstatus: active\n---\nB.\n",
        encoding="utf-8",
        newline="\n",
    )


def project_part(heading: str, body: str, paths: str = "a.txt, b.txt", commit: str = "no-commit"):
    return f"## {heading}\n\n{body}\n\nCovers: {paths} | updated 2026-11-01 at {commit}\n"


def project_syntheses(folder: Path) -> None:
    """`plans.md` loads (two parts, the second with a blank line and a list in its text); `pending.md` does not."""
    folder.mkdir(parents=True)
    plans = (
        "---\ntitle: Plans\n---\n\n"
        + project_part("First plan", "Do the first thing.")
        + "\n"
        + project_part("Second plan", "Line one.\n\n- item\n- other", "c.txt")
    )
    pending = "---\ntitle: Pending\n---\n\n## Loose\n\nNo stamp here.\n"
    for name, text in {"plans": plans, "pending": pending}.items():
        with (folder / f"{name}.md").open("w", encoding="utf-8", newline="\n") as out:
            out.write(text)


def global_records(folder: Path) -> None:
    record(folder, "g-plain", claim="A global lesson")
    record(folder, "g-ended", f"valid_until: {day(-30)}")
    record(folder, "shared", claim="the global one")
    record(folder, "only-parent-and-global", claim="the global twin")


def parent_records(folder: Path) -> None:
    record(folder, "tracked", claim="Tracked by the workspace repository")
    record(folder, "loose", claim="Not tracked")
    record(folder, "shared", claim="the parent one")
    record(folder, "only-parent-and-global", claim="the parent twin")


def git(folder: Path, *args: str) -> None:
    command = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "maintenance.auto=false"]
    subprocess.run([*command, "-C", str(folder), *args], check=True, capture_output=True)


def synthesis(*sections: str, link: bool = False, summary: bool = True) -> str:
    """A synthesis file: the frontmatter, `## Summary` (unless `summary` is false), then the sections."""
    head = "---\ntitle: Attention\ntopics:\n- attention\ncreated: 2026-11-01\nupdated: 2026-11-02\n---\n\n"
    first = (
        "## Summary\n\nShort summary of attention.\n\n" if summary else "## Not summary\n\nx\n\n"
    )
    cited = (
        "A claim.[](../knowledge/d/n.md)\n\nSources: [N](../knowledge/d/n.md)\n\n" if link else ""
    )
    return head + first + cited + "\n\n".join(sections) + "\n"


SYNTHESES = {
    "attention": synthesis(
        "## One\n\nText of one.\n\n```\n## not a heading\n```\n\nMore of one.\n\nSources: none",
        "## Two words\n\nText of two, with several more words to count.\n\n### Sub\n\nDeeper.",
        "## Three\n\nLast.\n\n\n",
    ),
    "linked": synthesis("## One\n\nText of one.", link=True),
    # references after a sentence, inside one, to an unlisted note, escaped, with accents, a lone CR and an orphan
    "rich": synthesis(
        "## One\n\nA claim.[A](../knowledge/d/n.md) Next, [the note](../knowledge/d/n.md) says more. "
        "Año [B](../knowledge/d/%6e.md) hay [C](../knowledge/d/other.md).\n\n"
        "Sources: [N](../knowledge/d/n.md), [Other](../knowledge/d/other.md), [Again](../knowledge/./d/n.md)",
        "## Two\n\nCafé \u00e9l \u0131 dice.[](../knowledge/d/n.md)\rline with CR [X](../knowledge/d/n.md).\n\n"
        "[Orphan](../knowledge/d/n.md) opens. `code [Y](../knowledge/d/n.md)` stays.\n\n"
        "Sources: [N](../knowledge/d/n.md) and [P](https://x.org/a)",
        "## Three\n\n| a | b |\n|---|---|\n| x[N](../knowledge/d/n.md) | y |\n\n"
        "Plain text with no sources and [Z](../knowledge/d/n.md).\n",
    ),
    "no-summary": synthesis("## One\n\nText.", summary=False),
    "tiny": synthesis(),
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    (machine.store / "memories").mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (machine.store / "syntheses").mkdir()
    for handle, text in SYNTHESES.items():
        with (machine.store / "syntheses" / f"{handle}.md").open(
            "w", encoding="utf-8", newline="\n"
        ) as out:
            out.write(text)
    note = machine.store / "knowledge" / "d" / "n.md"
    note.parent.mkdir(parents=True)
    note.write_text(
        "---\nclaim: A note\ntopics: [computing]\nconfidence: low\norigin: experience\n"
        "updated: 2026-11-07\n---\n\n## Claim\n\nA claim.\n",
        encoding="utf-8",
        newline="\n",
    )
    project_records(machine.project / ".memory")
    record(
        machine.project / ".memory", "n"
    )  # a memory named like the note: the note wins a bare `n`
    project_syntheses(machine.project / ".memory" / "syntheses")
    global_records(machine.store / "memories")
    workspace = machine.root / "home" / "ws"
    nested = workspace / "sub"
    nested.mkdir(parents=True)
    git(workspace, "init", "-q", "-b", "main")
    parent_records(workspace / ".memory")
    git(workspace, "add", ".memory/tracked.md")
    git(workspace, "commit", "-q", "-m", "x")
    git(nested, "init", "-q", "-b", "main")
    git(nested, "commit", "-q", "--allow-empty", "-m", "x")
    record(nested / ".memory", "nested-own", claim="Held by the nested project")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("show-memory"))


# --- native ------------------------------------------------------------------------------------------------------

SHOW = "show"
NATIVE = {
    "plain": ([SHOW, "m:plain"], {}),
    "full": ([SHOW, "m:full"], {}),
    "full-read-alias": (["read", "m:full"], {}),
    "full-conclusion": ([SHOW, "m:full", "--section", "Conclusion"], {}),
    "full-conclusion-spaced": ([SHOW, "m:full", "--section", " CONCLUSION "], {}),
    "full-other-section": ([SHOW, "m:full", "--section", "Details"], {}),
    "full-outline": ([SHOW, "m:full", "--outline"], {}),
    "full-outline-ranges": ([SHOW, "m:full", "--outline", "--ranges"], {}),
    "full-all-stored": ([SHOW, "m:full", "--all", "--stored"], {}),
    "outline-with-section": ([SHOW, "m:full", "--outline", "--section", "x"], {}),
    "one-day": ([SHOW, "m:one-day"], {}),
    "pending": ([SHOW, "m:pending"], {}),
    "forgotten": ([SHOW, "m:dead-forgotten"], {}),
    "refuted": ([SHOW, "m:refuted"], {}),
    "superseded": ([SHOW, "m:superseded"], {}),
    "ended": ([SHOW, "m:ended"], {}),
    "ended-tight": ([SHOW, "m:ended-tight"], {}),
    "moved-away": ([SHOW, "m:moved-away"], {}),
    "moved-here": ([SHOW, "m:moved-here"], {}),
    "undone": ([SHOW, "m:undone"], {}),
    "empty-body": ([SHOW, "m:empty-body"], {}),
    "unicode": ([SHOW, "m:unicode"], {}),
    "undated": ([SHOW, "m:undated"], {}),
    "web": ([SHOW, "m:web"], {}),
    "transcript": ([SHOW, "m:transcript"], {}),
    "two": ([SHOW, "m:plain", "m:full"], {}),
    "twice": ([SHOW, "m:plain", "m:plain"], {}),
    "one-missing": ([SHOW, "m:plain", "m:nope"], {}),
    "missing": ([SHOW, "m:nope"], {}),
    "empty-handle": ([SHOW, "m:"], {}),
    "prefix": ([SHOW, "m:uniq"], {}),
    "ambiguous-prefix": ([SHOW, "m:caching"], {}),
    "ambiguous-and-found": ([SHOW, "m:caching", "m:plain"], {}),
    "global": ([SHOW, "m:g-plain"], {}),
    "global-ended": ([SHOW, "m:g-ended"], {}),
    "global-outside-a-project": ([SHOW, "m:g-plain"], {"where": "elsewhere"}),
    "project-outside-a-project": ([SHOW, "m:plain"], {"where": "elsewhere"}),
    "project-wins-over-global": ([SHOW, "m:shared"], {}),
    "root-option": (["--root", "STORE", SHOW, "m:g-plain"], {}),
    "nested-own": ([SHOW, "m:nested-own"], {"where": NESTED}),
    "parent-tracked": ([SHOW, "m:tracked"], {"where": NESTED}),
    "parent-loose": ([SHOW, "m:loose"], {"where": NESTED}),
    "parent-wins-over-global": ([SHOW, "m:shared"], {"where": NESTED}),
    "parent-twin": ([SHOW, "m:only-parent-and-global"], {"where": NESTED}),
    "parent-prefix": ([SHOW, "m:trac"], {"where": NESTED}),
    "global-from-nested": ([SHOW, "m:g-plain"], {"where": NESTED}),
    "mixed-scopes": ([SHOW, "m:nested-own", "m:tracked", "m:g-plain", "m:nope"], {"where": NESTED}),
    "equals-form-and-abbreviation": ([SHOW, "m:full", "--section=Conclusion", "--out"], {}),
    "no-usage-log": ([SHOW, "m:plain"], {"env": {"MEM_USAGE_LOG": "0"}}),
    "yaml-error-libyaml-words": ([SHOW, "m:bad-flow"], {"setup": "flow"}),
}


@pytest.mark.parametrize("case", list(NATIVE))
def test_a_memory_is_shown_as_python_shows_it(case, lone, machine, tmp_path):
    args, options = NATIVE[case]
    args = [str(machine.store) if a == "STORE" else a for a in args]
    call = Call(args, env=options.get("env", {}), where=options.get("where", "project"))
    setup = with_flow_error if options.get("setup") == "flow" else None
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], setup)
    if case == "full":
        assert code == 0 and "version 3 since" in out and "move" not in out
    if case == "parent-tracked":
        assert "from repository" in out
    if case == "parent-loose":
        assert "from repository" not in out
    if case == "outline-with-section":
        assert code == 2
    assert code in {0, 1, 2}, err


SYNTHESIS_NATIVE = {
    "default-outline-with-ranges": ([SHOW, "s:attention"], {}),
    "outline": ([SHOW, "s:attention", "--outline"], {}),
    "outline-ranges": ([SHOW, "s:attention", "--outline", "--ranges"], {}),
    "all": ([SHOW, "s:attention", "--all"], {}),
    "all-and-outline": ([SHOW, "s:attention", "--all", "--outline"], {}),
    "stored": ([SHOW, "s:attention", "--stored"], {}),
    "section-option": ([SHOW, "s:attention", "--section", "Two words"], {}),
    "sections-twice-and-a-missing-one": (
        [SHOW, "s:attention", "--section", "three", "--section", "nope"],
        {},
    ),
    "section-with-all": ([SHOW, "s:attention", "--section", "One", "--all"], {}),
    "outline-with-section": ([SHOW, "s:attention", "--outline", "--section", "One"], {}),
    "part": ([SHOW, "s:attention#one"], {}),
    "part-with-subsection": ([SHOW, "s:attention#two-words"], {}),
    "last-part": ([SHOW, "s:attention#three"], {}),
    "summary-part": ([SHOW, "s:attention#summary"], {}),
    "part-and-option": ([SHOW, "s:attention#one", "--outline"], {}),
    "empty-part-name": ([SHOW, "s:attention#"], {}),
    "no-such-part": ([SHOW, "s:attention#nope"], {}),
    "no-such-synthesis": ([SHOW, "s:nope"], {}),
    "bad-handle": ([SHOW, "s:Bad_Handle"], {}),
    "empty-handle": ([SHOW, "s:"], {}),
    "tiny": ([SHOW, "s:tiny"], {}),
    "tiny-all": ([SHOW, "s:tiny", "--all"], {}),
    "two": ([SHOW, "s:attention", "s:tiny#summary"], {}),
    "one-missing": ([SHOW, "s:nope", "s:attention#one"], {}),
    "linked": ([SHOW, "s:linked"], {}),
    "linked-all": ([SHOW, "s:linked", "--all"], {}),
    "linked-and-a-memory": ([SHOW, "s:linked", "m:plain"], {}),
    "linked-part": ([SHOW, "s:linked#one"], {}),
    "rich": ([SHOW, "s:rich", "--all"], {}),
    "rich-part": ([SHOW, "s:rich#one"], {}),
    "rich-part-two": ([SHOW, "s:rich#two"], {}),
    "rich-part-three": ([SHOW, "s:rich#three"], {}),
    "rich-stored": ([SHOW, "s:rich", "--all", "--stored"], {}),
    "linked-stored": ([SHOW, "s:linked", "--stored"], {}),
    "linked-stored-all": ([SHOW, "s:linked", "--all", "--stored"], {}),
    "elsewhere": ([SHOW, "s:attention"], {"where": "elsewhere"}),
    "read-alias": (["read", "s:attention#one"], {}),
}


@pytest.mark.parametrize("case", list(SYNTHESIS_NATIVE))
def test_a_synthesis_is_shown_as_python_shows_it(case, lone, machine, tmp_path):
    args, options = SYNTHESIS_NATIVE[case]
    call = Call(args, where=options.get("where", "project"))
    [(code, out, _)] = compare(lone, machine, tmp_path, [call])
    if case == "part":
        assert code == 0 and "== s:attention#one" in out and "More of one." in out
    if case == "no-such-part":
        assert code == 1 and "(not found)" in out


MIXED_NATIVE = {
    "project-handle-alone": ([SHOW, "p:plans"], {}),
    "project-part": ([SHOW, "p:plans#first-plan"], {}),
    "project-part-with-a-list": ([SHOW, "p:plans#second-plan"], {}),
    "project-no-such-part": ([SHOW, "p:plans#nope"], {}),
    "project-no-such-synthesis": ([SHOW, "p:conventions"], {}),
    "project-broken-synthesis": ([SHOW, "p:pending"], {}),
    "project-empty-part": ([SHOW, "p:plans#"], {}),
    "project-handle-outside-a-project": ([SHOW, "p:plans"], {"where": "elsewhere"}),
    "project-handle-with-section": ([SHOW, "p:plans", "--section", "x"], {}),
    "memory-and-project-handle": ([SHOW, "m:plain", "p:x"], {}),
    "memory-and-found-project-handle": ([SHOW, "m:plain", "p:plans"], {}),
    "project-handle-first-then-memory": ([SHOW, "p:nope", "m:plain"], {}),
    "mixed-outside-a-project": ([SHOW, "s:tiny", "p:plans", "m:g-plain"], {"where": "elsewhere"}),
    "memory-and-synthesis": ([SHOW, "m:plain", "s:x"], {}),
    "synthesis-and-memory": ([SHOW, "s:tiny", "m:plain"], {}),
    "synthesis-and-note-path": ([SHOW, "s:tiny", "knowledge/d/n.md"], {}),
    "synthesis-missing-and-memory-missing": ([SHOW, "s:nope", "m:nope"], {}),
    "memory-and-note-path": ([SHOW, "m:plain", "knowledge/d/n.md"], {}),
    "three-kinds": ([SHOW, "s:tiny#summary", "m:full", "p:plans#first-plan"], {}),
    "mixed-with-section": ([SHOW, "m:full", "s:attention", "--section", "Conclusion"], {}),
    "mixed-with-outline": ([SHOW, "m:full", "s:attention", "--outline"], {}),
    "mixed-outline-with-section": ([SHOW, "m:full", "p:plans", "--outline", "--section", "x"], {}),
    "mixed-no-usage-log": (
        [SHOW, "m:plain", "s:tiny"],
        {"env": {"MEM_USAGE_LOG": "0"}},
    ),
    "unknown-project": ([SHOW, "m:plain", "--project", "other"], {}),
    "unknown-project-synthesis": ([SHOW, "s:tiny", "--project", "other"], {}),
    "unknown-project-mixed": ([SHOW, "m:plain", "p:x", "--project", "other"], {}),
    "unknown-project-with-outline-and-section": (
        [SHOW, "s:tiny", "--project", "other", "--outline", "--section", "x"],
        {},
    ),
    # Python tests the value by truthiness: an empty NAME is no option at all
    "empty-project-synthesis": ([SHOW, "s:tiny", "--project", ""], {}),
    "empty-project-handle": ([SHOW, "p:plans", "--project", ""], {}),
    "empty-project-memory": ([SHOW, "m:plain", "--project", ""], {}),
    "empty-project-mixed": ([SHOW, "m:plain", "p:x", "--project", ""], {}),
    "synthesis-and-missing-project-handle": ([SHOW, "s:tiny", "p:x"], {}),
    "sandboxed-unknown-project": (
        [SHOW, "s:tiny", "--project", "other"],
        {"env": {"MEM_SANDBOX": "1"}},
    ),
    "sandboxed-empty-project": (
        [SHOW, "s:tiny", "--project", ""],
        {"env": {"MEM_SANDBOX": "1"}},
    ),
    "registered-project-synthesis": ([SHOW, "s:tiny", "--project", "child"], {"setup": "child"}),
    "registered-project-with-a-project-handle": (
        [SHOW, "p:plans", "s:tiny", "--project", "child"],
        {"setup": "child"},
    ),
    # a bare word is a memory only when no note is named so and a memory is (`_is_memory_arg`)
    "bare-memory-name": ([SHOW, "plain"], {}),
    "bare-memory-names": ([SHOW, "plain", "full"], {}),
    "bare-memory-and-note-path": ([SHOW, "plain", "knowledge/d/n.md"], {}),
    "bare-memory-and-synthesis": ([SHOW, "plain", "s:tiny"], {}),
    "bare-memory-with-section": ([SHOW, "full", "--section", "Conclusion"], {}),
    "bare-memory-with-outline": ([SHOW, "full", "--outline"], {}),
    "bare-memory-of-a-parent": ([SHOW, "tracked"], {"where": NESTED}),
    "bare-name-of-a-note-and-a-memory": ([SHOW, "n"], {}),
    "bare-name-of-nothing": ([SHOW, "nothing-like-it"], {}),
    # edge words: an empty word, the dot folders, a space and a non-ASCII word resolve to nothing in Python too
    "bare-empty-word": ([SHOW, ""], {}),
    "bare-dot": ([SHOW, "."], {}),
    "bare-dot-dot": ([SHOW, ".."], {}),
    "bare-words-with-a-space": ([SHOW, "two words"], {}),
    "bare-non-ascii-word": ([SHOW, "caché"], {}),
    "bare-name-of-nothing-and-a-memory": ([SHOW, "nothing-like-it", "m:plain"], {}),
    "bare-name-of-nothing-and-a-note": ([SHOW, "nothing-like-it", "knowledge/d/n.md"], {}),
    "bare-name-of-a-memory-prefix": ([SHOW, "caching"], {}),
    "bare-name-twice": ([SHOW, "plain", "plain"], {}),
    "registered-project-note-path": (
        [SHOW, "knowledge/d/n.md", "--project", "child"],
        {"setup": "child"},
    ),
    # only the named project is looked in, and its handles are not logged
    "registered-project-memory": ([SHOW, "m:kept", "--project", "child"], {"setup": "child"}),
    "registered-project-memory-prefix": ([SHOW, "m:ke", "--project", "child"], {"setup": "child"}),
    "registered-project-missing-memory": (
        [SHOW, "m:plain", "--project", "child"],
        {"setup": "child"},
    ),
    "registered-project-bare-memory-name": (
        [SHOW, "kept", "--project", "child"],
        {"setup": "child"},
    ),
    "registered-project-bare-name-of-a-local-memory": (
        [SHOW, "plain", "--project", "child"],
        {"setup": "child"},
    ),
    "registered-project-memory-and-note": (
        [SHOW, "m:kept", "knowledge/d/n.md", "--project", "child"],
        {"setup": "child"},
    ),
    "registered-project-memory-with-section": (
        [SHOW, "m:kept", "--project", "child", "--section", "Conclusion"],
        {"setup": "child"},
    ),
    # a named project that is a parent of this one keeps a parent's `from repository` mark
    "registered-parent-memory": (
        [SHOW, "m:tracked", "--project", "ws"],
        {"setup": "parent", "where": NESTED},
    ),
    "registered-parent-bare-memory-name": (
        [SHOW, "tracked", "--project", "ws"],
        {"setup": "parent", "where": NESTED},
    ),
}


# the comparison with Python proves parity; these pin that a case shows what it was written to show
MIXED_EXPECTED = {
    "project-part": (0, "== p:plans#first-plan (unknown"),
    "project-handle-outside-a-project": (2, "not inside a project"),
    "unknown-project": (2, "no project named other"),
    "three-kinds": (0, "== p:plans#first-plan"),
    "project-empty-part": (2, ""),
    "registered-project-memory": (0, "== m:kept (project)"),
    "registered-project-missing-memory": (1, ""),
    "registered-parent-memory": (0, "from repository"),
    "empty-project-synthesis": (0, ""),
    "empty-project-handle": (0, ""),
    "empty-project-memory": (0, ""),
    "sandboxed-unknown-project": (2, "--project is off in this session"),
}


@pytest.mark.parametrize("case", list(MIXED_NATIVE))
def test_mixed_handles_and_project_forms_are_shown_as_python_shows_them(
    case, lone, machine, tmp_path
):
    args, options = MIXED_NATIVE[case]
    setup = {"child": CHILD, "parent": register_workspace}.get(options.get("setup", ""))
    call = Call(args, env=options.get("env", {}), where=options.get("where", "project"))
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], setup)
    want_code, want_text = MIXED_EXPECTED.get(case, (None, ""))
    assert want_code is None or code == want_code
    assert want_text in out + err


def register_workspace(work: Path) -> None:
    """Setup: the workspace that holds the nested project is in the registry as `ws`."""
    registry = work / "home" / "data" / "projects.json"
    known = json.loads(registry.read_text(encoding="utf-8")) if registry.exists() else {}
    known["ws"] = {"path": str(work / "home" / "ws"), "seen": "2026-12-01"}
    registry.parent.mkdir(parents=True, exist_ok=True)
    registry.write_text(json.dumps(known, indent=2) + "\n", encoding="utf-8", newline="\n")


# --- what stays with Python -------------------------------------------------------------------------------------


CHILD = child_project({
    "kept": "---\nkind: lesson\nclaim: Held by the child\ncreated: 2026-11-01\nobserved: 1\nstatus: active\n---\nB.\n"
})


def with_flow_error(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    (folder / "bad-flow.md").write_text(
        "---\nclaim: [unclosed\n---\nB.\n", encoding="utf-8", newline="\n"
    )


def with_broken_files(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    # an error libyaml does not vouch for (an alias nothing anchors): PyYAML words it, so the binary defers
    (folder / "bad-yaml.md").write_text(
        "---\nclaim: *nothing\n---\nB.\n", encoding="utf-8", newline="\n"
    )
    (folder / "no-frontmatter.md").write_text("no frontmatter\n", encoding="utf-8", newline="\n")


DEFERRED = {
    "ranges-alone": ([SHOW, "m:plain", "--ranges"], {}),
    "ranges-alone-synthesis": ([SHOW, "s:tiny", "--ranges"], {}),
    "yaml-error-record": ([SHOW, "m:bad-yaml"], {"setup": with_broken_files}),
    "section-in-unicode": ([SHOW, "m:full", "--section", "conclusi\u0131n"], {}),
    "parent-over-budget": (
        [SHOW, "m:plain"],
        {"where": NESTED, "env": {"MEM_TEST_PARENT_BUDGET_MS": "0"}},
    ),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    if case == "parent-over-budget" and sys.platform == "win32":
        # a zero budget needs a nonzero elapsed time, which Windows' coarse clock can read as zero
        pytest.skip("the zero parent budget is timing-dependent on Windows")
    args, options = DEFERRED[case]
    setup = options.get("setup")
    call = Call(args, env=options.get("env", {}), where=options.get("where", "project"))
    refused = case.startswith("ranges-alone")  # a usage error the binary answers itself
    compare(lone if refused else beside, machine, tmp_path / "beside", [call], setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before, "the binary wrote before it deferred or refused"
    if refused:
        assert (code, out) == (2, "") and "mem-py" not in err, err
        assert "--ranges needs --outline" in err, err
    else:
        assert "mem-py" in err and code != 0


def test_a_synthesis_that_does_not_load_is_named(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "lone")
    [(code, out, err)] = execute(lone, machine, work, [Call([SHOW, "s:no-summary"])])
    assert (code, out) == (1, "== s:no-summary\n(not found)\n"), err
    assert "no-summary.md" in err


def storeless(machine: Machine) -> Machine:
    """The machine with no `MEM_STORE`: `show` then runs on the memories alone, or is refused."""
    return dataclasses.replace(
        machine, env={k: v for k, v in machine.env.items() if k != "MEM_STORE"}
    )


# `_memories_need_no_store`: `m:` and `p:` handles, and bare names that find a memory, are shown without a store; any
# other argument is refused with the no-store message before anything is shown
NO_STORE = {
    "project": ([SHOW, "m:plain"], {}),
    "two": ([SHOW, "m:plain", "m:full"], {}),
    "global": ([SHOW, "m:g-plain"], {}),
    "elsewhere": ([SHOW, "m:plain"], {"where": "elsewhere"}),
    "missing": ([SHOW, "m:nope"], {}),
    "one-missing": ([SHOW, "m:plain", "m:nope"], {}),
    "ambiguous-prefix": ([SHOW, "m:caching"], {}),
    "section": ([SHOW, "m:full", "--section", "Conclusion"], {}),
    "outline-with-section": ([SHOW, "m:full", "--outline", "--section", "x"], {}),
    "nested-parent": ([SHOW, "m:tracked", "m:nested-own"], {"where": NESTED}),
    "bare-name-that-finds-a-memory": ([SHOW, "plain"], {}),
    "bare-names-that-find-memories": ([SHOW, "plain", "full"], {}),
    "bare-name-and-handle": ([SHOW, "m:full", "plain"], {}),
    "bare-name-found-in-a-parent": ([SHOW, "tracked"], {"where": NESTED}),
    "bare-name-that-finds-none": ([SHOW, "nope"], {}),
    "handle-ending-md": ([SHOW, "m:dotted.md"], {}),
    "bare-name-found-and-none": ([SHOW, "plain", "nope"], {}),
    "bare-prefix-is-no-find": ([SHOW, "uniq"], {}),
    "handle-and-note-path": ([SHOW, "m:plain", "knowledge/d/n.md"], {}),
    "note-path-and-handle": ([SHOW, "knowledge/d/n.md", "m:plain"], {}),
    "handle-and-synthesis": ([SHOW, "m:plain", "s:tiny"], {}),
    "synthesis-alone": ([SHOW, "s:tiny"], {}),
    "project-handle": ([SHOW, "p:plans"], {}),
    "project-part": ([SHOW, "p:plans#first-plan"], {}),
    "project-handle-and-memory": ([SHOW, "p:plans", "m:plain"], {}),
    "project-handle-and-bare-name": ([SHOW, "p:plans", "plain"], {}),
    "project-handle-and-note-path": ([SHOW, "p:plans", "knowledge/d/n.md"], {}),
    "project-handle-outside-a-project": ([SHOW, "p:plans"], {"where": "elsewhere"}),
    "project-handle-with-section": ([SHOW, "p:plans", "--section", "x"], {}),
    "sandboxed-handle": ([SHOW, "m:plain"], {"env": {"MEM_SANDBOX": "1"}}),
    "sandboxed-bare-name": ([SHOW, "plain"], {"env": {"MEM_SANDBOX": "1"}}),
    "no-usage-log": ([SHOW, "m:plain"], {"env": {"MEM_USAGE_LOG": "0"}}),
    "root-that-is-no-folder": (["--root", "NOWHERE", SHOW, "m:plain"], {}),
    "root-that-is-no-folder-refuses-a-note": (["--root", "NOWHERE", SHOW, "a/b.md"], {}),
    "sandboxed-note-path": ([SHOW, "a/b.md"], {"env": {"MEM_SANDBOX": "1"}}),
    "root-that-is-no-folder-bare-name": (["--root", "NOWHERE", SHOW, "plain"], {}),
    # `--project NAME` looks the handle up in that project alone
    "named-project": ([SHOW, "m:kept", "--project", "child"], {"setup": CHILD}),
    "named-project-missing-memory": ([SHOW, "m:plain", "--project", "child"], {"setup": CHILD}),
    "named-project-bare-name": ([SHOW, "kept", "--project", "child"], {"setup": CHILD}),
    "named-project-bare-name-of-a-local-memory": (
        [SHOW, "plain", "--project", "child"],
        {"setup": CHILD},
    ),
    "named-project-handles-and-project-handle": (
        [SHOW, "p:plans", "m:kept", "--project", "child"],
        {"setup": CHILD},
    ),
    "unknown-project": ([SHOW, "m:plain", "--project", "other"], {}),
}

# what each case was written to show; the comparison with Python proves the rest
NO_STORE_EXPECTED = {
    "project": (0, "== m:plain (project)", ""),
    "bare-name-that-finds-a-memory": (0, "== m:plain (project)", ""),
    "bare-name-found-in-a-parent": (0, "(parent:", ""),
    "bare-name-that-finds-none": (2, "", "mem: no store is set"),
    "handle-and-note-path": (2, "", "mem: no store is set"),
    "synthesis-alone": (2, "", "mem: no store is set"),
    "project-handle-and-note-path": (2, "", "mem: no store is set"),
    "missing": (1, "", "mem: no memory m:nope"),
    "project-handle": (0, "p:plans#first-plan\tunknown", ""),
    "root-that-is-no-folder": (0, "== m:plain (project)", ""),
    "named-project": (0, "== m:kept (project)", ""),
    "named-project-bare-name": (0, "== m:kept (project)", ""),
    "named-project-missing-memory": (1, "", "mem: no memory m:plain"),
    "named-project-bare-name-of-a-local-memory": (2, "", "mem: no store is set"),
    "unknown-project": (2, "", "no project named other"),
    "root-that-is-no-folder-refuses-a-note": (2, "", "the store folder does not exist"),
    "sandboxed-note-path": (2, "", "mem: no store is set"),
}


@pytest.mark.parametrize("case", list(NO_STORE))
def test_memories_are_shown_as_python_shows_them_in_a_world_without_a_store(
    case, lone, machine, tmp_path
):
    """Python lets `show` of handles and memory names run with no store folder (`_memories_need_no_store`) and
    refuses any other argument; the lone binary answers by itself (a hand-over fails)."""
    args, options = NO_STORE[case]
    world = storeless(machine)
    nowhere = str(tmp_path / "nowhere")
    call = Call(
        [nowhere if a == "NOWHERE" else a for a in args],
        env=options.get("env", {}),
        where=options.get("where", "project"),
    )
    [(code, out, err)] = compare(lone, world, tmp_path, [call], options.get("setup"))
    want_code, want_out, want_err = NO_STORE_EXPECTED.get(case, (None, "", ""))
    assert want_code is None or code == want_code
    assert want_out in out
    assert want_err in err


NO_STORE_DEFERRED = {
    # a memory name ending `.md` passes Python's gate, then is read as a note path with no store (a traceback)
    "memory-name-ending-md": ([SHOW, "dotted.md"], {}),
}
PYTHON_CRASHES = {"memory-name-ending-md"}


@pytest.mark.parametrize("case", list(NO_STORE_DEFERRED))
def test_what_the_binary_leaves_to_python_without_a_store_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = NO_STORE_DEFERRED[case]
    world = storeless(machine)
    call = Call(args, env=env)
    if case not in PYTHON_CRASHES:  # a traceback names the launcher's own path
        compare(beside, world, tmp_path / "beside", [call], CHILD)
    work = reset(world, tmp_path / "lone")
    CHILD(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, world, work, [call])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
