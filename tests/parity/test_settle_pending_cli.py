"""Differential test of the native `mem settle pending` against the Python launcher (Task 14 P2).

One machine (a store with global memories) is built once; each case seeds a fresh copy, runs the command through
`mem-py`, resets the copy and runs the Rust binary. Compared: exit code, stdout, stderr, every file and folder
(`.settle-state.json` and `.gitignore` as bytes) and the modes of the state and the lock. The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary leaves the machine
as it was (no lock, no state, no `.gitignore`) and hands the call over.

`cmd_settle` reads `time.time()` itself, so `MEM_TEST_NOW` does not reach `last_apply`: the one float a run sets is
checked to be the clock of the test and masked, every other byte is compared.
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import stat
import sys
import time
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core.platform import locks
from parity.refusals_w2a import refused_natively
from parity.usage_parity import assert_same_outcomes, handed_over
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Generator
    from pathlib import Path

pytestmark = pytest.mark.slow

STATE = ".settle-state.json"
LOCK = ".settle-lock"
IGNORE = ".gitignore"
SETTLE_LINES = ".settle-log\n.settle-state.json\n.settle-lock\n.merge_file_*\n"
LAST_APPLY = re.compile(rb'"last_apply": ([0-9][0-9.e+-]*)')
PENDING = ["settle", "pending"]
CLOCK_WINDOW = 600.0  # seconds between the clock of the test and the one a run read


def record(claim: str, created: str = "2026-11-01", **extra: str) -> str:
    lines = ["---", "kind: lesson", f"claim: {claim}", f"created: {created}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body.\n"])


RECORDS = {
    "judged-a": record("Cache the build output between runs"),
    "new-b": record("Cache the build output between runs always", "2026-11-02"),
    "new-c": record("Use the staging database for the demo"),
    "judged-d": record("Retries help the upload"),
    "new-e": record("Retries do not help the upload", "2026-11-03"),
    "same-f": record("Rotate the signing keys every quarter"),
    "same-g": record("Rotate the signing keys every quarter always"),
    "web-h": record("Cache the build output between runs often", "2026-11-09", origin="web"),
    "quarantined-i": record(
        "Cache the build output between runs sometimes",
        origin="transcript",
        sources="\n- session s1",
    ),
    "forgotten-j": record(
        "Cache the build output between runs never", status="forgotten", forgotten="2026-11-02"
    ),
    "broken-k": "---\nclaim: [oops\n---\n",
}
JUDGED = ["judged-a", "judged-d", "same-f"]


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    folder = machine.store / "memories"
    folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("settle-pending-cli"))


def memories(work: Path) -> Path:
    return work / "home" / "store" / "memories"


def state_text(**changes: Any) -> str:
    return json.dumps({"judged": JUDGED, "last_apply": None, "acked": 0, "offered": None} | changes)


def raw_state(tail: str, judged: list[str] = JUDGED) -> str:
    """A state text written by hand, with values `json.dumps` of a Python dict could not spell."""
    return f'{{"judged": {json.dumps(judged)}, {tail}}}'


def seeded(state: str | bytes | None, *more: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        if isinstance(state, str):
            (memories(work) / STATE).write_text(state, encoding="utf-8", newline="\n")
        elif state is not None:
            (memories(work) / STATE).write_bytes(state)
        for step in more:
            step(work)

    return setup


def ignore_file(text: str | bytes, *, in_store: bool = True) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "store" if in_store else memories(work)
        (folder / ".git").mkdir(exist_ok=True)
        data = text if isinstance(text, bytes) else text.encode("utf-8")
        (folder / IGNORE).write_bytes(data)

    return setup


def git_in(where: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "store" if where == "store" else memories(work)
        (folder / ".git").mkdir()

    return setup


def masked(files: dict[str, Any], clock: float) -> dict[str, Any]:
    """The snapshot with the `last_apply` a run set replaced by a mark, after checking it is the clock of the test."""
    out = dict(files)
    for name, data in files.items():
        if not name.endswith(STATE) or not isinstance(data, bytes):
            continue
        found = LAST_APPLY.search(data)
        if found and abs(float(found.group(1)) - clock) < CLOCK_WINDOW:
            out[name] = LAST_APPLY.sub(b'"last_apply": NOW', data)
    return out


def modes(work: Path) -> dict[str, int]:
    return {
        name: stat.S_IMODE((memories(work) / name).stat().st_mode)
        for name in (STATE, LOCK)
        if (memories(work) / name).exists()
    }


@contextlib.contextmanager
def held(work: Path, taken: bool) -> Generator[None, None, None]:
    """The settle lock of the copy held by this process while the command runs."""
    if not taken:
        yield
        return
    fd = locks.open_lock(memories(work) / LOCK)
    locks.try_lock(fd)
    try:
        yield
    finally:
        locks.release(fd)


def run_one(lone, machine, tmp_path, calls, setup=None, **options):
    """Both implementations on a copy each; every result and the whole machine afterwards must be equal."""
    busy = options.pop("busy", False)
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        started = time.time()
        with held(work, busy):
            results = execute(command, machine, work, [Call(args, **options) for args in calls])
        finished = time.time()
        files = masked(snapshot(work), (started + finished) / 2)
        outcomes.append((results, files, modes(work)))
    python, rust = outcomes
    assert_same_outcomes(calls, rust[0], python[0])
    assert rust[1] == python[1]
    assert rust[2] == python[2]
    return rust[0], rust[1], rust[2]


def state_bytes(files: dict[str, Any]) -> bytes:
    return files["home/store/memories/" + STATE]


def test_the_first_use_writes_the_state_and_judges_what_exists(lone, machine, tmp_path):
    [(code, out, err)], files, found = run_one(lone, machine, tmp_path, [PENDING])
    assert (code, out, err) == (0, "", "")
    state = state_bytes(files)
    assert b'"last_apply": NOW' in state and b'"quarantined-i"' not in state
    assert b'"judged-a"' in state and b'"broken-k"' in state
    assert found == {STATE: 0o600, LOCK: 0o600} or os.name == "nt"
    assert "home/store/.gitignore" not in files


@pytest.mark.parametrize(
    ("name", "setup"),
    [
        ("store-repository", git_in("store")),
        ("memories-repository", git_in("memories")),
        ("lines-missing", ignore_file("*.pyc\n")),
        ("no-final-newline", ignore_file("*.pyc")),
        ("some-lines-present", ignore_file(".settle-lock\n.merge_file_*\n")),
        ("all-lines-present", ignore_file(SETTLE_LINES)),
        ("crlf", ignore_file("*.pyc\r\n.settle-log\r\n")),
        ("lone-cr", ignore_file("*.pyc\r.settle-log")),
        ("blank-lines", ignore_file("\n\n")),
        ("memories-gitignore", ignore_file("a\n", in_store=False)),
        ("empty-file", ignore_file("")),
    ],
)
def test_the_first_use_in_a_repository_adds_the_settle_lines(name, setup, lone, machine, tmp_path):
    [(code, out, err)], files, _ = run_one(lone, machine, tmp_path, [PENDING], setup)
    assert (code, out, err) == (0, "", "")
    written = [key for key in files if key.endswith(IGNORE)]
    assert written, name


def test_a_store_repository_gets_exactly_the_lines(lone, machine, tmp_path):
    _, files, _ = run_one(lone, machine, tmp_path, [PENDING], git_in("store"))
    assert files["home/store/.gitignore"] == SETTLE_LINES.encode()


def test_an_existing_state_is_not_a_first_use_and_adds_no_lines(lone, machine, tmp_path):
    setup = seeded(state_text(), git_in("store"))
    _, files, _ = run_one(lone, machine, tmp_path, [PENDING], setup)
    assert "home/store/.gitignore" not in files


PAIRS_STATE = {
    "one-judged": state_text(),
    "all-new": state_text(judged=[]),
    "offered-before": state_text(
        offered=["new-b"],
        offered_pairs=[["judged-a", "new-b"]],
        offers={"judged-a|new-b": 1, "stale|pair": 5},
    ),
    "offers-null": state_text(offers=None),
    "offers-empty": state_text(offers={}),
    "recent-apply": state_text(last_apply=1796540800.123456, acked=3),
    "integer-apply": state_text(last_apply=1796540800),
    "unknown-names-judged": state_text(judged=["gone", "judged-a", "judged-d"]),
    "unicode-judged": state_text(judged=["judged-a", "é\U0001f600", "tab\there"]),
    "extra-keys": state_text(extra={"b": 1, "a": [1.5, None, "x"]}, offered_pairs=[["x", "y"]]),
}

# Python reads and writes these back (`json.dumps` of what `json.loads` held): booleans, NaN and the infinities, floats
# in their own spelling, a repeated key, integers past 64 bits, a count that is a boolean.
ODD_STATES = {
    "nan": raw_state('"last_apply": NaN'),
    "infinities": raw_state('"last_apply": -Infinity, "acked": 1e400, "x": [Infinity, -1e999]'),
    "boolean": raw_state('"acked": true, "x": [false, null]'),
    "duplicate-key": raw_state('"acked": 1, "x": 5, "acked": 7, "x": {"y": 1, "y": 2}'),
    "huge-int": raw_state('"acked": 18446744073709551615, "x": -9223372036854775809'),
    "int-of-127-bits": raw_state('"acked": ' + str(2**126)),
    "odd-float": raw_state('"last_apply": 1e2, "x": [1E5, 1.0e-7, 0.1e1, 123456789012345678901.5]'),
    "negative-zero": raw_state('"acked": -0, "x": [-0.0, -0e5]'),
    "last-judged-repeated": raw_state('"judged": ["judged-a"]', judged=[]),
    "offers-bool-count": state_text(offers={"judged-a|new-b": True}),
    "offers-false": raw_state('"offers": false'),
    "offers-zero": raw_state('"offers": 0.0'),
    "offers-big-count": state_text(offers={"judged-a|new-b": 2**100}),
    "offered-pairs-with-floats": raw_state(
        '"offered_pairs": [["a", "b"]], "offers": {"a|b": 1.0e0}'
    ),
    "unicode-key": raw_state('"\\u00e9\\ud83d\\ude00": "\u00e9", "\u00e9": 1'),
}
# the same, in a state with nothing left to judge, where the run ends it (`last_apply` is set)
ODD_STATES |= {
    f"{name}-all-judged": text.replace(json.dumps(JUDGED), json.dumps(list(RECORDS)), 1)
    for name, text in list(ODD_STATES.items())
    if json.dumps(JUDGED) in text
}


@pytest.mark.parametrize("name", list(ODD_STATES))
@pytest.mark.parametrize("flag", [[], ["--json"]], ids=["text", "json"])
def test_a_state_python_writes_back_in_its_own_spelling_is_written_back_as_python_does(
    name, flag, lone, machine, tmp_path
):
    results, files, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, *flag]], seeded(ODD_STATES[name])
    )
    assert results[0][0] == 0
    assert state_bytes(files)


@pytest.mark.parametrize("name", list(PAIRS_STATE))
@pytest.mark.parametrize("flag", [[], ["--json"]], ids=["text", "json"])
def test_the_pairs_found_are_listed_and_counted_as_python_does(name, flag, lone, machine, tmp_path):
    results, files, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, *flag]], seeded(PAIRS_STATE[name])
    )
    [(code, _, err)] = results
    assert (code, err) == (0, "")
    assert state_bytes(files)


def test_a_listing_names_the_newer_side_and_the_flagged_words(lone, machine, tmp_path):
    [(_, out, _)], files, _ = run_one(lone, machine, tmp_path, [PENDING], seeded(state_text()))
    assert "newer: m:new-b" in out
    assert "newer: m:new-e  flagged: not" in out
    assert "newer: m:None" in out  # two new records of the same day
    assert "newer: m:web-h" not in out
    assert "quarantined-i" not in out and "forgotten-j" not in out
    assert b'"offers": {' in state_bytes(files)


def test_the_json_listing_is_python_json_with_one_space_of_indent(lone, machine, tmp_path):
    [(_, out, _)], _, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, "--json"]], seeded(state_text())
    )
    found = json.loads(out)
    assert [p["pair"] for p in found] == list(range(1, len(found) + 1))
    assert out.startswith('[\n {\n  "pair": 1,')
    assert any(p["newer"] is None for p in found)
    assert any(p["flagged_words"] == ["not"] for p in found)


@pytest.mark.parametrize("flags", [["--js"], ["--json", "--json"]], ids=["abbreviated", "repeated"])
def test_an_abbreviated_or_repeated_json_option_lists_as_python_does(
    flags, lone, machine, tmp_path
):
    [(_, out, _)], _, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, *flags]], seeded(state_text())
    )
    assert out.startswith('[\n {\n  "pair": 1,')


ODD_CLAIM = '"Cache the build \\u0001 \\x1f \\x7f \\u00e9 \u65e5\u672c\u8a9e \U0001f600 \\"q\\" \\\\ output between runs"'
ODD_RECORDS = {
    "odd-\u00e9\u65e5\u672c-a": record(ODD_CLAIM),
    "odd-\U0001f600-b": record(ODD_CLAIM.replace("runs", "runs always"), "2026-11-02"),
    "odd-claimless": "---\nkind: lesson\ncreated: 2026-11-01\n---\nBody.\n",
    "odd-yaml": "---\nclaim: {oops: [\n---\nBody.\n",
    "odd-no-frontmatter": "just text\n",
}


def odd_records(work: Path) -> None:
    for name, text in ODD_RECORDS.items():
        (memories(work) / f"{name}.md").write_bytes(text.encode("utf-8"))


@pytest.mark.parametrize("flag", [[], ["--json"]], ids=["text", "json"])
def test_odd_characters_and_unreadable_records_are_listed_as_python_does(
    flag, lone, machine, tmp_path
):
    [(code, out, err)], files, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, *flag]], seeded(state_text(judged=[]), odd_records)
    )
    assert (code, err) == (0, "")
    assert "odd-\u00e9\u65e5\u672c-a" in out and "odd-claimless" not in out
    assert "odd-claimless" in state_bytes(files).decode("ascii")


def test_a_second_run_counts_another_offer(lone, machine, tmp_path):
    _, files, _ = run_one(
        lone, machine, tmp_path, [PENDING, PENDING, PENDING], seeded(state_text())
    )
    assert b'"judged-a|new-b": 3' in state_bytes(files)


def test_nothing_to_judge_judges_what_was_examined(lone, machine, tmp_path):
    state = state_text(judged=[n for n in RECORDS if n != "new-c"])
    results, files, _ = run_one(
        lone, machine, tmp_path, [PENDING, [*PENDING, "--json"]], seeded(state)
    )
    assert results[1][1] == "[]\n"
    assert b'"last_apply": NOW' in state_bytes(files)
    assert b'"offers": {}' in state_bytes(files)


def test_a_json_listing_of_no_pair_is_an_empty_list(lone, machine, tmp_path):
    state = state_text(judged=list(RECORDS))
    results, _, _ = run_one(lone, machine, tmp_path, [[*PENDING, "--json"]], seeded(state))
    assert results == [(0, "[]\n", "")]


def test_a_record_in_quarantine_is_neither_offered_nor_judged(lone, machine, tmp_path):
    _, files, _ = run_one(lone, machine, tmp_path, [PENDING], seeded(state_text(judged=[])))
    assert b'"quarantined-i"' not in state_bytes(files)


def test_a_held_lock_is_busy_and_changes_nothing(lone, machine, tmp_path):
    results, files, _ = run_one(lone, machine, tmp_path, [PENDING], seeded(state_text()), busy=True)
    [(code, out, err)] = results
    assert (code, out) == (2, "")
    assert (
        err == "mem: another mem settle command is running: nothing was changed, try again later\n"
    )
    assert state_bytes(files) == state_text().encode()


def test_a_held_lock_at_the_first_use_leaves_the_lock_file_only(lone, machine, tmp_path):
    results, files, _ = run_one(lone, machine, tmp_path, [PENDING], None, busy=True)
    assert results[0][0] == 2
    assert "home/store/memories/" + STATE not in files


def test_the_lock_of_a_finished_run_is_free(lone, machine, tmp_path):
    results, _, _ = run_one(lone, machine, tmp_path, [PENDING, PENDING], seeded(state_text()))
    assert [code for code, _, _ in results] == [0, 0]


@pytest.mark.parametrize("flag", [[], ["--json"]])
def test_a_missing_memories_folder_answers_in_silence(flag, lone, machine, tmp_path):
    nowhere = str(machine.root / "home" / "nowhere")
    results, files, _ = run_one(
        lone, machine, tmp_path, [[*PENDING, *flag]], None, env={"MEM_MEMORIES": nowhere}
    )
    assert results == [(0, "", "")]
    assert "home/nowhere/" not in files


def test_a_read_only_store_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    [(code, out, err)], _, _ = run_one(lone, machine, tmp_path, [PENDING], setup, env=env)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the memories folder is inside the store")


def test_a_memories_folder_that_is_a_link_into_a_read_only_store_is_refused(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()
        (work / "home" / "aside").symlink_to(memories(work), target_is_directory=True)

    env = {"MEM_MEMORIES": str(machine.root / "home" / "aside")}
    [(code, out, err)], _, _ = run_one(lone, machine, tmp_path, [PENDING], setup, env=env)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the memories folder is inside the store")


def test_the_root_option_before_the_command_is_native(lone, machine, tmp_path):
    results, _, _ = run_one(
        lone, machine, tmp_path, [["--root", "../store", *PENDING]], seeded(state_text())
    )
    assert results[0][0] == 0 and results[0][1]


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, args, setup=None, *, crashes=False, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    if not crashes:
        run_one(beside, machine, tmp_path / "beside", [args], setup, **options)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (code, err)


def link_to(target: str, name: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (memories(work) / name).symlink_to(target)

    return setup


def gitignore_is(make: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        git_in("store")(work)
        make(work / "home" / "store" / IGNORE)

    return setup


def link_to_a_file(path: Path) -> None:
    (path.parent / "target").write_text("a\n")
    path.symlink_to("target")


def linked_state(work: Path) -> None:
    (memories(work) / "elsewhere.json").write_text(state_text(), encoding="utf-8", newline="\n")
    (memories(work) / STATE).symlink_to("elsewhere.json")


def lock_is_a_folder(work: Path) -> None:
    (memories(work) / LOCK).mkdir()


# Python words a state, a `.gitignore` or a lock it cannot read (or follows a link where the port refused it): the
# whole machine and the modes of the state and the lock must equal Python's.
ANSWERED = {
    "state-list": seeded("[]"),
    "state-text": seeded('"judged"'),
    "state-empty": seeded(""),
    "state-not-json": seeded("{"),
    "state-blank": seeded("\n \r\n"),
    "state-no-judged": seeded('{"acked": 0}'),
    "state-judged-text": seeded('{"judged": "x"}'),
    "state-bom": seeded("\ufeff" + state_text()),
    "state-invalid-utf8": seeded(b"\xff"),
    "state-is-a-folder": lambda work: (memories(work) / STATE).mkdir(),
    "state-is-a-symlink": linked_state,
    "state-is-a-dangling-symlink": link_to("nowhere.json", STATE),
    "gitignore-invalid-utf8": ignore_file(b"\xff\n"),
    "gitignore-is-a-folder": gitignore_is(lambda path: path.mkdir()),
    "gitignore-is-a-symlink": gitignore_is(lambda path: path.symlink_to("x")),
    "gitignore-is-a-symlink-to-a-file": gitignore_is(link_to_a_file),
    "lock-is-a-folder": lock_is_a_folder,
    "lock-is-a-symlink": link_to("elsewhere", LOCK),
}


@pytest.mark.parametrize("name", list(ANSWERED))
def test_a_state_gitignore_or_lock_python_words_is_answered_natively(name, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, [PENDING], ANSWERED[name])


DEFERRED = {
    "offers-a-list": (PENDING, seeded(state_text(offers=[1]))),
    "help": ([*PENDING, "--help"], seeded(state_text())),
    "json-equals": ([*PENDING, "--json=1"], seeded(state_text())),
    "unknown-option": ([*PENDING, "--all"], seeded(state_text())),
    "abbreviated-subcommand": (["settle", "pend"], seeded(state_text())),
}
ENVIRONMENTS = {
    "protocol": {"MEM_REQUIRE_PROTOCOL": "1"},
    "bad-clock-pin": {"MEM_TODAY": "not-a-day"},
}

# Values `json.loads` reads and Python keeps as they are: the state is read and written back as Python does.
KEPT_STATES = {
    "state-past-128-bits": seeded(raw_state('"acked": ' + "9" * 40)),
    "state-lone-surrogate": seeded(raw_state('"x": "\\ud800"')),
    # a real U+10F000 (the pair) next to lone surrogates, in a state with pairs to offer and in one with none
    "judged-pair-and-lone": seeded(state_text(judged=[*JUDGED, "\U0010f000", "\ud800", "\udc80"])),
    "judged-pair-and-lone-sorted": seeded(
        state_text(judged=[*RECORDS, "\U0010f480", "\U0010f000", "\ud800", "\udc80", "\udfff"])
    ),
    "state-deep": seeded(raw_state('"x": ' + "[" * 990 + "]" * 990)),
    "state-judged-numbers": seeded('{"judged": [1, 2]}'),
    "judged-past-128-bits": seeded('{"judged": [' + "9" * 40 + "]}"),
    "offers-not-counts": seeded(state_text(offers={"judged-a|new-b": "1"})),
    "offers-float-count": seeded(state_text(offers={"judged-a|new-b": 1.5})),
}


@pytest.mark.parametrize("name", list(KEPT_STATES))
def test_a_state_value_python_keeps_is_read_and_written_back_natively(
    name, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, [PENDING], KEPT_STATES[name])


def test_a_state_nested_past_the_bound_is_refused_with_nothing_written(lone, machine, tmp_path):
    # Python reads this one (an accepted divergence: the port holds nesting only to 1000)
    state = raw_state('"x": ' + "[" * 1100 + "]" * 1100)
    work = reset(machine, tmp_path / "m")
    seeded(state)(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(PENDING)])
    assert (code, out) == (2, "") and "mem:" in err and STATE in err
    # the lock file is what Python leaves too when it refuses a state; the state itself is as it was
    assert snapshot(work) == {**before, f"home/store/memories/{LOCK}": b""}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup = DEFERRED[case]
    if case == "offers-a-list":
        lone, _, machine, tmp_path = rig
        work = reset(machine, tmp_path / "lone")
        setup(work)
        state = work / "home" / "store" / "memories" / ".settle-state.json"
        before = state.read_bytes()
        [(code, _, err)] = execute(lone, machine, work, [Call(args)])
        assert code != 0 and err.startswith("mem: ") and "mem-py" not in err, (code, err)
        assert state.read_bytes() == before
        return
    defers(rig, args, setup)


def test_a_separator_before_the_subcommand_is_refused(lone, machine, tmp_path):
    calls = [Call(["settle", "--", "pending"])]
    refused_natively(lone, machine, tmp_path, calls, ["settle -- pending"], seeded(state_text()))


@pytest.mark.parametrize("env", ["protocol", "bad-clock-pin"])
def test_an_accepted_protocol_or_a_bad_clock_pin_is_answered_natively(env, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, [PENDING], seeded(state_text()), env=ENVIRONMENTS[env])


@pytest.mark.skipif(
    sys.platform in {"win32", "darwin"},
    reason="Windows and macOS refuse a file name with an invalid byte",
)
def test_a_judged_memory_whose_file_name_holds_an_invalid_byte_stays_judged(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        text = record("Tomatoes need staking before the first frost")
        with open(os.fsencode(memories(work)) + b"/new-z\x80.md", "wb") as out:
            out.write(text.encode("utf-8"))
        judged = [*JUDGED, "new-z\udc80"]
        (memories(work) / STATE).write_text(
            state_text(judged=judged), encoding="utf-8", newline="\n"
        )

    results, files, _ = run_one(lone, machine, tmp_path, [PENDING, PENDING], setup)
    assert results[0][0] == 0
    assert b"new-z" in state_bytes(files)
