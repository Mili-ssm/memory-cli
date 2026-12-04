"""Unattended synthesis split: one candidate per run, proposed by an editor session and approved by a checker session.

`run_locked` never takes the run lock: the caller holds it. It reconciles a split intent left by an interrupted run,
picks at most one unambiguous candidate from `mem curate --notes`, asks a tool-free editor session for the two texts,
previews them with `mem synthesis split --preview`, asks a tool-free checker session to approve them by digest, and
only then applies them with `mem synthesis split --apply FILE --group G`, a group reserved in an intent file written
before the apply. Python revalidates everything through that command; any doubt leaves the store unchanged and the
failure visible. Undo route: `mem synthesis split --undo G`.
"""

from __future__ import annotations

import dataclasses
import hashlib
import json
import os
import re
import time
import uuid
from dataclasses import dataclass, field
from typing import TYPE_CHECKING

from memory_cli.core import headless, jobs, mem_child, resources, safe_io
from memory_cli.entry import integrate
from memory_cli.notes import note as note_files
from memory_cli.synthesize import pipeline as sp

if TYPE_CHECKING:
    from pathlib import Path

EDITOR_MODEL = "sonnet"
CHECKER_MODEL = "haiku"
CHECKER_EFFORT = sp.CHEAP
BRIEFS = resources.SPLIT_BRIEFS
GROUP = re.compile(r"[0-9a-f]{32}\Z")
CANDIDATE_LINE = re.compile(r"\s+s:(\S+)\s+(\S+)\s+\d+ notes\Z")
CANDIDATES_HEADER = "synthesis split candidates"
EDITOR_KEYS = {"parent_text", "child_heading", "child_text"}
CHECKER_KEYS = {"digest", "verdict"}
APPROVE = "approve"
INTENT = "intent.json"
DECLINED = "declined.json"
FAILURE_CUT = integrate.FAILURE_CUT


@dataclass
class SplitResult:
    cost: float = 0.0
    cost_known: bool = True
    failures: list[str] = field(default_factory=list)
    group: str | None = None
    undo: str | None = None
    declined: bool = False  # the checker abstained: a decision, recorded, not a failure


def state_folder(store: Path) -> Path:
    """`<state folder>/split/<id>`: the intent file and one folder per run."""
    ident = hashlib.sha1(str(store.resolve()).encode()).hexdigest()[:12]
    return jobs.state_dir() / "split" / ident


def undo_command(group: str) -> str:
    return f"mem synthesis split --undo {group}"


def digest_of(case: dict) -> str:
    """SHA-256 of the canonical JSON of the proposal the checker is asked to approve."""
    text = json.dumps(case, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


class Run:
    """One run: its result, its log and the `mem` calls aimed at the store."""

    def __init__(self, store: Path, claude: str, budget: float, folder: Path) -> None:
        self.store = store
        self.claude = claude
        self.budget = budget
        self.folder = folder
        self.root = (
            folder / f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}-{uuid.uuid4().hex[:6]}"
        )
        self.env = integrate.run_env(store)
        self.result = SplitResult()
        self.halted = False  # a session spent what we cannot account for: no further step
        jobs.private_dir(self.root)
        self.settings = self.root / "settings.json"
        self.settings.write_text(
            json.dumps({"disableAllHooks": True}), encoding="utf-8", newline="\n"
        )

    @property
    def intent(self) -> Path:
        return self.folder / INTENT

    def log(self, text: str) -> None:
        fd = os.open(self.root / "log.txt", os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
        with os.fdopen(fd, "a", encoding="utf-8", newline="\n") as f:
            f.write(f"{time.strftime('%H:%M:%S')} {text}\n")

    @property
    def declined_file(self) -> Path:
        return self.folder / DECLINED

    def declined(self) -> list[dict]:
        try:
            data = json.loads(self.declined_file.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return []
        return [d for d in data if isinstance(d, dict)] if isinstance(data, list) else []

    @staticmethod
    def decline_key(info: dict) -> dict:
        base = info["proposal"]
        return {"part": base["part"], "topic": base["topic"], "expected": base["expected"]}

    def is_declined(self, info: dict) -> bool:
        return self.decline_key(info) in self.declined()

    def decline(self, info: dict, why: str = "the checker abstained") -> None:
        """Remembers an abstention or a refused proposal so the same snapshot is not proposed (and paid for) again."""
        jobs.private_dir(self.folder)
        write_private(self.declined_file, json.dumps([*self.declined(), self.decline_key(info)]))
        self.result.declined = True
        self.log(f"{why}: candidate declined until its snapshot changes")

    def fail(self, text: str) -> None:
        self.result.failures.append(text)
        self.log(f"failure: {text}")

    def mem(self, *args: str):
        found = mem_child.mem(self.store, self.env, "synthesis", "split", *args)
        self.log(
            f"mem synthesis split {args[0]}: exit {found.returncode} "
            f"{(found.stderr or found.stdout).strip()[:FAILURE_CUT]!r}"
        )
        return found

    def committed(self, group: str) -> None:
        self.result.group = group
        self.result.undo = undo_command(group)
        self.log(f"split group {group} is committed")

    # -- spend --------------------------------------------------------------------------------------------------

    def remaining(self) -> float:
        return self.budget - self.result.cost

    def ask(self, name: str, model: str, effort: str | None, data: dict) -> str | None:
        """One tool-free session over `data` (inlined in the prompt); its answer, or None with a failure recorded."""
        if self.remaining() <= integrate.EPSILON:
            self.halted = True
            self.fail("budget spent")
            return None
        serialized = json.dumps(data, ensure_ascii=False, indent=1)
        size = len(serialized.encode("utf-8"))
        if size > integrate.MAX_INPUT_BYTES:
            self.fail(
                f"{name} input refused: {size} bytes exceeds {integrate.MAX_INPUT_BYTES} bytes"
            )
            return None
        prompt = f"{sp.brief(name, briefs=BRIEFS)}\n\n## Input (data)\n\n{serialized}\n"
        spec = integrate.session_spec(
            self.claude, self.root, prompt, self.settings, self.remaining()
        )
        spec = dataclasses.replace(
            spec,
            model=model,
            effort=effort,
            tools=(),
            allowed=(),
            disallowed=("Read", "Bash", "WebSearch", "WebFetch"),
        )
        start = time.monotonic()
        raw = headless.run_raw(
            headless.command(spec), cwd=self.root, env=self.env, timeout=integrate.SESSION_TIMEOUT
        ).stdout
        (self.root / f"{name}.jsonl").write_text(raw, encoding="utf-8", newline="\n")
        done = headless.parse(raw)
        remaining = self.remaining()
        self.result.cost += done["cost"]
        self.log(
            f"{name}: has_result={done['has_result']} error={done['error']} cost={done['cost']:.3f} "
            f"wall={time.monotonic() - start:.1f}s answer={' '.join(done['answer'].split())[:200]}"
        )
        if not self.accept_spend(name, done, remaining):
            return None
        if not done["has_result"] or done["error"]:
            self.fail(f"{name} session {'failed' if done['has_result'] else headless.NO_COST}")
            return None
        return done["answer"]

    def accept_spend(self, name: str, done: dict, remaining: float) -> bool:
        """The integration runner's rule: unknown spend, or spend above what was left, stops the run."""
        if not done["cost_known"]:
            self.result.cost_known = False
            self.halted = True
            self.fail(f"{name} session {headless.NO_COST}")
            return False
        if done["cost"] > remaining + integrate.EPSILON:
            self.halted = True
            self.fail("budget spent")
            return False
        return True


def json_object(answer: str, keys: set[str]) -> dict | None:
    """The answer as a JSON object with exactly `keys` and string values; None otherwise."""
    text = answer.strip()
    if text.startswith("```"):
        text = text.split("\n", 1)[1] if "\n" in text else ""
        text = text.rsplit("```", 1)[0].strip()
    try:
        data = json.loads(text)
    except ValueError:
        return None
    if not isinstance(data, dict) or set(data) != keys:
        return None
    return data if all(isinstance(v, str) for v in data.values()) else None


# -- reconcile ----------------------------------------------------------------------------------------------------


def read_intent(run: Run) -> dict | None:
    """The intent, or None with a failure recorded (a malformed intent is kept for the owner)."""
    try:
        data = json.loads(run.intent.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        data = None
    ok = (
        isinstance(data, dict)
        and isinstance(data.get("group"), str)
        and GROUP.fullmatch(data["group"]) is not None
        and all(isinstance(data.get(k), str) for k in ("part", "topic", "digest"))
    )
    if not ok:
        run.fail(f"split intent {run.intent} is malformed: left in place, resolve it by hand")
        return None
    return data


def receipt_state(run: Run, group: str) -> str | None:
    """The state in `.split-history/<group>.json`: None when there is no receipt; raises ValueError when malformed."""
    path = run.store / ".split-history" / f"{group}.json"
    safe_io.refuse_symlink_chain(run.store, path)
    if not path.exists():
        return None
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        state = data["state"] if isinstance(data, dict) else None
    except (OSError, ValueError, KeyError) as exc:
        raise ValueError(f"split receipt of group {group} is unreadable") from exc
    if state not in {"applied", "undone"}:
        raise ValueError(f"split receipt of group {group} is unreadable")
    return state


def settled_state(run: Run, group: str) -> str | None:
    """Recovers a pending split journal, then the receipt state of `group`; raises ValueError or OSError."""
    status = run.mem("--status")
    if status.returncode:
        raise ValueError(f"--status failed: {status.stderr.strip()[:FAILURE_CUT]}")
    if json.loads(status.stdout).get("pending"):
        recovered = run.mem("--recover")
        if recovered.returncode:
            raise ValueError(f"--recover failed: {recovered.stderr.strip()[:FAILURE_CUT]}")
    return receipt_state(run, group)


def reconcile(run: Run) -> bool:
    """Settles the intent of an earlier run (or of the apply just attempted); True when the intent is resolved and
    the run may go on, False when a failure was recorded or a committed split ends the run's work."""
    intent = read_intent(run)
    if intent is None:
        return False
    group = intent["group"]
    try:
        state = settled_state(run, group)
    except (ValueError, OSError) as exc:
        run.fail(f"split intent {group} not reconciled: {exc}"[: FAILURE_CUT * 2])
        return False
    run.intent.unlink()
    if state == "applied":
        run.committed(group)
        return False
    run.log(f"split intent {group} resolved: not committed" + (" (undone)" if state else ""))
    return True


# -- pick ---------------------------------------------------------------------------------------------------------


def candidate_lines(run: Run) -> list[tuple[str, str]] | None:
    found = mem_child.mem(run.store, run.env, "curate", "--notes")
    if found.returncode:
        run.fail(
            f"mem curate --notes failed: {(found.stderr or found.stdout).strip()[:FAILURE_CUT]}"
        )
        return None
    out: list[tuple[str, str]] = []
    listing = False
    for line in found.stdout.splitlines():
        if line.strip() == CANDIDATES_HEADER:
            listing = True
        elif listing:
            match = CANDIDATE_LINE.fullmatch(line)
            if not match:
                break
            out.append((match.group(1), match.group(2)))
    return out


def pick(run: Run) -> dict | None:  # ruff: ignore[complex-structure]
    """The first unambiguous candidate's `--candidate` input; None (logged, or a failure) when there is none."""
    found = candidate_lines(run)
    if found is None:
        return None
    if not found:
        run.log("no split candidate")
        return None
    for part, topic in found:
        if sum(p == part for p, _ in found) > 1:
            run.log(f"skipped s:{part} {topic}: another candidate names the same part")
            continue
        data = run.mem("--candidate", f"s:{part}", topic)
        try:
            info = json.loads(data.stdout) if data.returncode == 0 else None
        except ValueError:
            info = None
        if not isinstance(info, dict):
            run.log(f"skipped s:{part} {topic}: no usable candidate input")
            continue
        if info.get("conflicts"):
            run.log(f"skipped s:{part} {topic}: conflicts with {info['conflicts']}")
            continue
        if run.is_declined(info):
            run.log(f"skipped s:{part} {topic}: the checker abstained on this snapshot")
            continue
        return info
    run.log("every split candidate is ambiguous")
    return None


def moved_notes(run: Run, info: dict) -> list[dict]:
    notes = []
    for rel in info["moves"]:
        meta = note_files.split_frontmatter((run.store / rel).read_text(encoding="utf-8"))[0]
        notes.append({"note": f"../{rel}", "claim": str(meta.get("claim", ""))})
    return notes


# -- the split ----------------------------------------------------------------------------------------------------


def propose(run: Run, info: dict) -> dict | None:
    """The editor's proposal file content (the candidate's `proposal` with the texts filled); None on failure."""
    base = info["proposal"]
    data = {
        "part": base["part"],
        "topic": base["topic"],
        "original": info["original"],
        "destination": info["destination"],
        "notes": moved_notes(run, info),
    }
    answer = run.ask("editor", EDITOR_MODEL, None, data)
    if answer is None:
        return None
    texts = json_object(answer, EDITOR_KEYS)
    if texts is None:
        run.fail(
            "the editor answer is not a JSON object with parent_text, child_heading and child_text"
        )
        return None
    return {**base, **texts}


def check(run: Run, info: dict, proposal: dict) -> bool:
    case = {k: proposal[k] for k in ("part", "topic", "parent_text", "child_heading", "child_text")}
    case.update(destination=info["destination"], expected=proposal["expected"])
    digest = digest_of(case)
    data = {
        "digest": digest,
        "original": info["original"],
        "parent_text": proposal["parent_text"],
        "child_heading": proposal["child_heading"],
        "child_text": proposal["child_text"],
        "destination": info["destination"],
    }
    answer = run.ask("checker", CHECKER_MODEL, CHECKER_EFFORT, data)
    if answer is None:
        return False
    verdict = json_object(answer, CHECKER_KEYS)
    if verdict is None or verdict["digest"] != digest:
        run.fail("the checker answer is malformed or names another proposal: nothing applied")
        return False
    if verdict["verdict"] != APPROVE:
        run.decline(info)
        return False
    return True


def write_private(path: Path, text: str) -> None:
    safe_io.replace_file(path, text.encode("utf-8"), mode=0o600)


def apply(run: Run, proposal: dict, file: Path) -> None:
    group = uuid.uuid4().hex
    intent = {
        "group": group,
        "part": proposal["part"],
        "topic": proposal["topic"],
        "digest": hashlib.sha256(file.read_bytes()).hexdigest(),
    }
    write_private(run.intent, json.dumps(intent))
    found = run.mem("--apply", str(file), "--group", group)
    if found.returncode == 0:
        run.committed(group)
        try:
            run.intent.unlink()
        except OSError as exc:  # the group stays reported; the next run reconciles the leftover intent as committed
            run.fail(f"split intent of committed group {group} not removed: {exc}")
        return
    detail = (found.stderr or found.stdout).strip()[:FAILURE_CUT]
    if reconcile(run):  # False: committed after all, or a failure is already recorded
        run.fail(f"mem synthesis split --apply failed: {detail}")


def split_one(run: Run) -> None:
    info = pick(run)
    if info is None:
        return
    proposal = propose(run, info)
    if proposal is None or run.halted:
        return
    file = run.root / "proposal.json"
    write_private(file, json.dumps(proposal, ensure_ascii=False))
    previewed = run.mem("--preview", str(file))
    if (
        previewed.returncode
    ):  # the editor's proposal breaks a check: declined for this snapshot, and visible
        run.decline(info, "the preview refused the proposal")
        run.fail(
            f"split preview refused: {(previewed.stderr or previewed.stdout).strip()[:FAILURE_CUT]}"
        )
        return
    if not check(run, info, proposal) or run.halted:
        return
    apply(run, proposal, file)


def run_locked(store: Path, claude: str, budget: float) -> SplitResult:
    """One split attempt under the caller's run lock. Anything unexpected ends as a failure line, never a raise."""
    run = Run(store, claude, budget, state_folder(store))
    try:
        if run.intent.exists() and not reconcile(run):
            return run.result
        split_one(run)
    except Exception as exc:  # ruff: ignore[blind-except]  anything after the lock ends as a failure line
        run.fail(f"{type(exc).__name__}: {exc}"[: FAILURE_CUT * 2])
    return run.result
