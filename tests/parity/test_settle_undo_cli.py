"""Differential test of the native `mem settle undo N` against the Python launcher (Task 14 P3).

One machine is built once: a store with three pairs, settled through Python (`settle pending`, then `settle apply`
with a merge, a supersede and a distinct verdict, settlings 1 to 3). Each case seeds a fresh copy, runs the command
through `mem-py`, resets the copy and runs the Rust binary. Compared: exit code, stdout, stderr and every file and
folder (records in their canonical form, `.curation-log` with the restore stamps masked, `.settle-log` as bytes).
The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the
binary leaves the machine as it was and hands the call over.
"""

from __future__ import annotations

import contextlib
import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core.platform import locks
from parity.refusals_w2a import refused_natively
from parity.usage_parity import assert_same_outcomes, handed_over, parser_exit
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
LOG = ".settle-log"
CURATION = ".curation-log"
UNDO = ["settle", "undo"]


def record(claim: str, created: str) -> str:
    lines = ["---", "kind: lesson", f"claim: {claim}", f"created: {created}", "observed: 2"]
    return "\n".join([*lines, "status: active", "---", "Body.\n"])


RECORDS = {
    "judged-m": record("Cache the build output between runs", "2026-11-01"),
    "new-m": record("Cache the build output between runs always", "2026-11-02"),
    "judged-s": record("Retries help the upload", "2026-11-01"),
    "new-s": record("Retries help the upload twice", "2026-11-03"),
    "judged-d": record("Rotate the signing keys every quarter", "2026-11-01"),
    "new-d": record("Rotate the signing keys every quarter always", "2026-11-04"),
}
VERDICTS = [
    {"a": "judged-m", "b": "new-m", "decision": "merge", "reason": "same lesson"},
    {"a": "judged-s", "b": "new-s", "decision": "supersede", "reason": "newer wording"},
    {"a": "judged-d", "b": "new-d", "decision": "distinct", "reason": "two different keys"},
]


def build(root: Path) -> Machine:
    """The machine after Python settled the three pairs."""
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    folder = machine.store / "memories"
    folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    judged = [name for name in RECORDS if name.startswith("judged")]
    state = json.dumps({"judged": judged, "last_apply": None, "acked": 0, "offered": None})
    (folder / STATE).write_text(state, encoding="utf-8", newline="\n")
    verdicts = root / "home" / "verdicts.json"
    verdicts.write_text(json.dumps(VERDICTS), encoding="utf-8", newline="\n")
    pending, apply = execute(
        [str(LAUNCHER)],
        machine,
        root,
        [
            Call(["settle", "pending"]),
            Call(["settle", "apply", "--verdicts", str(verdicts)]),
        ],
    )
    assert pending[0] == 0, pending
    assert apply[0] == 0 and apply[1].count("applied") == 3, apply
    verdicts.unlink()
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("settle-undo-cli"))


def memories(work: Path) -> Path:
    return work / "home" / "store" / "memories"


def settled(work: Path, seq: int) -> dict[str, Any]:
    for line in (memories(work) / LOG).read_text(encoding="utf-8").splitlines():
        entry = json.loads(line)
        if entry.get("seq") == seq:
            return entry
    raise AssertionError(seq)


def first_file(work: Path, seq: int) -> Path:
    return memories(work) / f"{next(iter(settled(work, seq)['files']))}.md"


def last_file(work: Path, seq: int) -> Path:
    return memories(work) / f"{list(settled(work, seq)['files'])[-1]}.md"


def append_log(text: str, name: str = LOG) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        with (memories(work) / name).open("a", encoding="utf-8", newline="\n") as out:
            out.write(text)

    return setup


def together(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def edit_record(seq: int) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = first_file(work, seq)
        path.write_bytes(path.read_bytes() + b"Edited after the settling.\n")

    return setup


def edit_last_record(seq: int) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = last_file(work, seq)
        path.write_bytes(path.read_bytes() + b"Edited after the settling.\n")

    return setup


def entry_with(seq: int, **fields: Any) -> str:
    base = {
        "seq": seq,
        "date": "2026-12-01",
        "decision": "merge",
        "older": "judged-m",
        "newer": "new-m",
        "reason": "r",
        "files": {},
        "claims": {"older": "a", "newer": "b"},
    }
    return json.dumps(base | fields) + "\n"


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
        with held(work, busy):
            results = execute(command, machine, work, [Call(args, **options) for args in calls])
        outcomes.append((results, snapshot(work)))
    python, rust = outcomes
    assert_same_outcomes(calls, rust[0], python[0])
    assert rust[1] == python[1]
    return rust


@pytest.mark.parametrize("number", [1, 2, 3], ids=["merge", "supersede", "distinct"])
def test_each_kind_of_settling_is_put_back(number, lone, machine, tmp_path):
    [(code, out, err)], files = run_one(lone, machine, tmp_path, [[*UNDO, str(number)]])
    assert (code, err) == (0, "")
    assert out.count("restored to before") == len(out.splitlines()) >= 1
    assert f"of settling {number}" in out
    assert f'{{"undo": {number}, "date"' in files["home/store/memories/" + LOG].decode()


def test_the_three_undone_in_one_session_and_the_listing_marks_them(lone, machine, tmp_path):
    calls = [[*UNDO, "3"], [*UNDO, "1"], [*UNDO, "2"], ["settle", "log", "--all"]]
    results, _ = run_one(lone, machine, tmp_path, calls)
    assert [code for code, _, _ in results] == [0, 0, 0, 0]
    assert results[3][1].count("(undone") == 3


def test_a_settling_undone_twice_is_refused(lone, machine, tmp_path):
    results, _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"], [*UNDO, "1"]])
    assert results[1][0] == 2 and "already undone" in results[1][2]


@pytest.mark.parametrize("number", ["0", "9", "007"])
def test_an_unknown_settling_is_refused(number, lone, machine, tmp_path):
    [(code, out, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, number]])
    assert (code, out) == (2, "") and err.startswith("mem: no settling")


def test_a_settling_that_changed_no_record_has_nothing_to_undo(lone, machine, tmp_path):
    setup = append_log(entry_with(4, files={}))
    [(code, out, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "4"]], setup)
    assert (code, out) == (1, "") and "nothing to undo" in err


@pytest.mark.parametrize("number", [1, 2, 3])
def test_a_record_edited_since_the_settling_stops_everything(number, lone, machine, tmp_path):
    [(code, out, err)], files = run_one(
        lone, machine, tmp_path, [[*UNDO, str(number)]], edit_record(number)
    )
    assert (code, out) == (2, "") and "was changed again" in err
    assert '"undo"' not in files["home/store/memories/" + LOG].decode()


def test_a_deleted_record_stops_everything(lone, machine, tmp_path):
    setup = lambda work: first_file(work, 1).unlink()
    [(code, _, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert code == 2 and "was changed again" in err


def prepared(machine, tmp_path, setup):
    """The files of a copy once `setup` ran: what an undo that stops must leave."""
    work = reset(machine, tmp_path / "m")
    setup(work)
    return snapshot(work)


@pytest.mark.parametrize("how", ["edited", "deleted"])
def test_only_the_last_record_of_a_settling_changed_stops_everything(how, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        assert len(settled(work, 1)["files"]) >= 2
        if how == "edited":
            edit_last_record(1)(work)
        else:
            last_file(work, 1).unlink()

    [(code, out, err)], files = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert (code, out) == (2, "") and "was changed again" in err
    assert files == prepared(machine, tmp_path / "again", setup)


def test_a_missing_curation_log_means_the_logged_text_is_not_the_settlings(lone, machine, tmp_path):
    setup = lambda work: (memories(work) / CURATION).unlink()
    [(code, _, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert code == 2 and "is not the one settling 1 wrote" in err


def test_a_restore_by_hand_after_the_settling_stops_the_undo(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        handle = first_file(work, 1).stem
        [(code, _, _)] = execute([str(LAUNCHER)], machine, work, [Call(["restore", f"m:{handle}"])])
        assert code == 0

    [(code, _, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert code == 2 and "was changed again" in err


def test_the_decision_of_the_log_must_be_the_one_the_entry_logged(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = memories(work) / LOG
        text = path.read_text(encoding="utf-8").replace(
            '"decision": "merge"', '"decision": "distinct"'
        )
        path.write_text(text, encoding="utf-8", newline="\n")

    [(code, _, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert code == 2 and "is not the one settling 1 wrote" in err


def test_a_busy_settle_lock_changes_nothing(lone, machine, tmp_path):
    [(code, out, err)], files = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], busy=True)
    assert (code, out) == (2, "")
    assert (
        err == "mem: another mem settle command is running: nothing was changed, try again later\n"
    )
    assert '"undo"' not in files["home/store/memories/" + LOG].decode()


@contextlib.contextmanager
def write_lock_held(lone, machine, work: Path) -> Generator[None, None, None]:
    """The store write lock of the copy held by a binary process, as the other write-lock parity tests do."""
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
        yield
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)


def test_a_busy_write_lock_changes_nothing(lone, machine, tmp_path):
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        before = snapshot(work)
        with write_lock_held(lone, machine, work):
            results = execute(command, machine, work, [Call([*UNDO, "1"])])
        outcomes.append((results, snapshot(work) == before))
    python, rust = outcomes
    assert rust == python
    [(code, out, err)], unchanged = rust
    assert (code, out) == (6, "") and "another mem command is writing memories" in err
    assert unchanged


@pytest.mark.parametrize("state", ["absent", "garbage"])
def test_the_settle_state_file_is_neither_read_nor_written(state, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = memories(work) / STATE
        if state == "absent":
            path.unlink()
        else:
            path.write_bytes(b"\xff{not json")

    [(code, out, err)], files = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup)
    assert (code, err) == (0, "") and "restored to before" in out
    state_file = files.get("home/store/memories/" + STATE)
    assert state_file == (None if state == "absent" else b"\xff{not json")


def test_a_read_only_store_is_refused(lone, machine, tmp_path):
    setup = lambda work: (work / "home" / "store" / "mem-store.yaml").unlink()
    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    [(code, out, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], setup, env=env)
    assert (code, out) == (2, "") and err.startswith("mem: the memories folder is inside the store")


def test_a_missing_memories_folder_is_refused(lone, machine, tmp_path):
    nowhere = str(machine.root / "home" / "nowhere")
    results, files = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], env={"MEM_MEMORIES": nowhere})
    assert results == [(2, "", "mem: there is no global memories folder.\n")]
    assert "home/nowhere/" not in files


def test_the_root_option_before_the_command_is_native(lone, machine, tmp_path):
    results, _ = run_one(lone, machine, tmp_path, [["--root", "../store", *UNDO, "2"]])
    assert results[0][0] == 0


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, args, setup=None, *, crashes=False, kind=None, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    if not crashes:  # a traceback names the path of the launcher, so it cannot be compared
        run_one(beside, machine, tmp_path / "beside", [args], setup, **options)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args, **options)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (code, err)
    # a refusal or help the binary answers itself names no hand-over
    assert kind is None or parser_exit(args) is not None or f"hand-over ({kind})" in err, err


def replace_in_log(old: str, new: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = memories(work) / LOG
        text = path.read_text(encoding="utf-8")
        assert old in text
        path.write_text(text.replace(old, new, 1), encoding="utf-8", newline="\n")

    return setup


def curation_line(work: Path) -> str:
    return json.dumps({"handle": first_file(work, 1).stem, "before": 1}) + "\n"


# Python words a log that is not UTF-8, a float date and a lock it cannot open: the whole machine must equal it.
ANSWERED = {
    "log-not-utf8": lambda work: (memories(work) / LOG).write_bytes(b"\xff\n"),
    "log-not-utf8-late": lambda work: (memories(work) / LOG).write_bytes(
        (memories(work) / LOG).read_bytes() + b"\xc3"
    ),
    "log-line-only-python-reads": append_log(
        '{"seq": 7, "date": NaN, "x": Infinity, "y": 1e999}\n'
    ),
    "decision-hold": replace_in_log('"decision": "merge"', '"decision": "hold"'),
    "decision-not-text": replace_in_log('"decision": "merge"', '"decision": 5'),
    "curation-log-with-nan": append_log('{"handle": "x", "before": NaN}\n', CURATION),
    "undone-on-a-nan-date": append_log('{"undo": 1, "date": NaN}\n'),
    "undone-by-a-truth-value": append_log('{"undo": true, "date": [1e16, null, true]}\n'),
    "undo-is-a-huge-int": append_log('{"undo": 18446744073709551615, "date": "2026-12-01"}\n'),
    "undone-on-a-huge-int": append_log(f'{{"undo": 1, "date": {2**100}}}\n'),
    "undone-date-float": append_log(json.dumps({"undo": 1, "date": 1.5}) + "\n"),
    "lock-is-a-folder": lambda work: (
        (memories(work) / LOCK).unlink(),
        (memories(work) / LOCK).mkdir(),
    ),
    "lock-is-a-link": lambda work: (
        (memories(work) / LOCK).unlink(),
        (memories(work) / LOCK).symlink_to("elsewhere"),
    ),
}


@pytest.mark.parametrize("name", list(ANSWERED))
def test_a_log_or_lock_python_words_is_answered_natively(name, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, [[*UNDO, "1"]], ANSWERED[name])


DEFERRED = {
    "seq-is-true": (
        [*UNDO, "1"],
        lambda work: (memories(work) / LOG).write_bytes(
            b'{"seq": true, "decision": "merge"}\n' + (memories(work) / LOG).read_bytes()
        ),
    ),
    "files-a-list": ([*UNDO, "4"], append_log(entry_with(4, files=[1]))),
    "hashes-not-text": ([*UNDO, "4"], append_log(entry_with(4, files={"judged-m": {"after": 1}}))),
    "curation-log-not-utf8": (
        [*UNDO, "1"],
        lambda work: (memories(work) / CURATION).write_bytes(b"\xff\n"),
    ),
    "help": ([*UNDO, "--help"], None),
    "two-numbers": ([*UNDO, "1", "2"], None),
    "no-number": (UNDO, None),
    "not-a-number": ([*UNDO, "x"], None),
    "abbreviated-subcommand": (["settle", "und", "1"], None),
    "double-underscore": ([*UNDO, "1__0"], None),
}


BYTE_EXACT = {
    "not-a-number",
    "two-numbers",
    "no-number",
    "help",
    "abbreviated-subcommand",
    "double-underscore",
}  # argparse refuses it: only its wording is Python's
CRASHES = {"files-a-list"}  # Python ends in a traceback


NUMBERS = [
    "1",
    "+1",
    "-1",
    "0",
    "-0",
    "007",
    "99999999999999999999",
    "9" * 40,  # past 128 bits: no settling has it, and Python words it as `int` prints it
    "-" + "9" * 40,
    "1" + "0" * 3999,
    "1_0",
    "+0_0_1",
    " 1",
    "1 ",
    "\t+1\n",
    " -1",
    "\u0663",  # Arabic-Indic digit three
    "\u0661\u0662",
    "\uff11\uff12",  # full-width
    "1_\uff12",
    "\u3000\u0661\u00a0",  # Unicode spaces
]


@pytest.mark.parametrize("number", NUMBERS)
def test_a_number_int_reads_is_answered_natively(number, lone, machine, tmp_path):
    results, _ = run_one(lone, machine, tmp_path, [[*UNDO, number]])
    assert results[0][0] in {0, 2}


def test_a_settling_that_names_a_record_outside_the_folder_is_refused_as_it_is_not_looked_at(rig):
    """Python joins the handle to the folder and may read a file elsewhere; here it is refused, naming the handle."""
    lone, _, machine, tmp_path = rig
    setup = append_log(entry_with(4, files={"../new-m": {"before": "a", "after": "b"}}))
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call([*UNDO, "4"])])
    assert (code, out) == (2, "")
    assert "../new-m" in err and "outside" in err and "mem-py" not in err
    assert snapshot(work) == before


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup = DEFERRED[case]
    if case in {"curation-log-not-utf8", "files-a-list", "hashes-not-text", "seq-is-true"}:
        lone, _, machine, tmp_path = rig
        refused_natively(lone, machine, tmp_path, [Call(args)], ["mem: "], setup, code=None)
        return
    kind = "byte-exact" if case in BYTE_EXACT else None
    defers(rig, args, setup, crashes=case in CRASHES, kind=kind)


@pytest.mark.parametrize("number", ["-1_0", "9" * 4001], ids=["negative", "past-4000-digits"])
def test_a_number_no_pass_can_have_is_refused(number, lone, machine, tmp_path):
    refused_natively(lone, machine, tmp_path, [Call([*UNDO, number])], [number[:20]])


def test_an_accepted_protocol_runs_native(lone, machine, tmp_path):
    env = {"MEM_REQUIRE_PROTOCOL": "1"}
    [(code, out, err)], _ = run_one(lone, machine, tmp_path, [[*UNDO, "1"]], env=env)
    assert (code, err) == (0, "") and "restored to before" in out


def test_a_bad_clock_pin_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    [(code, out, _)], _ = run_one(
        lone, machine, tmp_path, [[*UNDO, "1"]], env={"MEM_TODAY": "not-a-day"}
    )
    assert (code, out) == (2, "")
