"""Differential test of the native `mem merge` against the Python launcher (Task 12i of the Rust port plan).

One machine (a project in a git repository, a store with global memories, a data folder) is built once; each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit
code, stdout, stderr and every file under the machine (records in the canonical tagged form, `.curation-log`, the
usage log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK`). The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock
and hands the call over.
"""

from __future__ import annotations

import datetime
import json
from typing import TYPE_CHECKING, Any

import pytest
from parity.usage_parity import handed_over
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
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(
    claim: str, *, kind: str = "lesson", observed: int = 2, body: str = "Body.\n", **extra: Any
) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = [
        "---",
        f"kind: {kind}",
        f"claim: {claim}",
        f"created: {day(-20)}",
        f"observed: {observed}",
    ]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", body])


def entries(*items: str) -> str:
    return "".join(f"\n- {item}" for item in items)


RECORDS: dict[str, str] = {
    "keep": record("Use the cache for builds", observed=3),
    "drop": record("Cache the builds in CI", observed=4, body="Dropped body.\n"),
    "bodiless": record("Builds are cached", observed=1, body=""),
    "blank-body": record("Builds are cached too", observed=1, body="\n\n"),
    "no-body-keep": record("Keep an empty note", body=""),
    "log-a": record(
        "Pin the compiler",
        log=entries(
            f"{day(-5)} session s1 worked",
            f"{day(-4)} session s2 seen",
            f"{day(-3)} session s3 failed",
        ),
    ),
    "log-b": record(
        "Pin the compiler version",
        log=entries(
            f"{day(-9)} session s1 worked",
            f"{day(-8)} session s2 worked",
            f"{day(-7)} session s4 seen",
            "free text entry",
        ),
    ),
    "versions-a": record(
        "Prefer small commits",
        short="'Small commits'",
        versions=entries(f"{day(-12)} Tiny commits", f"{day(-6)} Small commits"),
    ),
    "versions-b": record(
        "Prefer short commits",
        short="'Short commits'",
        versions=entries(f"{day(-12)} Other tiny", f"{day(-10)} Short commits"),
    ),
    "short-only": record("Keep short only", short="'Only short'"),
    "negated": record("Retries do not help"),
    "negating": record("Retries help"),
    "numbered": record("Use version 2 of the tool"),
    "numbered-other": record("Use version 3 of the tool"),
    "opposed": record("The check passes locally"),
    "opposing": record("The check fails locally"),
    "forgotten": record("Forgotten idea", status="forgotten", forgotten=day(-9)),
    "moved": record("Moved", moved_to="'../x/m:moved'"),
    "session": record("From a session", origin="transcript", sources=entries("session s1")),
    "session-two": record(
        "From another session", origin="transcript", sources=entries("session s2")
    ),
    "session-again": record(
        "From the same session", origin="transcript", sources=entries("session s1")
    ),
    "session-light": record(
        "From a light session", origin="transcript", weight="light", sources=entries("session s3")
    ),
    "session-keyed": record(
        "From a keyed session",
        origin="transcript",
        sources=entries("session s5 project aaaaaaaaaaaa"),
    ),
    "session-dated": record(
        "From a dated session",
        origin="transcript",
        valid_until="2026-12-20",
        sources=entries("session s6"),
    ),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "unicode": record("Café ñandú — 日本語 ✓", body="Línea ✓\n"),
}
GLOBAL = {
    "g-keep": record("Global cache rule", observed=2),
    "g-drop": record("Global caching rule", observed=5, body="Global dropped body.\n"),
    "g-negated": record("Global rule is not valid"),
    "both-keep": record("Same in both scopes"),
    "g-session-a": record(
        "Global session alpha lesson",
        origin="transcript",
        weight="strong",
        sources=entries("session s1 project aaaaaaaaaaaa"),
    ),
    "g-session-b": record(
        "Global session beta lesson",
        origin="transcript",
        sources=entries("session s2 project bbbbbbbbbbbb"),
    ),
    "g-session-c": record(
        "Global session gamma lesson",
        origin="transcript",
        sources=entries("session s1 project aaaaaaaaaaaa"),
    ),
}
IN_BOTH = {"keep", "drop"}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
        if name in IN_BOTH:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("merge-cli"))


def seed_registry(content: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        if content is None:
            path.unlink(missing_ok=True)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        project = json.dumps(str(work / "home" / "proj"))[1:-1]
        path.write_text(content.replace("PROJECT", project), encoding="utf-8", newline="\n")

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


@pytest.mark.parametrize(
    "args",
    [["--", "keep", "drop"], ["keep", "--", "drop"], ["--forc", "--", "negated", "negating"]],
    ids=["dashes", "dashes-between", "dashes-after-abbreviated-flag"],
)
def test_the_dashes_before_the_handles_are_read_as_python_reads_them(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["merge", *args])


MERGE_SCOPES = {
    "unknown-keep": (["merge", "no-such", "drop"], "project"),
    "unknown-drop": (["merge", "keep", "no-such"], "project"),
    "global-pair": (["merge", "g-keep", "g-drop"], "project"),
    "mixed-scopes": (["merge", "keep", "g-drop"], "project"),
    "mixed-scopes-reversed": (["merge", "g-drop", "keep"], "project"),
    "global-flag-project-handle": (["merge", "--global", "keep", "negated"], "project"),
    "global-flag-global-pair": (["merge", "--global", "g-keep", "g-drop"], "project"),
    "child-keep": (["merge", "child-keep", "drop"], "project"),
    "child-drop": (["merge", "keep", "child-keep"], "project"),
    "child-with-global-flag": (["merge", "--global", "g-keep", "child-keep"], "project"),
    "mixed-scopes-outside": (["merge", "keep", "g-drop"], "elsewhere"),
}


@pytest.mark.parametrize("case", list(MERGE_SCOPES))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_the_scope_does_not_hold_is_answered_as_python_answers(
    case, env, lone, machine, tmp_path
):
    args, where = MERGE_SCOPES[case]
    run_one(
        lone,
        machine,
        tmp_path,
        args,
        setup=child_project({"child-keep": RECORDS["keep"]}),
        where=where,
        env=env,
    )


def test_a_handle_only_a_child_project_holds_is_refused_naming_the_child(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["merge", "keep", "child-keep"],
        setup=child_project({"child-keep": RECORDS["keep"]}),
    )
    assert code == 2 and "belongs to the child project child (child)" in err


PAIRS = [
    ("keep", "drop"),
    ("keep", "bodiless"),
    ("keep", "blank-body"),
    ("no-body-keep", "drop"),
    ("log-a", "log-b"),
    ("log-b", "log-a"),
    ("versions-a", "versions-b"),
    ("versions-b", "versions-a"),
    ("short-only", "versions-a"),
    ("versions-a", "short-only"),
    ("keep", "forgotten"),
    ("forgotten", "keep"),
    ("crlf", "unicode"),
    ("unicode", "crlf"),
    ("datetime-record", "keep"),
    ("keep", "datetime-record"),
]


@pytest.mark.parametrize(("first", "second"), PAIRS)
def test_two_memories_merge_as_python_does(first, second, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["merge", first, second])
    assert code == 0
    assert out.startswith(f"m:{first}\tobserved ") and out.endswith(f", merged m:{second}\n")


SESSION_PAIRS = {
    "plain-keeps-a-session": ["keep", "session"],
    "session-keeps-a-plain": ["session", "keep"],
    "two-sessions": ["session", "session-two"],
    "two-sessions-reversed": ["session-two", "session"],
    "the-same-session": ["session", "session-again"],
    "a-light-session-and-another": ["session-light", "session"],
    "a-keyed-session-and-another": ["session-keyed", "session"],
    "a-session-with-an-end-date": ["session-dated", "session-two"],
    "a-session-and-an-end-date-kept": ["session", "session-dated"],
    "with-the-logs-merged": ["session", "log-a"],
}


@pytest.mark.parametrize("case", list(SESSION_PAIRS))
def test_records_from_a_session_merge_as_python_does(case, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["merge", "--force", *SESSION_PAIRS[case]])
    assert code == 0


GLOBAL_SESSION_PAIRS = {
    "two-projects-establish-the-release": ["g-session-a", "g-session-b"],
    "a-weak-global-lesson-kept": ["g-session-b", "g-session-a"],
    "the-same-project-twice": ["g-session-a", "g-session-c"],
    "a-plain-global-record-kept": ["g-keep", "g-session-a"],
}


@pytest.mark.parametrize("case", list(GLOBAL_SESSION_PAIRS))
def test_global_records_from_a_session_merge_as_python_does(case, lone, machine, tmp_path):
    args = ["merge", "--global", "--force", *GLOBAL_SESSION_PAIRS[case]]
    code, _, _ = run_one(lone, machine, tmp_path, args)
    assert code == 0


def test_the_prefix_of_a_handle_is_optional(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["merge", "m:keep", "drop"])
    assert code == 0


@pytest.mark.parametrize(
    ("keep", "drop"),
    [("negated", "negating"), ("numbered", "numbered-other"), ("opposed", "opposing")],
)
def test_claims_that_may_be_opposites_are_refused_without_force(
    keep, drop, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, ["merge", keep, drop])
    assert (code, out) == (2, "")
    assert err.startswith("mem: these claims differ in ")


@pytest.mark.parametrize(
    ("keep", "drop"),
    [("negated", "negating"), ("numbered", "numbered-other"), ("opposed", "opposing")],
)
def test_force_merges_them_anyway(keep, drop, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["merge", keep, drop, "--force"])
    assert code == 0


def test_an_abbreviated_force_merges_them_anyway(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["merge", "negated", "negating", "--forc"])
    assert code == 0


@pytest.mark.parametrize(
    "args", [["g-keep", "g-drop"], ["keep", "drop"], ["g-keep", "g-negated", "--force"]]
)
def test_global_memories_merge_with_the_global_flag(args, lone, machine, tmp_path):
    calls = [Call(["merge", "--global", *args], where=where) for where in ("project", "elsewhere")]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


def test_a_global_pair_is_refused_without_force_in_the_words_of_python(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, ["merge", "--global", "g-keep", "g-negated"])
    assert code == 2 and "differ in" in err


def test_a_moved_memory_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["merge", "moved", "keep"]), Call(["merge", "keep", "moved"])],
    )
    assert [(code, out) for code, out, _ in outcomes] == [(2, ""), (2, "")]
    assert outcomes[0][2].startswith("mem: m:moved moved to ")


def test_merging_in_a_row_writes_each_time(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["merge", "keep", "drop"]),
            Call(["merge", "keep", "bodiless"]),
            Call(["merge", "keep", "drop"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 0]


def test_the_usage_line_and_the_logs_of_both_records_are_written(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["merge", "keep", "drop"], env={"MEM_USAGE_LOG": ""})])
    work = tmp_path / "m" / "home"
    usage = (work / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("merge", "project")]
    log = (work / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert log.count('"action": "merge"') == 2


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "today": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
    "nested-values": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": [1, [2, {"a": null}], []], "e": {}}}',
    "negative-zero": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "i": -0, "f": -0.0}}',
    "non-finite": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "a": NaN, "b": 1e999, "c": -Infinity}}',
    "big-integer": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901, "m": 18446744073709551616}}',
    "repeated-key": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "k": 1, "z": 2, "k": 3}}',
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        ["merge", "keep", "drop"],
        setup=seed_registry(REGISTRIES[registry]),
    )


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher.
    `rig` is (lone, beside, machine, tmp_path)."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


DEFERRED = {
    "no-handles": (["merge"], {}),
    "one-handle": (["merge", "keep"], {}),
    "three-handles": (["merge", "keep", "drop", "bodiless"], {}),
    "same-handle": (["merge", "keep", "keep"], {}),
    "same-handle-prefixed": (["merge", "keep", "m:keep"], {}),
    "equals-form": (["merge", "keep", "drop", "--force=1"], {}),
    "unknown-option": (["merge", "keep", "drop", "--because", "x"], {}),
    "help": (["merge", "--help"], {}),
    "abbreviated-command": (["merg", "keep", "drop"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env)


def test_a_pair_is_merged_outside_any_repository_as_python_does(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["merge", "keep", "drop"], where="elsewhere")


def test_a_registry_the_port_cannot_write_back_goes_to_python_before_any_write(
    lone, beside, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    defers(
        (lone, beside, machine, tmp_path),
        ["merge", "keep", "drop"],
        setup=seed_registry(registry),
    )


SETTINGS_PROBLEMS: dict[str, tuple[str, bytes, list[str]]] = {
    "a-bad-entry": ("home/proj/.memory/mem-project.yaml", b"lifetimes:\n  lesson: 0\n", []),
    "forget-after-below-lapsed": (
        "home/store/mem-store.yaml",
        b"lifetimes:\n  forget_after: 10\n",
        [],
    ),
    "invalid-yaml": ("home/proj/.memory/mem-project.yaml", b"lifetimes: [\n", []),
    "a-key-that-is-not-text": (
        "home/config/agent-memory/settings.yaml",
        b"lifetimes:\n  1: 3\n  null: 2\n",
        [],
    ),
    "crlf-with-a-problem": (
        "home/proj/.memory/mem-project.yaml",
        b"lifetimes:\r\n  lesson: 0\r\n",
        [],
    ),
    "a-global-pair": ("home/store/mem-store.yaml", b"lifetimes:\n  lesson: 0\n", ["--global"]),
    "a-session-pair": ("home/proj/.memory/mem-project.yaml", b"lifetimes:\n  lesson: 0\n", []),
}


@pytest.mark.parametrize("case", list(SETTINGS_PROBLEMS))
def test_the_problems_in_the_settings_are_printed_before_the_answer(case, lone, machine, tmp_path):
    relative, text, extra = SETTINGS_PROBLEMS[case]
    names = {
        "a-global-pair": ("g-keep", "g-drop"),
        "a-session-pair": ("session", "session-two"),
    }.get(case, ("keep", "drop"))

    def setup(work: Path) -> None:
        path = work / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text)

    [(_, _, err)] = compare(lone, machine, tmp_path, [Call(["merge", *extra, *names])], setup)
    assert err.startswith("mem: ")


def test_the_problems_are_not_printed_when_the_claims_are_refused_first(lone, machine, tmp_path):
    """Python loads the settings after the check of the claims: a refusal there prints nothing about them."""

    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_bytes(
            b"lifetimes:\n  lesson: 0\n"
        )

    [(code, _, err)] = compare(
        lone, machine, tmp_path, [Call(["merge", "negated", "negating"])], setup
    )
    assert code == 2 and "lifetimes" not in err


def test_a_lone_carriage_return_in_the_settings_hands_the_merge_to_python(
    lone, beside, machine, tmp_path
):
    calls = [Call(["merge", "keep", "drop"])]

    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_bytes(
            b"lifetimes:\r  lesson: 0\r"
        )

    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err and code != 0 and snapshot(work) == before
