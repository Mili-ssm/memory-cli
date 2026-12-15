"""Differential test of the native `mem confirm` / `mem observe` against the Python launcher (Task 12a2 of the Rust port plan).

One machine (a project in a git repository, a store with global memories, a data folder) is built once. Each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary, so both start from
the same bytes and the same paths. Compared: exit code, stdout, stderr; every file under the machine (records in the
canonical tagged form, types and key order kept, with the byte-equality rate reported; `.curation-log`, the usage
log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK` + `MEM_TEST_NOW`). The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing and
hands the call over (its lone run names the missing launcher and the machine stays as it was), and that `mem-py`
beside it gives Python's answer. A last test runs Python and Rust `confirm` on one memory in a loop and checks that
no `observed` increment is lost. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import concurrent.futures
import datetime
import json
import os
import subprocess
import sys
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import frontmatter
from memory_cli.memories import write
from parity import yaml_canon
from parity.write_cli_world import (
    BYTE_RATE,
    LAUNCHER,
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
from support.paths import ENGINE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import (
        Run,
    )

pytestmark = pytest.mark.slow


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", observed: int | None = 2, **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}"]
    if observed is not None:
        lines.append(f"observed: {observed}")
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


FINDING: dict[str, Any] = {"kind": "finding", "sources": "\n- https://example.org/a"}
RECORDS: dict[str, str] = {
    "live-lesson": record("A live lesson"),
    "live-finding": record("A finding without end", **FINDING),
    "finding-soon": record("A finding ending soon", valid_until=day(10), **FINDING),
    "finding-later": record("A finding ending later", valid_until=day(300), **FINDING),
    "state-ended": record("A state that ended", kind="state", valid_until=day(-3)),
    "state-cold": record("A state long past", kind="state", valid_until=day(-45)),
    "state-forgotten-age": record("A state past forget_after", kind="state", valid_until=day(-90)),
    "manual-ended": record("Manual and past", valid_until=day(-5), valid_until_set="manual"),
    "manual-future": record("Manual and ahead", valid_until=day(40), valid_until_set="manual"),
    "manual-none-state": record(
        "State with no end by hand", kind="state", valid_until_set="manual"
    ),
    "forgotten": record("A forgotten one", status="forgotten", forgotten=day(-9)),
    "refuted": record("A refuted one", status="refuted", refuted=day(-9)),
    "decision": record("A decision", kind="decision", observed=7),
    "pitfall": record("A pitfall", kind="pitfall", observed=1),
    "last-date": record("Last observed as a date", last_observed=day(-4)),
    "last-string": record("Last observed as a string", last_observed=f"'{day(-4)}'"),
    "no-observed": record("No observed key", observed=None),
    "big-observed": record("A large count", observed=99999999999999999999999),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "bom": "﻿" + record("A BOM record"),
    "unicode": record("Café ñandú — 日本語 ✓"),
    "extra-keys": record("Keys the engine does not know", color="blue", short="'A short form'"),
    "transcript": record(
        "A transcript lesson", origin="transcript", sources="\n- session s1", weight="light"
    ),
    "transcript-ended": record(
        "A transcript lesson ended",
        origin="transcript",
        sources="\n- session s1\n- session s2",
        valid_until=day(-3),
    ),
    "transcript-unconfirmed": record(
        "A transcript lesson one session shows",
        origin="transcript",
        sources="\n- session s1",
        valid_until=day(20),
    ),
    "transcript-confirmed": record(
        "A transcript lesson the owner confirmed",
        origin="transcript",
        sources="\n- session s1",
        owner_confirmed=day(-2),
    ),
    "transcript-forgotten": record(
        "A forgotten transcript lesson",
        origin="transcript",
        sources="\n- session s1",
        status="forgotten",
        forgotten=day(-9),
    ),
    "transcript-manual-past": record(
        "A transcript lesson with a manual past end",
        origin="transcript",
        sources="\n- session s1",
        valid_until=day(-5),
        valid_until_set="manual",
    ),
    "transcript-end-set": record(
        "A transcript lesson with an end",
        origin="transcript",
        weight="light",
        sources="\n- session s1",
        valid_until=day(20),
    ),
    "transcript-logged": record(
        "A transcript lesson with cases",
        origin="transcript",
        weight="light",
        sources="\n- session s1 project aaaaaaaaaaaa\n- session s2",
        log="\n- 2026-12-01 session s1 worked\n- 2026-12-02 session s2 seen",
    ),
    "live-sessioned": record(
        "A lesson that names a session", sources="\n- session s1\n- notes.txt"
    ),
    "no-newline-body": record("A body with no final line break").replace(
        "Body line.\n", "Body line."
    ),
    "empty-body": record("A lesson with no body").replace("Body line.\n", ""),
    "sources-odd": record("Sources that need quoting", sources="\n- '123'\n- 'a: b'\n- -dash"),
    "moved": record("A moved memory", moved_to="'../elsewhere/live-lesson'"),
    "moved-bare": record("Moved with no folder", moved_to="live-lesson"),
    "both-scopes": record("In both scopes"),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "datetime-zulu": record("A datetime with Z", reviewed="2026-12-01T10:00:00Z"),
    "datetime-offset": record("A datetime with an offset", reviewed="2026-12-01 10:00:00 +05:30"),
    "datetime-fraction": record("A seven-digit fraction", reviewed="2026-12-01T10:00:00.1234567"),
    "datetime-hour": record("A single-digit hour", reviewed="2026-1-5T9:00:00"),
    "ae": record("Under a name with a dash", kind="constraint"),
}
GLOBAL_ONLY = {
    "g-lesson": record("A global lesson"),
    "g-finding": record("A global finding", valid_until=day(5), **FINDING),
    "g-quarantined": record(
        "A global transcript lesson still unconfirmed",
        origin="transcript",
        sources="\n- session s1",
    ),
    "g-manual": record("Global manual end", valid_until=day(-2), valid_until_set="manual"),
    "g-strong": record(
        "A strong global transcript lesson",
        origin="transcript",
        weight="strong",
        sources="\n- session s1",
    ),
    "g-released": record(
        "A global transcript lesson already released",
        origin="transcript",
        sources="\n- session s1",
        released=day(-4),
    ),
    "g-triage": record(
        "A global transcript lesson awaiting triage",
        origin="transcript",
        sources="\n- session s1",
        triage="pending",
        valid_until=day(9),
    ),
}
# project records that also exist in the global scope
IN_BOTH = {
    "live-lesson",
    "both-scopes",
    "finding-soon",
    "transcript",
    "transcript-unconfirmed",
    "transcript-end-set",
    "live-sessioned",
    "crlf",
    "no-newline-body",
    "empty-body",
    "sources-odd",
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
        if name in IN_BOTH:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL_ONLY.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    # records the engine's own writer made, and one the CLI wrote and rewrote
    for scope, folder in (("project", project_folder), ("global", global_folder)):
        write.write_memory(
            folder,
            scope,
            kind="pitfall",
            claim=f"Engine written in {scope}",
            body="Why it matters.\n",
            today=TODAY - datetime.timedelta(days=3),
            context="where it applies",
        )
        write.write_memory(
            folder,
            scope,
            kind="finding",
            claim=f"Engine written finding in {scope}",
            body="",
            today=TODAY - datetime.timedelta(days=3),
            sources=["https://example.org/b"],
        )
    cli(machine, "remember", "--global", "--kind", "lesson", "--claim", "CLI written lesson")
    cli(machine, "observe", "--global", "cli-written-lesson", today=day(-1))
    cli(machine, "remember", "--kind", "decision", "--claim", "CLI written project decision")
    cli(machine, "observe", "cli-written-project-decision", today=day(-2))
    return machine


def cli(machine: Machine, *args: str, today: str | None = None) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= machine.env | {"PYTHONPATH": str(ENGINE), "MEM_SANDBOX": "1", "MEM_USAGE_LOG": "0"}
    env["MEM_TODAY"] = today or day(-3)
    done = subprocess.run(
        [sys.executable, "-m", "memory_cli", *args],
        capture_output=True,
        text=True,
        env=env,
        cwd=machine.project,
        check=False,
        timeout=120,
    )
    assert done.returncode == 0, (args, done.stderr)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("confirm-cli"))


def seed_registry(content: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        if content is None:
            path.unlink(missing_ok=True)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        # as JSON holds it: a Windows path doubles its backslashes
        project = json.dumps(str(work / "home" / "proj"))[1:-1]
        path.write_text(content.replace("PROJECT", project), encoding="utf-8")

    return setup


NATIVE_HANDLES = [
    "live-lesson",
    "live-finding",
    "datetime-record",
    "datetime-zulu",
    "datetime-offset",
    "datetime-fraction",
    "datetime-hour",
    "finding-soon",
    "finding-later",
    "state-ended",
    "state-cold",
    "state-forgotten-age",
    "manual-ended",
    "manual-future",
    "manual-none-state",
    "forgotten",
    "refuted",
    "decision",
    "pitfall",
    "last-date",
    "last-string",
    "no-observed",
    "crlf",
    "bom",
    "unicode",
    "extra-keys",
    "transcript",
    "transcript-ended",
    "both-scopes",
    "ae",
    "engine-written-in-project",
    "engine-written-finding-in-project",
    "cli-written-project-decision",
]


@pytest.mark.parametrize("command", ["confirm", "observe"])
@pytest.mark.parametrize("handle", NATIVE_HANDLES)
def test_a_project_memory_is_confirmed_as_python_does(command, handle, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call([command, handle])])
    assert code == 0
    assert out.startswith(f"m:{handle}\tobserved ")


@pytest.mark.parametrize("handle", ["live-lesson", "m:live-lesson", "m:finding-soon"])
def test_the_prefix_of_a_handle_is_optional(handle, lone, machine, tmp_path):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(["confirm", handle])])
    assert code == 0


GLOBAL_HANDLES = [
    "g-lesson",
    "g-finding",
    "g-quarantined",
    "g-manual",
    "both-scopes",
    "engine-written-in-global",
    "engine-written-finding-in-global",
    "cli-written-lesson",
]


@pytest.mark.parametrize("handle", GLOBAL_HANDLES)
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_a_global_memory_is_confirmed_as_python_does(handle, where, lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone, machine, tmp_path, [Call(["observe", "--global", handle], where=where)]
    )
    assert code == 0


@pytest.mark.parametrize(
    "words",
    [
        [command, handle]
        for command in ("confirm", "observe")
        for handle in ("g-lesson", "g-finding", "g-quarantined")
    ],
)
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_a_handle_found_only_in_global_is_confirmed_without_the_flag(
    words, where, lone, machine, tmp_path
):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(words, where=where)])
    assert code == 0


@pytest.mark.parametrize("handle", ["g-quarantined", "g-lesson"])
def test_the_owner_confirms_a_global_handle_without_the_flag(handle, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["confirm", handle, "--by-owner"])


@pytest.mark.parametrize("handle", ["live-lesson", "both-scopes"])
def test_a_handle_in_both_scopes_means_the_project_one_without_the_flag(
    handle, lone, machine, tmp_path
):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(["confirm", handle])])
    assert code == 0


def test_a_root_that_is_not_a_folder_changes_nothing_for_a_memory(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone, machine, tmp_path, [Call(["--root", "NOWHERE", "confirm", "live-lesson"])]
    )
    assert code == 0


def test_an_empty_memories_variable_falls_through_to_the_store_in_both(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson"], env={"MEM_MEMORIES": ""})],
    )
    assert code == 0


def test_the_global_flag_picks_the_scope_of_a_handle_in_both(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "both-scopes"]), Call(["confirm", "--global", "both-scopes"])],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_a_repeated_confirm_the_same_day_counts_twice(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["confirm", "state-ended"]),
            Call(["observe", "state-ended"]),
            Call(["confirm", "state-ended"]),
        ],
    )
    assert [out.split("\t")[1].split(";")[0].strip() for _, out, _ in outcomes] == [
        "observed 3",
        "observed 4",
        "observed 5",
    ]


def test_a_confirm_on_a_later_day_renews_again(lone, machine, tmp_path):
    later = {"MEM_TODAY": day(40)}
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "finding-soon"]), Call(["confirm", "finding-soon"], env=later)],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_the_usage_line_and_the_log_of_the_record_are_written(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["confirm", "live-lesson"], env={"MEM_USAGE_LOG": ""})])
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [json.loads(line)["cmd"] for line in usage] == ["confirm"]
    log = (work / "home" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert '"action": "confirm"' in log and '"t": "2026-12-06T08:00:00Z"' in log


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "today": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
    "extra-key": '{\n  "a": {\n    "path": "/x/a",\n    "seen": "2026-01-01"\n  },\n  "proj": {\n    "path": "PROJECT",\n    "tag": "x",\n    "seen": "2026-12-01"\n  }\n}\n',
    "no-seen": '{\n  "proj": {\n    "path": "PROJECT"\n  }\n}\n',
    "name-taken": '{\n  "proj": {\n    "path": "/elsewhere/proj",\n    "seen": "2026-12-01"\n  }\n}\n',
    "empty": "{}\n",
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
    "nested-values": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": [1, [2, {"a": null}], []], "e": {}}}',
    "negative-zero": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "i": -0, "f": -0.0}}',
    "non-finite": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "a": NaN, "b": 1e999, "c": -Infinity}}',
    "big-integer": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901, "m": 18446744073709551616}}',
    "repeated-key": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "k": 1, "z": 2, "k": 3}}',
    "float-entry": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01",\n    "n": 1.5,\n    "m": 1e-07\n  }\n}\n',
    # Python reads no registry here and goes on with none, writing nothing back
    "unreadable": "{oops",
    "wrong-shape": '{"proj": {"seen": "2026-12-01"}}',
}
# the registry flags a project the store holds no folder for: Python stops with one line on stderr
LINKED_REGISTRY = '{"proj": {"path": "PROJECT", "link": "slug", "seen": "2026-12-01"}}'


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "live-lesson"])],
        seed_registry(REGISTRIES[registry]),
    )


def test_a_project_the_registry_links_to_a_folder_the_store_lacks_is_refused_as_python_refuses(
    lone, machine, tmp_path
):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "live-lesson"])],
        seed_registry(LINKED_REGISTRY),
    )


def test_a_global_memory_leaves_the_registry_alone(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson"])],
        seed_registry(REGISTRIES["old-day"]),
    )
    registry = (tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8")
    assert "2026-12-01" in registry


@pytest.mark.parametrize("handle", ["moved", "moved-bare"])
def test_a_moved_memory_is_refused_in_the_words_of_python(handle, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["confirm", handle])])
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: m:{handle} moved to ")


def test_a_settings_layer_changes_the_renewal(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_text(
            "lifetimes:\n  finding: 20\n  lesson: 15\n", encoding="utf-8"
        )
        (work / "home" / "config" / "agent-memory").mkdir(parents=True, exist_ok=True)
        (work / "home" / "config" / "agent-memory" / "settings.yaml").write_text(
            "lifetimes:\n  state: 12\n", encoding="utf-8"
        )

    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", name]) for name in ("live-finding", "live-lesson", "state-ended")],
        setup,
    )
    assert [out.split("\t")[0] for _, out, _ in outcomes] == [
        "m:live-finding",
        "m:live-lesson",
        "m:state-ended",
    ]


def run_one(lone, machine, tmp_path, args, **options):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)])
    return code, out, err


@pytest.mark.parametrize(
    "args",
    [["--", "live-lesson"], ["--glob", "--", "g-lesson"], ["--for", "7d", "--", "live-lesson"]],
    ids=["dashes", "dashes-after-abbreviated-flag", "dashes-after-option"],
)
def test_the_dashes_before_the_handle_are_read_as_python_reads_them(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["confirm", *args])


NOT_IN_THE_SCOPE = {
    "unknown": ["confirm", "no-such-memory"],
    "by-owner-unknown": ["confirm", "no-such-memory", "--by-owner"],
    "empty": ["confirm", ""],
    "global-missing": ["confirm", "--global", "no-such-memory"],
    "global-flag-project-handle": ["confirm", "--global", "decision"],
    "child": ["confirm", "child-lesson"],
    "child-with-global-flag": ["confirm", "--global", "m:child-lesson"],
}


@pytest.mark.parametrize("case", list(NOT_IN_THE_SCOPE))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_not_in_the_chosen_scope_is_refused_as_python_refuses_it(
    case, env, lone, machine, tmp_path
):
    [(code, _, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(NOT_IN_THE_SCOPE[case], env=env)],
        child_project({"child-lesson": RECORDS["live-lesson"]}),
    )
    assert code == 2
    assert ("belongs to the child project child (child)" in err) == (
        case.startswith("child") and not env
    )


BY_OWNER_PROJECT = [
    "transcript",
    "transcript-unconfirmed",
    "transcript-end-set",
    "transcript-manual-past",
    "transcript-ended",
]
BY_OWNER_GLOBAL = [
    "g-quarantined",
    "g-strong",
    "g-released",
    "g-triage",
    "transcript",
    "transcript-unconfirmed",
]


@pytest.mark.parametrize("command", ["confirm", "observe"])
@pytest.mark.parametrize("handle", BY_OWNER_PROJECT)
def test_the_owner_confirms_a_project_transcript_lesson(command, handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [command, handle, "--by-owner"])
    assert (code, out.split("\t")[1].split("\n")[0]) == (0, "confirmed by the owner")


@pytest.mark.parametrize("handle", BY_OWNER_GLOBAL)
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_the_owner_confirms_a_global_transcript_lesson(handle, where, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["confirm", "--global", handle, "--by-owner"], where=where
    )
    assert code == 0


@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_the_owner_cannot_confirm_a_global_lesson_written_through_the_cli(
    where, lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["confirm", "--global", "cli-written-lesson", "--by-owner"],
        where=where,
    )
    assert code == 2


def test_the_owner_confirming_twice_changes_nothing_and_answers_3(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["confirm", "transcript", "--by-owner"]),
            Call(["confirm", "transcript", "--by-owner"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 3]
    assert "already confirmed by the owner" in outcomes[1][1]


def test_a_lesson_already_confirmed_by_the_owner_answers_3(lone, machine, tmp_path):
    code, out, _ = run_one(
        lone, machine, tmp_path, ["confirm", "transcript-confirmed", "--by-owner"]
    )
    assert (code, out) == (
        3,
        "m:transcript-confirmed\talready confirmed by the owner: nothing changed\n",
    )


BY_OWNER_REFUSED = {
    "not-a-transcript": ["confirm", "live-lesson", "--by-owner"],
    "not-active": ["confirm", "transcript-forgotten", "--by-owner"],
    "with-source": ["confirm", "transcript", "--by-owner", "--source", "session s9"],
    "with-until": ["confirm", "transcript", "--by-owner", "--until", "2027-01-01"],
    "with-for": ["confirm", "transcript", "--by-owner", "--for", "3d"],
    "with-for-default": ["confirm", "transcript", "--by-owner", "--for", "default"],
    "with-note": ["confirm", "transcript", "--by-owner", "--note", "text"],
    "global-not-a-transcript": ["confirm", "--global", "g-lesson", "--by-owner"],
}


@pytest.mark.parametrize("case", list(BY_OWNER_REFUSED))
def test_the_refusals_of_by_owner_are_python_words(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, BY_OWNER_REFUSED[case])
    assert (code, out) == (2, "")
    assert err.startswith("mem: ")


UNTIL_HANDLES = [
    "live-lesson",
    "live-finding",
    "finding-later",
    "state-ended",
    "manual-ended",
    "manual-none-state",
    "transcript",
    "transcript-ended",
    "crlf",
    "extra-keys",
]


@pytest.mark.parametrize(
    "case",
    [
        (c, h, u)
        for h in UNTIL_HANDLES
        for c, u in (("confirm", "2027-03-01"), ("observe", "2020-01-01"))
    ],
    ids="-".join,
)
def test_until_sets_a_date_chosen_by_hand(case, lone, machine, tmp_path):
    command, handle, until = case
    code, _, _ = run_one(lone, machine, tmp_path, [command, handle, "--until", until])
    assert code == 0


@pytest.mark.parametrize("until", ["20270301", "2027-W09-1", "2027-03-01"])
def test_until_takes_the_forms_of_python_date_parsing(until, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["confirm", "live-lesson", "--until", until])
    assert code == 0


FOR_VALUES = ["3d", "36500d", "none", "default"]
FOR_HANDLES = [
    "live-lesson",
    "live-finding",
    "state-ended",
    "state-cold",
    "manual-ended",
    "manual-none-state",
    "transcript",
    "transcript-unconfirmed",
    "transcript-ended",
]


@pytest.mark.parametrize("value", FOR_VALUES)
@pytest.mark.parametrize("handle", FOR_HANDLES)
def test_for_chooses_the_end_by_a_span_none_or_the_default(value, handle, lone, machine, tmp_path):
    [(code, _out, err)] = compare(
        lone, machine, tmp_path, [Call(["observe", handle, "--for", value])]
    )
    assert code in {0, 2}, err
    if handle == "transcript-unconfirmed":
        assert code == 2 and "confirmed only by another session" in err


def test_for_default_on_an_unconfirmed_transcript_lesson_gives_its_standing_end(
    lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["confirm", "transcript-ended", "--for", "default"]
    )
    assert code == 0


def test_for_default_follows_the_settings_of_the_kind(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_text(
            "lifetimes:\n  state: 12\n  unconfirmed: 9\n", encoding="utf-8"
        )

    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["confirm", "state-cold", "--for", "default"]),
            Call(["confirm", "transcript-ended", "--for", "default"]),
        ],
        setup,
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


END_CONFLICTS = {
    "until-and-for": ["confirm", "live-lesson", "--until", "2027-01-01", "--for", "3d"],
    "unconfirmed-transcript-until": ["confirm", "transcript-unconfirmed", "--until", "2027-01-01"],
    "note-without-source": ["confirm", "live-lesson", "--note", "text"],
    "outcome-without-source": ["confirm", "live-lesson", "--outcome", "worked"],
    "seen-on-without-source": ["confirm", "live-lesson", "--seen-on", "2026-12-01"],
    "empty-source": ["confirm", "live-lesson", "--source", " "],
    "future-seen-on": ["confirm", "live-lesson", "--source", "x", "--seen-on", "2026-12-07"],
    "source-of-a-forgotten-memory": ["confirm", "forgotten", "--source", "https://x.example"],
}


@pytest.mark.parametrize("case", list(END_CONFLICTS))
def test_option_conflicts_are_refused_in_the_words_of_python(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, END_CONFLICTS[case])
    assert (code, out) == (2, "")
    assert err.startswith("mem: ")


PLAIN_SOURCES = [
    ["--source", "session s9"],
    ["--source", "https://example.org/new"],
    ["--source", "  padded source  "],
    ["--source", "session s1"],
    ["--source", "Session   S1"],
    ["--source", "notes.txt"],
    ["--source", "session s9", "--note", "Seen again   in\tanother session"],
    ["--source", "session s9", "--note", "  "],
    ["--source", "session s9", "--note", "Línea con ñ ✓"],
    ["--source", "session s1", "--note", "text of a counted source"],
    ["--source", "session s9", "--outcome", "worked"],
    ["--source", "session s9", "--outcome", "failed", "--seen-on", "2026-12-01"],
    ["--source", "session s9", "--seen-on", "2026-12-06"],
    ["--source", "session s9", "--until", "2027-02-01"],
    ["--source", "session s1", "--until", "2027-02-01"],
    ["--source", "session s9", "--for", "none"],
    ["--source", "session s1", "--for", "default"],
]
SOURCE_HANDLES = [
    "live-lesson",
    "live-sessioned",
    "finding-soon",
    "state-ended",
    "manual-ended",
    "crlf",
    "no-newline-body",
    "empty-body",
    "sources-odd",
    "extra-keys",
]


@pytest.mark.parametrize("options", PLAIN_SOURCES, ids=lambda o: " ".join(o)[:40])
@pytest.mark.parametrize("handle", ["live-sessioned", "live-lesson", "crlf", "state-ended"])
def test_a_source_is_added_to_a_memory_that_is_not_from_a_transcript(
    handle, options, lone, machine, tmp_path
):
    code, _, err = run_one(lone, machine, tmp_path, ["confirm", handle, *options])
    assert code in {0, 3}, err


TRANSCRIPT_SOURCES = [
    ["--source", "session s9"],
    ["--source", "session s1"],
    ["--source", "Session   S9", "--note", "Seen again   in\tanother session"],
    ["--source", "session s9 project aaaaaaaaaaaa"],
    ["--source", "session s1 project aaaaaaaaaaaa"],
    ["--source", "session s1 project aaaaaaaaaaaa", "--outcome", "failed"],
    ["--source", "session s9", "--outcome", "worked", "--seen-on", "2026-12-01"],
    ["--source", "session s1", "--outcome", "worked"],
    ["--source", "session s1", "--outcome", "seen"],
    ["--source", "session s2", "--outcome", "seen"],
    ["--source", "session s2", "--outcome", "failed", "--until", "2027-02-01"],
    ["--source", "session s1", "--until", "2027-02-01"],
    ["--source", "session s9", "--for", "none"],
    ["--source", "session s9", "--until", "2027-02-01"],
    ["--source", "notes.txt"],
    ["--source", "it's a note"],
    ["--source", "session s9 project zz"],
    ["--source", "ñandú ✓\t"],
    ["--source", "  "],
]
TRANSCRIPT_HANDLES = [
    "transcript",
    "transcript-ended",
    "transcript-unconfirmed",
    "transcript-confirmed",
    "transcript-forgotten",
    "transcript-manual-past",
    "transcript-logged",
]


@pytest.mark.parametrize("options", TRANSCRIPT_SOURCES, ids=lambda o: " ".join(o)[:60])
@pytest.mark.parametrize("handle", TRANSCRIPT_HANDLES)
def test_a_source_on_a_transcript_lesson_is_a_sighting_as_python_writes_it(
    handle, options, lone, machine, tmp_path
):
    code, _, err = run_one(lone, machine, tmp_path, ["confirm", handle, *options])
    assert code in {0, 2, 3}, err


@pytest.mark.parametrize("handle", ["g-quarantined", "g-strong", "g-released", "g-triage"])
@pytest.mark.parametrize(
    "options",
    [
        ["--source", "session s9"],
        ["--source", "session s9 project bbbbbbbbbbbb"],
        ["--source", "session s1 project bbbbbbbbbbbb", "--outcome", "worked"],
        ["--source", "session s1"],
    ],
    ids=lambda o: " ".join(o)[:60],
)
def test_a_source_on_a_global_transcript_lesson_is_a_sighting_as_python_writes_it(
    handle, options, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, ["confirm", "--global", handle, *options], where="project")


@pytest.mark.parametrize("handle", SOURCE_HANDLES)
def test_a_source_and_a_note_are_written_in_python_order_and_form(handle, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["confirm", handle, "--source", "session s9", "--note", "A  note", "--until", "2027-05-05"],
    )
    assert code == 0


def test_a_repeated_source_answers_3_in_both(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["confirm", "live-lesson", "--source", "session s9"]),
            Call(["observe", "live-lesson", "--source", "session  s9"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 3]


@pytest.mark.parametrize("handle", ["g-lesson", "both-scopes", "sources-odd"])
def test_a_source_on_a_global_memory(handle, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["confirm", "--global", handle, "--source", "session s9", "--note", "clean text"],
    )
    assert code == 0


def test_a_clean_note_on_a_global_memory_makes_the_terms_list_as_python_does(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "config" / "agent-memory" / "forbidden-terms").unlink(missing_ok=True)

    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson", "--source", "x", "--note", "clean"])],
        setup,
    )
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def test_a_clean_note_refused_afterwards_still_leaves_the_terms_list_made(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "config" / "agent-memory" / "forbidden-terms").unlink(missing_ok=True)

    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson", "--note", "clean"])],
        setup,
    )
    assert code == 2
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def terms(text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode() if isinstance(text, str) else text)

    return setup


@pytest.mark.parametrize(
    "text", ["unrelated\n", "soft[state]: zebra\n", "# header\n\n"], ids=["hard", "kind", "blank"]
)
def test_a_note_that_matches_no_term_goes_through_on_a_global_memory(text, lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson", "--source", "x", "--note", "the Zebra"])],
        terms(text),
    )
    assert code == 0


@pytest.mark.parametrize(("text", "code"), [("zebra\n", 4), ("soft: ZEBRA\n", 5)])
def test_a_note_with_a_forbidden_term_is_refused_as_python_refuses_it(
    text, code, lone, machine, tmp_path
):
    calls = [Call(["confirm", "--global", "g-lesson", "--source", "x", "--note", "the Zebra"])]
    [(got, out, err)] = compare(lone, machine, tmp_path, calls, terms(text))
    assert got == code and not out and err.startswith("mem: ")


SECRET_NOTES = {
    "note-with-a-secret": [
        "confirm",
        "live-lesson",
        "--source",
        "x",
        "--note",
        "password: hunter2hunter2",
    ],
    "note-with-a-secret-alone": ["confirm", "live-lesson", "--note", "ghp_" + "a" * 30],
    "by-owner-note-with-a-secret": [
        "confirm",
        "transcript",
        "--by-owner",
        "--note",
        "token = abcdefghijkl",
    ],
}


@pytest.mark.parametrize("case", list(SECRET_NOTES))
def test_a_note_with_a_secret_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(SECRET_NOTES[case])])
    assert code != 0 and not out and err.startswith("mem: ")


def test_an_unreadable_list_of_terms_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    calls = [Call(["confirm", "--global", "g-lesson", "--source", "x", "--note", "the Zebra"])]
    [(got, out, err)] = compare(lone, machine, tmp_path, calls, terms(b"\xff\xfe not utf-8\n"))
    assert got == 2 and not out and err.startswith("mem: the forbidden-terms list cannot be read (")
    assert err.endswith("); nothing was written.\n")


def test_a_term_does_not_stop_a_note_on_a_project_memory(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "live-lesson", "--source", "x", "--note", "the Zebra"])],
        terms("zebra\n"),
    )
    assert code == 0


DEFERRED = {
    "until-not-a-date": (["confirm", "live-lesson", "--until", "soon"], {}),
    "until-not-a-real-day": (["confirm", "live-lesson", "--until", "2027-02-30"], {}),
    "until-padded": (["confirm", "live-lesson", "--until", " 2027-01-01"], {}),
    "for-zero": (["confirm", "live-lesson", "--for", "0d"], {}),
    "for-too-long": (["confirm", "live-lesson", "--for", "36501d"], {}),
    "for-word": (["confirm", "live-lesson", "--for", "week"], {}),
    "outcome-unknown": (["confirm", "live-lesson", "--source", "x", "--outcome", "lost"], {}),
    "seen-on-not-a-day": (
        ["confirm", "live-lesson", "--source", "x", "--seen-on", "2026-02-30"],
        {},
    ),
    "seen-on-week-form": (
        ["confirm", "live-lesson", "--source", "x", "--seen-on", "2026-W49-1"],
        {},
    ),
    "repeated-option": (["confirm", "live-lesson", "--for", "3d", "--for", "4d"], {}),
    "dash-value": (["confirm", "live-lesson", "--source", "x", "--note", "-text"], {}),
    "missing-value": (["confirm", "live-lesson", "--for"], {}),
    "no-handle": (["confirm"], {}),
    "two-handles": (["confirm", "live-lesson", "pitfall"], {}),
    "help": (["confirm", "--help"], {}),
    "unknown-option": (["confirm", "live-lesson", "--bogus"], {}),
    "huge-count": (["confirm", "big-observed"], {}),
    "abbreviated-command": (["conf", "live-lesson"], {}),
}


SPELLINGS = {
    "equals-form": ["confirm", "live-lesson", "--for=3d"],
    "abbreviation": ["confirm", "live-lesson", "--glob"],
    "abbreviated-for": ["confirm", "live-lesson", "--fo", "3d"],
    "abbreviated-by-owner": ["confirm", "transcript", "--by-o"],
}


@pytest.mark.parametrize("case", list(SPELLINGS))
def test_an_abbreviated_option_or_an_equals_form_is_read_natively(case, lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(SPELLINGS[case])])


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    calls = [Call(args, env=env)]
    compare(beside, machine, tmp_path / "beside", calls)
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert "mem-py" in err and code != 0


@pytest.mark.parametrize("args", [["--for", "3d"], ["--for", "default"]])
def test_an_end_past_the_year_9999_goes_to_python_before_the_lock(args, lone, machine, tmp_path):
    # Python raises an OverflowError there: only the binary's half is checked
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    calls = [Call(["confirm", "finding-soon", *args], env={"MEM_TODAY": "9999-12-30"})]
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err and code != 0
    assert snapshot(work) == before and sorted(work.rglob("memory-write.lock")) == locks


PROJECT_SETTINGS = "home/proj/.memory/mem-project.yaml"
USER_SETTINGS = "home/config/agent-memory/settings.yaml"
STORE_SETTINGS = "home/store/mem-store.yaml"
SETTINGS_PROBLEMS: dict[str, tuple[str, bytes, list[str]]] = {
    "a-bad-entry": (PROJECT_SETTINGS, b"lifetimes:\n  finding: 0\n", ["confirm", "live-lesson"]),
    "the-record-kind-is-the-bad-one": (
        PROJECT_SETTINGS,
        b"lifetimes:\n  finding: 0\n  bogus: 1\n",
        ["confirm", "live-finding"],
    ),
    "forget-after-below-lapsed": (
        STORE_SETTINGS,
        b"lifetimes:\n  forget_after: 10\n",
        ["confirm", "live-lesson"],
    ),
    "invalid-yaml": (PROJECT_SETTINGS, b"lifetimes: {state: 3\n", ["confirm", "live-lesson"]),
    "a-key-that-is-not-text": (
        USER_SETTINGS,
        b"lifetimes:\n  1: 3\n  null: 2\n",
        ["confirm", "live-lesson"],
    ),
    "crlf-with-a-problem": (
        PROJECT_SETTINGS,
        b"lifetimes:\r\n  finding: 0\r\n",
        ["confirm", "live-lesson"],
    ),
    "a-refusal-after-the-problems": (
        PROJECT_SETTINGS,
        b"lifetimes:\n  finding: 0\n",
        ["confirm", "live-lesson", "--note", "x"],
    ),
    "observe": (PROJECT_SETTINGS, b"lifetimes:\n  finding: 0\n", ["observe", "live-lesson"]),
    "a-global-memory": (
        STORE_SETTINGS,
        b"lifetimes:\n  lesson: 0\n",
        ["confirm", "--global", "g-lesson"],
    ),
}


@pytest.mark.parametrize("case", list(SETTINGS_PROBLEMS))
def test_the_problems_in_the_settings_are_printed_before_the_answer(case, lone, machine, tmp_path):
    relative, text, args = SETTINGS_PROBLEMS[case]

    def setup(work: Path) -> None:
        (work / relative).write_bytes(text)

    [(_, _, err)] = compare(lone, machine, tmp_path, [Call(args)], setup)
    assert err.startswith("mem: ")


def test_a_lone_carriage_return_in_the_settings_goes_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / PROJECT_SETTINGS).write_bytes(b"lifetimes:\r  finding: 0\r")

    compare(beside, machine, tmp_path / "beside", [Call(["confirm", "live-lesson"])], setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(_, _, err)] = execute(lone, machine, work, [Call(["confirm", "live-lesson"])])
    assert "mem-py" in err and snapshot(work) == before


def test_a_handle_held_nowhere_outside_any_repository_is_refused_natively(lone, machine, tmp_path):
    """No project, no children and no parent that holds it: nothing is left for Python to name."""
    compare(lone, machine, tmp_path / "lone", [Call(["confirm", "decision"], where="elsewhere")])


def test_a_registry_the_port_cannot_write_back_goes_to_python_before_the_record_is_written(
    lone, beside, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    calls = [Call(["confirm", "live-lesson"])]
    compare(beside, machine, tmp_path / "beside", calls, seed_registry(registry))
    work = reset(machine, tmp_path / "lone")
    seed_registry(registry)(work)
    before = snapshot(work)
    [(_, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err and snapshot(work) == before


def test_a_read_only_store_goes_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    calls = [Call(["confirm", "--global", "g-lesson"], env={"MEM_MEMORIES": "STORE/memories"})]

    # MEM_MEMORIES is resolved against the copy: spell it out
    def spelled(command: list[str], work: Path) -> list[Run]:
        return execute(
            command,
            machine,
            work,
            [Call(calls[0].args, env={"MEM_MEMORIES": str(work / "home" / "store" / "memories")})],
        )

    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        before = snapshot(work)
        outcomes.append((spelled(command, work), snapshot(work) == before))
    (py_run, py_unchanged), (rs_run, rs_unchanged) = outcomes
    assert py_unchanged and rs_unchanged
    assert "read-only" in py_run[0][2] and "mem-py" in rs_run[0][2]
    del beside


def test_the_write_lock_held_by_python_makes_the_binary_wait_and_answer_busy(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    # the Python side of the lock is proven by `test_write_lock_cross`; here the Rust side of this command
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    hold = subprocess.Popen(
        [*lone, "__hold-write-lock"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    )
    assert hold.stdout is not None and hold.stdin is not None
    assert hold.stdout.readline().strip() == "held"
    try:
        done = subprocess.run(
            [*lone, "confirm", "live-lesson"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 6
    assert done.stderr.startswith("mem: another mem command is writing memories (waited 2 s)")


def test_python_and_rust_confirm_on_one_memory_lose_no_increment(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    path = work / "home" / "proj" / ".memory" / "live-lesson.md"
    start = 2
    rounds = 8
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}

    def loop(command: list[str]) -> list[int]:
        codes = []
        for _ in range(rounds):
            done = subprocess.run(
                [*command, "confirm", "live-lesson"],
                capture_output=True,
                text=True,
                env=env,
                cwd=work / "home" / "proj",
                check=False,
                timeout=120,
            )
            codes.append(done.returncode)
        return codes

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        both = list(pool.map(loop, [[str(LAUNCHER)], lone]))
    assert both == [[0] * rounds, [0] * rounds]
    parts = frontmatter.split(path.read_text("utf-8"))
    assert parts is not None
    observed = yaml_canon.load(parts.head, "safe")
    assert ["int", str(start + 2 * rounds)] in [
        value for _, value in observed[1] if isinstance(value, list)
    ]


def test_the_byte_rate_of_the_written_records_is_reported(capsys):
    with capsys.disabled():
        print(f"\nrecords written by both implementations: {BYTE_RATE}")
