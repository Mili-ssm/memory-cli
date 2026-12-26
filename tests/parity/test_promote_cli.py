"""Differential test of the native `mem promote` against the Python launcher.

One machine (a project in a git repository, a store with global memories, a data folder) is built once; each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit
code, stdout, stderr and every file under the machine (records in the canonical tagged form, `.curation-log`, the
usage log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK`). The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock
and hands the call over. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import datetime
import json
import subprocess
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


def record(claim: str, *, kind: str = "lesson", **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}", "observed: 3"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


RECORDS: dict[str, str] = {
    "live-lesson": record("A live lesson"),
    "other-lesson": record("Another lesson", context="'Seen while   testing'"),
    "spaced": record("'  Padded   claim\twith  gaps  '", context="'  two   words  '"),
    "unicode": record("Café ñandú — 日本語 ✓", context="'Niño  ✓'"),
    "empty-context": record("No context here", context="''"),
    "promoted": record("Already promoted", promote="done", general="g-lesson"),
    "no-promote": record("Marked not to promote", promote="'no'"),
    "extra-keys": record("Keys the engine does not know", color="blue"),
    "decision": record("A decision", kind="decision"),
    "forgotten": record("A forgotten one", status="forgotten", forgotten=day(-9)),
    "moved": record("A moved memory", moved_to="'../elsewhere/live-lesson'"),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "both-scopes": record("In both scopes"),
}
GLOBAL_ONLY = {
    "g-lesson": record("A global lesson", context="'From   somewhere'"),
    "g-other": record("Another global lesson"),
    "g-bad": "not a record\n",
}
IN_BOTH = {"both-scopes"}
MARKABLE = [
    "live-lesson",
    "other-lesson",
    "spaced",
    "unicode",
    "empty-context",
    "promoted",
    "no-promote",
    "extra-keys",
    "decision",
    "forgotten",
    "crlf",
    "both-scopes",
    "g-lesson",
]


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
    for name, text in GLOBAL_ONLY.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("promote-cli"))


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- the draft ------------------------------------------------------------------------------------------------


@pytest.mark.parametrize("handles", [
    ["live-lesson"],
    ["m:other-lesson"],
    ["spaced"],
    ["unicode"],
    ["empty-context"],
    ["live-lesson", "other-lesson", "spaced"],
    ["g-lesson"],
    ["forgotten"],
    ["live-lesson", "g-other"],
    ["both-scopes"],
    ["crlf"],
])  # fmt: skip
def test_the_draft_is_printed_as_python_prints_it(handles, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["promote", *handles])
    assert code == 0 and out.startswith("Draft for: mem remember --global")


def test_a_draft_names_the_memories_of_a_global_scope_only(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["promote", "g-lesson", "g-other"])
    assert code == 0 and "m:g-other" in out


def test_a_draft_ignores_a_registry_the_port_cannot_write_back(lone, machine, tmp_path):
    """A draft never touches `projects.json` in Python, so a registry only Python could rewrite does not defer it."""
    big = "1" * 50  # an integer past 128 bits: the port cannot write it back
    content = f'{{"proj": {{"path": "PROJECT", "seen": "2026-12-01", "big": {big}}}}}'
    code, out, _ = run_one(
        lone, machine, tmp_path, ["promote", "live-lesson"], setup=seed_registry(content)
    )
    assert code == 0 and out.startswith("Draft for: mem remember --global")


def test_a_draft_writes_nothing_but_the_lock(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["promote", "live-lesson"])])
    work = tmp_path / "m"
    assert not (work / "home" / "proj" / ".memory" / ".curation-log").exists()
    assert not (work / "home" / "data" / "usage" / "log.jsonl").exists()


# --- the marks ------------------------------------------------------------------------------------------------


@pytest.mark.parametrize("flag", ["--no", "--done"])
@pytest.mark.parametrize("handle", MARKABLE)
def test_a_memory_is_marked_as_python_marks_it(flag, handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["promote", flag, handle])
    text = "not to be promoted" if flag == "--no" else "promoted"
    assert (code, out) == (0, f"m:{handle.removeprefix('m:')}\t{text}\n")


@pytest.mark.parametrize("to", ["g-lesson", "m:g-other", "both-scopes", ""])
def test_a_memory_promoted_to_a_global_one_records_it(to, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["promote", "--done", "--to", to, "live-lesson"])
    assert code == 0


@pytest.mark.parametrize(
    "args",
    [
        ["promote", "--no", "--done", "live-lesson"],
        ["promote", "--no", "--done", "--to", "g-lesson", "live-lesson"],
        ["promote", "--done", "live-lesson", "other-lesson", "g-lesson"],
        ["promote", "m:live-lesson", "g-other", "--no"],
        ["--root", "NOWHERE", "promote", "--no", "live-lesson"],
    ],
    ids=["both", "both-to", "three", "options-last", "root-not-a-folder"],
)
def test_the_options_combine_as_python_combines_them(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, args)


@pytest.mark.parametrize(
    "args",
    [
        ["promote", "--done", "--to=g-lesson", "live-lesson"],
        ["promote", "--don", "live-lesson"],
        ["promote", "--n", "live-lesson"],
        ["promote", "--no", "--no", "live-lesson"],
        ["promote", "--done", "--to", "g-lesson", "--to", "g-other", "live-lesson"],
        ["promote", "--", "live-lesson"],
        ["promote", "--no", "--", "live-lesson", "other-lesson"],
    ],
    ids=[
        "equals-form",
        "abbreviation",
        "abbreviated-no",
        "repeated-flag",
        "repeated-to",
        "dashes",
        "dashes-two",
    ],
)
def test_the_forms_the_shared_reader_normalizes_are_marked_natively(args, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, args)
    assert code == 0


def test_a_refusal_after_a_mark_keeps_the_mark_as_python_does(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["promote", "--no", "live-lesson", "missing", "other-lesson"]
    )
    assert code == 2 and out == "m:live-lesson\tnot to be promoted\n"
    assert err == "mem: no memory named missing\n"


def test_marking_twice_writes_both_times(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["promote", "--no", "live-lesson"]),
            Call(["promote", "--done", "--to", "g-lesson", "live-lesson"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_the_usage_line_and_the_log_of_each_record_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["promote", "--no", "live-lesson", "g-lesson"], env={"MEM_USAGE_LOG": ""})],
    )
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [
        ("promote", "project"),
        ("promote", "global"),
    ]
    log = (work / "home" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert '"action": "promote"' in log and '"t": "2026-12-06T08:00:00Z"' in log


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


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["promote", "--no", "live-lesson"])],
        seed_registry(REGISTRIES[registry]),
    )


def test_a_global_memory_leaves_the_registry_alone(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["promote", "--no", "g-lesson"])],
        seed_registry(REGISTRIES["old-day"]),
    )
    registry = (tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8")
    assert "2026-12-01" in registry


# --- the refusals ---------------------------------------------------------------------------------------------

REFUSALS = {
    "to-without-done": (
        ["promote", "--to", "g-lesson", "live-lesson"],
        "mem: --to goes with --done.\n",
    ),
    "to-without-done-no": (["promote", "--no", "--to", "g-lesson", "live-lesson"], None),
    "to-in-no-global": (["promote", "--done", "--to", "live-lesson", "other-lesson"], None),
    "to-missing": (["promote", "--done", "--to", "m:nope", "live-lesson"], None),
    "to-unreadable": (["promote", "--done", "--to", "g-bad", "live-lesson"], None),
    "to-refused-first": (["promote", "--to", "nope", "missing"], None),
    "missing-draft": (["promote", "missing"], "mem: no memory named missing\n"),
    "missing-mark": (["promote", "--no", "m:missing"], "mem: no memory named m:missing\n"),
    "moved-draft": (["promote", "moved"], None),
    "moved-mark": (["promote", "--no", "moved"], None),
    "unreadable-draft": (["promote", "g-bad"], None),
    "unreadable-mark": (["promote", "--no", "g-bad"], None),
    "draft-refused-last": (["promote", "live-lesson", "missing"], None),
}


@pytest.mark.parametrize("case", list(REFUSALS))
def test_a_refusal_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    args, expected = REFUSALS[case]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert code != 0 and err.startswith("mem: ")
    if expected is not None:
        assert (out, err) == ("", expected)


def test_a_handle_held_by_a_child_project_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["promote", "--no", "child-only"],
        setup=child_project({"child-only": record("Held by the child")}),
    )
    assert code == 2 and not out and "belongs to the child project" in err


def test_a_handle_held_by_a_parent_project_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        inner = work / "home" / "proj" / "inner"
        (inner / ".memory").mkdir(parents=True)
        subprocess.run(["git", "-C", str(inner), "init", "-q", "-b", "main"], check=True)
        (work / "home" / "proj" / ".memory" / "parent-only.md").write_bytes(
            record("Held by the parent").encode("utf-8")
        )

    code, out, err = run_one(
        lone, machine, tmp_path, ["promote", "parent-only"], where="proj/inner", setup=setup
    )
    assert code == 2 and not out and "belongs to the parent project" in err


def test_a_record_in_a_read_only_store_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    memories = str(machine.root / "home" / "store" / "memories")
    for args in (["promote", "g-lesson"], ["promote", "--no", "g-lesson"]):
        calls = [Call(args, env={"MEM_MEMORIES": memories})]
        [(code, out, err)] = compare(lone, machine, tmp_path, calls, setup)
        assert code == 2 and not out and "the memories folder is inside the store" in err


def test_the_sandbox_does_not_change_a_mark(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["promote", "--no", "live-lesson"], env={"MEM_SANDBOX": "1"}
    )
    assert code == 0


# --- what the binary leaves to Python -----------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls)
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


DEFERRED = {
    "no-handle": ["promote"],
    "only-flags": ["promote", "--no"],
    "help": ["promote", "--help"],
    "unknown-option": ["promote", "--bogus", "live-lesson"],
    "abbreviated-command": ["promot", "live-lesson"],
    "missing-value": ["promote", "live-lesson", "--to"],
    "dash-value": ["promote", "--done", "live-lesson", "--to", "-x"],
    "handles-apart": ["promote", "live-lesson", "--no", "other-lesson"],
    "handles-apart-by-value": ["promote", "live-lesson", "--to", "g-lesson", "other-lesson"],
    "same-handle-twice": ["promote", "--no", "live-lesson", "live-lesson"],
    "same-handle-with-prefix": ["promote", "--no", "live-lesson", "m:live-lesson"],
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    if case.startswith("same-handle"):
        work = reset(machine, tmp_path / "lone")
        [(code, out, err)] = execute(lone, machine, work, [Call(DEFERRED[case])])
        # one memory is marked once, however often it is named
        assert (code, out) == (0, "m:live-lesson\tnot to be promoted\n"), (out, err)
        return
    defers((lone, beside, machine, tmp_path), DEFERRED[case])
