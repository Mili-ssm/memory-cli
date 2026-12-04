"""What a capture window is told: the brief, the claims already recorded and the owner's instruction files, and the headless command line."""

from __future__ import annotations

import datetime
import os
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core import headless
from memory_cli.memories import records
from memory_cli.memories.lifetimes import load_background
from memory_cli.memories.parents import find_parents

if TYPE_CHECKING:
    from memory_cli.memories.lifetimes import Lifetimes


RULES_LIMIT = 30_000


WORK_PLACEHOLDER = "{work}"


PARENT_LINE = "(parent)\t"  # a recorded.txt line of a parent folder's claim: known, with no handle


MAX_PARENT_LINES = 100  # parent lines in recorded.txt: the prompt must not grow with the parents


BRIEF = """You read the record of one coding session and find what a later session should not have to learn again.

Files in {work}:
- extract-1.txt, extract-2.txt, ...: the session in order, one event per line. Read every one of them before you write. OWNER is the human, OWNER ANSWER the human's answer to a question, AGENT the assistant, REPORT a message from a subagent or another agent (not the human), TOOL lines the assistant's tool calls, TOOL ERROR a call that failed, TOOL OK the same tool succeeding after an error. The bracket and the label at the start of a line are positions, not content.
- recorded.txt: what the memory already holds, one per line. A line starting with m: is a memory of this project, with its handle; a line starting with g: is a general lesson recorded from other sessions, with its handle; a line starting with (general) holds in every project; a line starting with (parent) is a claim that a folder above this project already holds, with no handle: it is already known, so do not list it again and never give it as same_as; a (parent) line that says \"... N more parent claims are known\" stands for N claims that are not listed, so a claim of yours may still repeat one of them and is checked afterwards.
- rules.txt: the standing instructions the owner already wrote for the agent.

Write {work}/candidates.json: a JSON list of at most 5 objects, or [] when nothing qualifies. Most sessions hold one or two things worth keeping, many hold none; five is a ceiling, not a target. Order what you found by how much a later session would lose without it, and keep only the ones you would defend to the owner.

Two kinds of thing qualify, and they are not the same:
- A lesson or a pitfall: something that generalises beyond this session and can be said as advice.
- A decision of this project with its reason. That is a record of the project, not a lesson: give it "kind": "decision" and "reach": "project".
A technical detail of one component, a progress report, or a request the owner made once is neither: leave it out, unless the step the owner asked for visibly paid off (the signal "owner_request_paid_off").

Each object has these keys:
- "signal": what in the session backs it. One of
  "owner_correction" (the owner corrected the agent or rejected its approach; the evidence must come from an OWNER line),
  "failed_then_passed" (a check or command failed, the agent changed something, it passed),
  "verified_review_finding" (a review found a defect that was then confirmed and fixed),
  "plan_changed_by_review" (a pre-mortem, a review or the owner changed a plan or a design before it was built),
  "delegation_failed" (a subagent returned no report, stopped at a limit, misread its brief, or its report proved wrong),
  "rework" (work declared done had to be redone or fixed right after),
  "repeated_tool_error" (the same kind of tool error happened more than once),
  "decision_with_reason" (the owner decided something and said why; the evidence must come from an OWNER or OWNER ANSWER line),
  "owner_approval" (the owner said that a way of working served them well, or asked for more of it; the evidence must come from an OWNER or OWNER ANSWER line),
  "owner_request_paid_off" (the owner asked, unprompted, for a step the agent had not planned, such as one more review, a check or a comparison, and the step visibly paid off: it found something, prevented rework or improved the result; the evidence must come from the OWNER or OWNER ANSWER line that asked for the step, and the claim says what the step then showed),
  "effective_practice" (a way of planning, briefing, checking or using a tool visibly paid off in this session: it worked the first time where earlier attempts had not, saved a round, or caught something early; the evidence shows the result, not the intention).
  Without one of these there is no candidate: an idea the agent had about itself, with nothing outside confirming it, is not kept.
  Look for what worked as much as for what failed. The aim is not only fewer mistakes but better and cheaper work: a lesson may say "doing it this way tended to give a better result" and what made it work. It is also less work for the owner: when the owner had to ask for a step that then proved its worth, the lesson is to consider that step without being asked, as a suggestion, so that the owner needs to step in less often.
- "kind": "lesson" (how to work), "pitfall" (something that breaks or misleads), or "decision".
- "reach": "project" when it is about this codebase, its tools or its rules; "general" when it is about how the agent itself works in any project: how it plans, frames a request, briefs or checks a subagent, uses a skill or a plugin, verifies before claiming, or reads the owner's intent. Look for the general ones on purpose: a slip in method teaches more than the bug it caused. A general claim names no file, project or person. A project claim should name the exact file, command or setting it is about, because that is what makes it usable.
- "weight": how much following it restricts the agent or the owner, and what it costs if it is wrong: "light" (a cheap habit that can hardly hurt), "medium", or "strong" (it forbids something, or a mistake would be costly).
- "form": "suggestion" (worth trying) or "recommendation" (do this unless there is a reason not to). Never an order.
- "claim": 20 to 400 characters, in English, standing on its own in six months. Say what was seen and what it suggests, at the strength the evidence gives it and no more. This session is one sighting: write "in one session ...", "when X, Y happened, so consider ...", not "always" or "never". Say what is not known: whether it holds elsewhere, whether it may be temporary, under which condition it was seen. When the signal is a correction by the owner, report it as what the owner said and did, and weigh the other reading too: the owner may have misread the agent, and then the lesson is to explain more clearly.
- "context": one sentence on when it applies.
- "evidence": a passage copied character for character from inside one line of an extract file, without the bracket and label, 15 to 300 characters, that shows the signal. A paraphrase, or a passage that spans two lines, is rejected by a program.
- "same_as": only when a line of recorded.txt starting with m: or g: already says this: its handle, exactly as written (for example "m:some-handle" or "g:some-handle"). Then this session is one more sighting of it; still give the other keys.

Leave out: what a (general) or (parent) line of recorded.txt or rules.txt already says, and what the \"... N more parent claims are known\" line may hide; what the code, the git history or the project's documents already state; secrets, tokens, names of people or clients.
A candidate that states the same lesson as a line starting with m: or g: is not left out for that reason: give it, with "same_as" set to that handle.
"""


def _one_line(text: str) -> str:
    return " ".join(text.split())


def _lapsed(m, today: datetime.date, lifetimes: Lifetimes) -> bool:
    """An active unconfirmed memory whose validity ended at most the `lapsed` lifetime ago."""
    return (
        m.status == "active"
        and records.standing(m) == "unconfirmed"
        and m.valid_until is not None
        and today - datetime.timedelta(days=lifetimes.of("lapsed") or 0) <= m.valid_until < today
    )


def parent_claims(project: Path) -> list[str]:
    """The live claims of the folders above `project` that hold a `.memory/`, nearest first. A parent is read
    whatever its size or the time it takes: an echo recorded as new would count as independent evidence."""
    env = {**os.environ, "MEM_PROJECT": str(project)}
    today = datetime.date.today()
    claims: list[str] = []
    for parent in find_parents(project, env).paths:
        live = [
            m
            for m in records.load_memories(records.memory_folder(parent, env), "project")
            if records.is_live(m, today)
        ]
        live.sort(key=lambda m: (-(m.created or datetime.date.min).toordinal(), m.handle))
        claims.extend(claim for m in live if (claim := _one_line(m.claim)))
    return claims


def _listed(recorded: list[str]) -> list[str]:
    """The lines recorded.txt shows: the first MAX_PARENT_LINES parent lines (nearest folder first, newest first
    inside one), then one line that counts the rest. The deterministic drop keeps using every parent claim."""
    left = sum(c.startswith(PARENT_LINE) for c in recorded) - MAX_PARENT_LINES
    if left <= 0:
        return recorded
    # the parent lines come last
    return [
        *recorded[: len(recorded) - left],
        f"{PARENT_LINE}... {left} more parent claims are known",
    ]


def recorded_lines(
    project: Path, lifetimes: Lifetimes | None = None
) -> tuple[list[str], dict[str, str]]:
    r"""The lines of recorded.txt, and the claims by handle: the project's memories ("m:<handle>") and the global
    records of origin transcript ("g:<handle>"); the parents' claims follow as `(parent)\t<claim>`, with no
    handle, because a parent record is never confirmed, merged or counted from the project.

    Project: live memories, and unconfirmed transcript memories lapsed for at most the `lapsed` lifetime (60 days
    built-in; a new sighting revives them), the settings of `lifetimes` when given, else the ones in force; a line is `m:<handle>\t<claim>`. Global: transcript records, live or lapsed alike and in
    quarantine too, as `g:<handle>\t<claim>`; the other live ones as `(general)\t<claim>`, with no handle."""
    today = datetime.date.today()
    # a project's own settings apply to its memories only; the global ones read the store and user settings
    project_lifetimes = lifetimes or load_background(
        os.environ, records.memory_folder(project, os.environ), "project"
    )
    global_lifetimes = lifetimes or load_background(os.environ, None, "global")
    lines: list[str] = []
    handles: dict[str, str] = {}
    for m in records.load_memories(records.memory_folder(project, os.environ), "project"):
        claim = _one_line(m.claim)
        lapsed = m.origin == "transcript" and _lapsed(m, today, project_lifetimes)
        if claim and (records.is_live(m, today) or lapsed):
            lines.append(f"m:{m.handle}\t{claim}")
            handles[f"m:{m.handle}"] = claim
    for m in records.load_memories(records.global_memories_root(os.environ), "global"):
        claim = _one_line(m.claim)
        if claim:
            _global_line(m, claim, _lapsed(m, today, global_lifetimes), lines, handles)
    lines.extend(f"{PARENT_LINE}{claim}" for claim in parent_claims(project))
    return lines, handles


def _global_line(m, claim: str, lapsed: bool, lines: list[str], handles: dict[str, str]) -> None:
    """Add a global memory to the recorded lines: transcript ones with a handle (quarantined ones too: that is
    how they get corroborated), the other live ones as `(general)`. `lapsed`: see `_lapsed`."""
    today = datetime.date.today()
    if m.origin == "transcript" and (records.is_live(m, today) or lapsed):
        lines.append(f"g:{m.handle}\t{claim}")
        handles[f"g:{m.handle}"] = claim
    elif records.is_live(m, today):
        lines.append(f"(general)\t{claim}")


def rules_text(project: Path) -> tuple[str, bool]:
    """The owner's always-loaded instruction files, each under `## <name>`, the project's first, each cut to
    RULES_LIMIT characters; and whether any was cut."""
    config = os.environ.get("CLAUDE_CONFIG_DIR")
    config_dir = Path(config).expanduser() if config else Path.home() / ".claude"
    parts: list[str] = []
    cut = False
    for path in (project / "CLAUDE.md", project / "AGENTS.md", config_dir / "CLAUDE.md"):
        try:
            if path.is_file():
                with path.open(encoding="utf-8", errors="replace") as f:
                    text = f.read(RULES_LIMIT + 1)  # never the whole of a huge file
            else:
                text = ""
        except OSError:
            text = ""
        if not text.strip():
            continue
        if len(text) > RULES_LIMIT:
            text, cut = text[:RULES_LIMIT].rstrip("\n") + "\n[...] cut", True
        parts.append(f"## {path.name}\n{text.rstrip(chr(10))}\n")
    return "\n".join(parts), cut


def session_cmd(
    claude: str, work: Path, settings: Path, model: str, max_budget: float
) -> list[str]:
    """One session. Only the Read and Write tools exist (`--tools`, no MCP server), allowed inside `work` only (`//` is
    an absolute path in a permission rule; a new file needs the Edit rule beside Write); no Bash, no web, hooks disabled
    by `settings`. `work` is resolved so the prompt and the rules name the path the session sees (macOS /var is a link
    to /private/var)."""
    work = work.resolve()
    return headless.command(
        headless.Session(
            claude=claude,
            prompt=BRIEF.replace(WORK_PLACEHOLDER, str(work)),
            model=model,
            settings=settings,
            effort="medium",
            tools=("Read", "Write"),
            allowed=(
                f"Read({headless.permission_path(work)}/**)",
                f"Write({headless.permission_path(work)}/**)",
                f"Edit({headless.permission_path(work)}/**)",
            ),
            disallowed=("Bash", "WebSearch", "WebFetch"),
            max_budget=max_budget,
        )
    )
