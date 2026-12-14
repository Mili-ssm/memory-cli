"""The machines `test_curate_cli.py` and `test_curate_done_cli.py` share: records, record sets and `build`."""

from __future__ import annotations

import datetime
from typing import TYPE_CHECKING, Any

from parity.write_cli_world import TODAY, Machine, init_project, pinned_env

if TYPE_CHECKING:
    from pathlib import Path


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", created: int = -20, **extra: Any) -> str:
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(created)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


TRANSCRIPT: dict[str, Any] = {"origin": "transcript", "sources": "\n- session s1"}
WORSE: dict[str, Any] = {
    "short": "'Newer wording'",
    "versions": "\n- 2026-11-01 Older wording",
    "log": "\n- 2026-11-12 session f1 failed\n- 2026-11-13 session f2 failed",
}

# a worse lesson the rules block loads: confirmed by the owner, from a transcript, with a short form
LOADED_WORSE: dict[str, Any] = {
    "origin": "transcript",
    "owner_confirmed": day(-15),
    "sources": "\n- session s1",
    **WORSE,
}
LONG_SHORT = (
    "'" + " ".join(["Keep this long rule in mind when you work on it."] * 2) + "'"
)  # under the 120 of a short form

PROJECT_QUEUE = {
    "cache-a": record("The cache retries failed requests three times before giving up"),
    "cache-b": record("The cache never retries failed requests before giving up"),
    "cache-c": record("The cache retries failed requests 3 times before giving up"),
    "gone-1": record(
        "Use the blue widget for the nightly export job", status="refuted", refuted=day(-30)
    ),
    "gone-2": record("Use the blue widget for the nightly export job"),
    "state-old": record(
        "The migration of the billing service is in progress", kind="state", created=-9
    ),
    "state-new": record(
        "The migration of the billing service is finished", kind="state", created=-2
    ),
    "often": record("Run the formatter before every commit in this project", observed=5),
    "stale": record("Old pitfall about the legacy parser", kind="pitfall", created=-200),
    "unconf-1": record("A transcript lesson one", weight="strong", **TRANSCRIPT),
    "unconf-2": record("A transcript lesson two", weight="strong", **TRANSCRIPT),
    "unconf-3": record("A transcript lesson three", **TRANSCRIPT),
    "moved": record(
        "Came from another project", moved_from="'/elsewhere/proj/old'", moved_on=day(-3)
    ),
    "unread": record("Short form nobody read", short="'Read me'", short_by="model"),
    "cold": record("Ended a month ago", valid_until=day(-30)),
    "forgotten": record("Ended long ago", valid_until=day(-100)),
    "nofill": record("A strong transcript lesson", weight="strong", **TRANSCRIPT),
}
GLOBAL_QUEUE = {
    "g-pending": record(
        "A lesson awaiting triage",
        owner_confirmed=day(-3),
        triage="pending",
        triage_reason="'looks local'",
        **TRANSCRIPT,
    ),
    "g-pending-b": record(
        "Another awaiting triage", owner_confirmed=day(-3), triage="pending", **TRANSCRIPT
    ),
    "g-quarantined": record("Still in quarantine", valid_until=day(9), **TRANSCRIPT),
    "g-cold": record("A cold global one", valid_until=day(-30)),
    "g-same-1": record("Prefer small commits when changing the parser"),
    "g-same-2": record("Prefer big commits when changing the parser"),
}
FIVE = {f"plain-{n}": record(f"A plain lesson number {n} about topic{n}") for n in range(5)}
WORSE_ONE = {"worse": record("A lesson that got worse", **WORSE)}
WORSE_LOADED = {"worse": record("A lesson that got worse", **LOADED_WORSE)}
WORSE_REWORDED = {
    "worse-a": record("Worse and reworded by the machine", reworded="2026-11-01", **LOADED_WORSE),
    "worse-b": record("Worse after an older rewording", reworded=day(-30), **LOADED_WORSE),
    "worse-c": record(
        "Worse, rewording could not be written", reword_failed="2026-11-01", **LOADED_WORSE
    ),
}
# the cap of the rules block (3200 characters) is used up by the first lessons: the worse one is left out
WORSE_CAPPED = {
    **{
        f"fill-{n:02d}": record(
            f"Filler lesson {n}",
            origin="transcript",
            owner_confirmed=day(-15),
            weight="strong",
            short=LONG_SHORT,
        )
        for n in range(40)
    },
    "worse": record("A lesson that got worse", **{**LOADED_WORSE, "weight": "weak"}),
}

SETS: dict[str, tuple[dict[str, str], dict[str, str]]] = {
    "empty": ({}, {}),
    "queue": (PROJECT_QUEUE, GLOBAL_QUEUE),
    "five": (FIVE, {}),
    "worse": (WORSE_ONE, {}),
    "worse-loaded": (WORSE_LOADED, {}),
    "worse-global": ({}, WORSE_LOADED),
    "worse-both": (WORSE_LOADED, {"w-global": WORSE_LOADED["worse"]}),
    "worse-reworded": (WORSE_REWORDED, {}),
    "worse-capped": (WORSE_CAPPED, {}),
    "global-only": ({}, GLOBAL_QUEUE),
}


def build(root: Path, project_records: dict[str, str], global_records: dict[str, str]) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in project_records.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in global_records.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine
