"""Differential test of the native `mem settle log` and `mem settle due` against the Python launcher (Task 14 P1).

One machine (a store with global memories) is built once; each case writes its `.settle-state.json` and
`.settle-log` into a fresh copy, runs the command through `mem-py`, resets the copy and runs the Rust binary.
Compared: exit code, stdout, stderr and every file and folder (both commands write only the first use's state and
`.gitignore` lines, and nothing when the state exists).
The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the
binary leaves the machine as it was (no state file, no `.gitignore`, no lock) and hands the call over.
"""

from __future__ import annotations

import datetime
import json
import math
import random
import struct
import time
import zoneinfo
from typing import TYPE_CHECKING, Any

import pytest
from parity.refusals_w2a import refused_natively
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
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

# `cmd_settle` reads `time.time()` itself: the clock pin of the machine does not reach it, so the windows are relative
# to the real clock, with margins of seconds against minutes
CLOCK = time.time()
STATE = ".settle-state.json"
LOG = ".settle-log"


def record(claim: str, **extra: str) -> str:
    lines = ["---", "kind: lesson", f"claim: {claim}", "created: 2026-11-01", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body.\n"])


RECORDS = {
    "judged-one": record("Already judged"),
    "new-one": record("Not judged yet"),
    "new-two": record("Also not judged"),
    "new-web": record("From the web", origin="web"),
    "new-pipeline": record("From a pipeline", origin="pipeline"),
    "new-forgotten": record("Forgotten", status="forgotten", forgotten="2026-11-02"),
    "new-expired": record("Expired", valid_until="2026-11-30"),
    "new-quarantined": record(
        "Seen once",
        origin="transcript",
        sources="\n- session s1",
    ),
    "new-broken": "---\nclaim: [oops\n---\n",
}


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
    return build(tmp_path_factory.mktemp("settle-read-cli"))


def entry(seq: int, decision: str = "merge", **extra: Any) -> str:
    claims = {"older": f"older {seq}", "newer": f"newer {seq}"}
    body = {
        "seq": seq,
        "date": "2026-12-0" + str(seq % 9 + 1),
        "decision": decision,
        "claims": claims,
    }
    return json.dumps({**body, **extra}, ensure_ascii=False)


def state(**changes: Any) -> str:
    return json.dumps(
        {"judged": ["judged-one"], "last_apply": None, "acked": 0, "offered": None} | changes
    )


def seeded(state_text: str | None, log_text: str | bytes | None = None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "store" / "memories"
        if state_text is not None:
            (folder / STATE).write_text(state_text, encoding="utf-8", newline="\n")
        if isinstance(log_text, str):
            (folder / LOG).write_text(log_text, encoding="utf-8", newline="\n")
        elif log_text is not None:
            (folder / LOG).write_bytes(log_text)

    return setup


def run_one(lone, machine, tmp_path, args, setup, **options):
    """Both implementations on a copy each; neither may change a file or a folder (the state already exists)."""
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        before = snapshot(work)
        results = execute(command, machine, work, [Call(args, **options)])
        assert snapshot(work) == before, f"{command[0]} wrote"
        outcomes.append(results)
    python, rust = outcomes
    assert rust == python
    [(code, out, err)] = rust
    return code, out, err


def lines(*entries: str) -> str:
    return "".join(f"{line}\n" for line in entries)


LOGS = {
    "empty-file": "",
    "plain": lines(entry(1), entry(2, "supersede"), entry(3, "distinct")),
    "undone": lines(entry(1), entry(2), json.dumps({"undo": 1, "date": "2026-12-05"})),
    "undone-everything": lines(entry(1), json.dumps({"undo": 1, "date": "2026-12-05"}), entry(1)),
    "bad-lines": "not json\n" + lines(entry(1), "[1, 2]", "7", '"text"', "{", "") + entry(2),
    "no-final-newline": entry(1) + "\n" + entry(2),
    "crlf": entry(1) + "\r\n" + entry(2) + "\r\n",
    "no-claims": lines('{"seq": 4, "date": "2026-12-01", "decision": "merge"}'),
    "claims-partial": lines(
        '{"seq": 4, "date": "d", "decision": "x", "claims": {"older": "only older"}}'
    ),
    "scalars": lines(
        '{"seq": 4, "date": 20261201, "decision": null, "claims": {"older": 1, "newer": true}}'
    ),
    "float-seq": lines('{"seq": 1.0, "date": "d", "decision": "merge"}', entry(2)),
    "unicode": lines(
        entry(1, claims={"older": "Café ñandú — 日本語", "newer": "emoji \U0001f600"})
    ),
    "escaped": lines(
        r'{"seq": 5, "date": "d", "decision": "merge", "claims": {"older": "a\tb\nc", "newer": "é"}}'
    ),
    "undo-falsy-date": lines(
        entry(1), json.dumps({"undo": 1, "date": ""}), json.dumps({"undo": 2})
    ),
    "undo-not-int": lines(entry(1), json.dumps({"undo": "1", "date": "x"})),
    "duplicate-seq": lines(entry(1), entry(1, "distinct")),
    "unordered": lines(entry(3), entry(1), entry(2)),
    "seq-negative": lines(entry(-1), entry(0)),
    "big-negative": lines(json.dumps({"seq": -(2**62), "date": "d", "decision": "merge"})),
    "extra-keys": lines(entry(1, other={"a": [1, 2]}, note="x")),
}
STATES = {
    "fresh": state(),
    "acked-1": state(acked=1),
    "acked-all": state(acked=99),
    "acked-bool": state(acked=True),
    "acked-negative": state(acked=-3),
    "no-acked": json.dumps({"judged": []}),
    "extra-keys": state(extra={"a": 1}, offered_pairs=[["a", "b"]]),
    "whitespace": " \n" + state() + "\n\n",
    "crlf": state().replace(", ", ",\r\n "),
}


@pytest.mark.parametrize("name", list(LOGS))
@pytest.mark.parametrize("flag", [[], ["--all"]], ids=["default", "all"])
def test_log_lists_the_settlings_as_python_does(name, flag, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["settle", "log", *flag], seeded(state(), LOGS[name])
    )
    assert (code, err) == (0, "")
    if name in {"plain", "unicode", "escaped"}:
        assert out


@pytest.mark.parametrize("name", list(STATES))
@pytest.mark.parametrize("flag", [[], ["--all"]], ids=["default", "all"])
def test_log_follows_the_acknowledged_number(name, flag, lone, machine, tmp_path):
    code, _, err = run_one(
        lone, machine, tmp_path, ["settle", "log", *flag], seeded(STATES[name], LOGS["plain"])
    )
    assert (code, err) == (0, "")


@pytest.mark.parametrize("acked", ["1", None, 1.5, 18446744073709551615], ids=repr)
def test_listing_everything_never_reads_the_acknowledged_number(acked, lone, machine, tmp_path):
    setup = seeded(state(acked=acked), LOGS["plain"])
    code, out, err = run_one(lone, machine, tmp_path, ["settle", "log", "--all"], setup)
    assert (code, err) == (0, "")
    assert out.count("\n") == 3


def test_the_default_listing_hides_what_is_acknowledged_or_undone(lone, machine, tmp_path):
    setup = seeded(state(acked=1), LOGS["undone"])
    _, out, _ = run_one(lone, machine, tmp_path, ["settle", "log"], setup)
    assert out == "2\t2026-12-03\tmerge\tolder 2 | newer 2\n"
    _, out, _ = run_one(lone, machine, tmp_path, ["settle", "log", "--all"], setup)
    assert out.count("\n") == 2 and "(undone 2026-12-05)" in out


def test_an_undone_settling_with_a_date_of_another_type_is_hidden_natively(lone, machine, tmp_path):
    log = lines(entry(1), entry(2), json.dumps({"undo": 1, "date": 1.5}))
    _, out, _ = run_one(lone, machine, tmp_path, ["settle", "log"], seeded(state(), log))
    assert out == "2\t2026-12-03\tmerge\tolder 2 | newer 2\n"


def test_a_missing_log_lists_nothing(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["settle", "log"], seeded(state()))
    assert (code, out, err) == (0, "", "")


def test_a_log_that_cannot_be_read_as_a_file_lists_nothing(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        seeded(state())(work)
        (work / "home" / "store" / "memories" / LOG).mkdir()

    code, out, _ = run_one(lone, machine, tmp_path, ["settle", "log", "--all"], setup)
    assert (code, out) == (0, "")


def test_the_root_option_before_the_command_is_native(lone, machine, tmp_path):
    # relative to the project folder: an absolute path would name the machine itself, not the copy of a case
    code, out, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["--root", "../store", "settle", "log"],
        seeded(state(), LOGS["plain"]),
    )
    assert out
    assert code == 0


DUE_STATES = {
    "never-applied": state(),
    "all-judged": state(judged=list(RECORDS)),
    "recent": state(last_apply=CLOCK - 10),
    "old": state(last_apply=CLOCK - 7200),
    "integer": state(last_apply=int(CLOCK) - 1200),
    "future": state(last_apply=CLOCK + 600),
    "boolean": state(last_apply=True),
    "text": state(last_apply="yesterday"),
    "none-judged": state(judged=[]),
    "extra-names": state(judged=["gone", "judged-one", "new-one"]),
}


MINUTES = ["0", "5", "90", "1e9", "2.5", " 7 ", "1_0", "inf", "nan", "+3", "-1", "-.5"]
# `due` compares the minutes with the age of a numeric `last_apply` (a boolean is an integer): those states meet every
# value. A state without one (absent, text) and the judged lists never look at the minutes: one value each.
AGE_STATES = ["recent", "old", "integer", "future", "boolean"]
DUE_CASES = [(name, minutes) for name in AGE_STATES for minutes in MINUTES] + [
    (name, "5") for name in DUE_STATES if name not in AGE_STATES
]


@pytest.mark.parametrize(("name", "minutes"), DUE_CASES)
def test_due_counts_the_new_memories_as_python_does(name, minutes, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["settle", "due", "--minutes", minutes], seeded(DUE_STATES[name])
    )
    assert not err
    assert (code, bool(out)) in {(0, True), (1, False)}


@pytest.mark.parametrize(
    "args",
    [["settle", "due", "--minutes=5"], ["settle", "due", "--min", "5"]],
    ids=["equals-form", "abbreviated-minutes"],
)
def test_the_minutes_option_in_another_spelling_is_read_as_python_reads_it(
    args, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, args, seeded(DUE_STATES["integer"]))
    assert not err
    assert (code, bool(out)) in {(0, True), (1, False)}


@pytest.mark.parametrize("flags", [["--al"], ["--all", "--all"]], ids=["abbreviated", "repeated"])
def test_an_abbreviated_or_repeated_all_lists_the_whole_log_as_python_does(
    flags, lone, machine, tmp_path
):
    code, out, err = run_one(
        lone, machine, tmp_path, ["settle", "log", *flags], seeded(state(), LOGS["plain"])
    )
    assert (code, err) == (0, "")
    assert out


@pytest.mark.parametrize(
    ("today", "count"),
    [
        ("2026-11-29", "3\n"),
        ("2026-11-30", "3\n"),  # `valid_until` equal to the day is still live
        ("2026-12-01", "2\n"),
        ("2026-12-06", "2\n"),
    ],
)
def test_a_record_expiring_on_the_pinned_day_is_still_counted(
    today, count, lone, machine, tmp_path
):
    env = {"MEM_TODAY": today}
    args = ["settle", "due", "--minutes", "0"]
    code, out, _ = run_one(lone, machine, tmp_path, args, seeded(state()), env=env)
    assert (code, out) == (0, count)


def test_a_pinned_now_does_not_reach_the_settle_clock(lone, machine, tmp_path):
    # `cmd_settle` reads `time.time()`: the apply 10 s before the real clock is recent whatever `MEM_TEST_NOW` says
    # the clock is read when the case runs, not at import: a slow runner reaches this case minutes later
    args = ["settle", "due", "--minutes", "5"]
    now = time.time()
    env = {"MEM_TEST_NOW": str(now - 7200 + 5)}
    old = seeded(state(last_apply=now - 7200))
    assert run_one(lone, machine, tmp_path, args, old, env=env)[:2] == (0, "2\n")
    recent = seeded(state(last_apply=time.time() - 10))
    assert run_one(lone, machine, tmp_path, args, recent, env=env)[:2] == (1, "")


@pytest.mark.skipif(
    not hasattr(time, "tzset"), reason="the zone of a process is set by TZ only on POSIX"
)
@pytest.mark.parametrize("zone", ["UTC", "Pacific/Kiritimati", "Pacific/Pago_Pago"])
@pytest.mark.parametrize("offset", [0, 1], ids=["expires-today", "expired-yesterday"])
def test_the_local_day_without_a_pin_follows_the_zone(zone, offset, lone, machine, tmp_path):
    try:
        local = datetime.datetime.now(zoneinfo.ZoneInfo(zone)).date()
    except zoneinfo.ZoneInfoNotFoundError:
        pytest.skip("no time zone database")
    limit = (local - datetime.timedelta(days=offset)).isoformat()

    def setup(work: Path) -> None:
        seeded(state(judged=list(RECORDS)))(work)
        folder = work / "home" / "store" / "memories"
        (folder / "new-today.md").write_bytes(record("Today", valid_until=limit).encode("utf-8"))

    env = {
        "TZ": zone,
        "MEM_TEST_CLOCK": "",
    }  # an empty pin value is no pin: the real day of the zone
    args = ["settle", "due", "--minutes", "0"]
    code, out, _ = run_one(lone, machine, tmp_path, args, setup, env=env)
    assert (code, out) == ((0, "1\n") if offset == 0 else (1, ""))


def test_the_count_leaves_out_what_a_settle_run_does_not_judge(lone, machine, tmp_path):
    code, out, _ = run_one(
        lone, machine, tmp_path, ["settle", "due", "--minutes", "0"], seeded(state())
    )
    assert (code, out) == (0, "2\n")  # new-one and new-two


def test_nothing_due_exits_1_in_silence(lone, machine, tmp_path):
    setup = seeded(state(judged=list(RECORDS)))
    code, out, err = run_one(lone, machine, tmp_path, ["settle", "due", "--minutes", "0"], setup)
    assert (code, out, err) == (1, "", "")


@pytest.mark.parametrize("command", [["log"], ["log", "--all"], ["due", "--minutes", "0"]])
def test_a_missing_memories_folder_answers_without_a_state(command, lone, machine, tmp_path):
    nowhere = str(machine.root / "home" / "nowhere")
    code, out, err = run_one(
        lone, machine, tmp_path, ["settle", *command], None, env={"MEM_MEMORIES": nowhere}
    )
    assert (out, err) == ("", "")
    assert code == (1 if command[0] == "due" else 0)


@pytest.mark.parametrize("command", [["log"], ["due", "--minutes", "0"]])
def test_a_read_only_store_is_refused_in_the_words_of_python(command, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        seeded(state(), LOGS["plain"])(work)
        (work / "home" / "store" / "mem-store.yaml").unlink()

    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    code, out, err = run_one(lone, machine, tmp_path, ["settle", *command], setup, env=env)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the memories folder is inside the store")


def test_a_memories_folder_outside_a_read_only_store_is_read(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        elsewhere = work / "home" / "elsewhere" / "mems"
        elsewhere.mkdir()
        (elsewhere / "a.md").write_bytes(RECORDS["new-one"].encode("utf-8"))
        (elsewhere / STATE).write_text(state(), encoding="utf-8", newline="\n")
        (work / "home" / "store" / "mem-store.yaml").unlink()

    env = {"MEM_MEMORIES": str(machine.root / "home" / "elsewhere" / "mems")}
    code, out, _ = run_one(
        lone, machine, tmp_path, ["settle", "due", "--minutes", "0"], setup, env=env
    )
    assert (code, out) == (0, "1\n")


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, args, setup=None, *, crashes=False, kind=None, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    if not crashes:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (code, err)
    assert kind is None or f"hand-over ({kind})" in err, err


def git_store(work: Path) -> None:
    (work / "home" / "store" / ".git").mkdir()


LOG_ARGS = ["settle", "log"]
DUE_ARGS = ["settle", "due", "--minutes", "0"]
DEFERRED = {
    "log-lone-surrogate": (
        LOG_ARGS,
        seeded(state(), '{"seq": 1, "date": "\\ud800", "decision": "m"}\n'),
    ),
    "help": (["settle", "log", "--help"], seeded(state())),
    "settle-help": (["settle", "--help"], seeded(state())),
    "minutes-text": (["settle", "due", "--minutes", "soon"], seeded(state())),
    "minutes-double-underscore": (["settle", "due", "--minutes", "1__0"], seeded(state())),
    "minutes-missing": (["settle", "due"], seeded(state())),
    "unknown-option": (["settle", "log", "--since", "1"], seeded(state())),
    "abbreviated-command": (["settl", "log"], seeded(state())),
    "abbreviated-subcommand": (["settle", "lo"], seeded(state())),
    "dashes": (["settle", "--", "log"], seeded(state())),
    "option-before-subcommand": (["settle", "--all", "log"], seeded(state())),
}


# values the binary refuses itself, and what its message names
REFUSED = {"minutes-text": "'soon'", "minutes-double-underscore": "'1__0'"}


def memories_path(work: Path) -> Path:
    return work / "home" / "store" / "memories"


def write_state_bytes(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (memories_path(work) / STATE).write_bytes(data)

    return setup


def gitignore(data: bytes | None, *, link_to: str | None = None) -> Callable[[Path], None]:
    """A store that is a repository, with a `.gitignore` of these bytes or a link."""

    def setup(work: Path) -> None:
        store = work / "home" / "store"
        (store / ".git").mkdir()
        if link_to is not None:
            (store / ".gitignore").symlink_to(link_to)
        elif data is not None:
            (store / ".gitignore").write_bytes(data)

    return setup


def linked_state(work: Path) -> None:
    folder = memories_path(work)
    (folder / "elsewhere.json").write_text(state(), encoding="utf-8", newline="\n")
    (folder / STATE).symlink_to("elsewhere.json")


def dangling_state(work: Path) -> None:
    (memories_path(work) / STATE).symlink_to("nowhere.json")


SETTLE_LINES = ".settle-log\n.settle-state.json\n.settle-lock\n.merge_file_*\n"
# Cases where the state or the log is odd and Python answers with words the port reproduces: the whole machine
# (every file, the exit code, both streams) must equal Python's after the call, the first use's writes included.
COMPARED = {
    "state-nan": (LOG_ARGS, seeded('{"judged": [], "last_apply": NaN}')),
    "acked-float": (LOG_ARGS, seeded(state(acked=1.5), LOGS["plain"])),
    "acked-huge": (
        LOG_ARGS,
        seeded('{"judged": [], "acked": 18446744073709551615}', LOGS["plain"]),
    ),
    "log-nan": (LOG_ARGS, seeded(state(), '{"seq": NaN}\n')),
    "log-infinity": (LOG_ARGS, seeded(state(), lines(entry(1), '{"x": Infinity}'))),
    "log-huge-number": (LOG_ARGS, seeded(state(), '{"seq": 1e999}\n')),
    "log-deep": (LOG_ARGS, seeded(state(), "[" * 200 + "]" * 200 + "\n")),
    "log-seq-above-int64": (
        LOG_ARGS,
        seeded(state(), '{"seq": 18446744073709551615, "date": "d", "decision": "m"}\n'),
    ),
    "log-boolean-seq": (LOG_ARGS, seeded(state(), '{"seq": true, "date": "d", "decision": "m"}\n')),
    "log-list-decision": (LOG_ARGS, seeded(state(), '{"seq": 1, "date": "d", "decision": [1]}\n')),
    "log-list-claim": (
        LOG_ARGS,
        seeded(state(), '{"seq": 1, "date": "d", "decision": "m", "claims": {"older": [1]}}\n'),
    ),
    "state-not-json": (LOG_ARGS, seeded("{")),
    "state-not-json-due": (DUE_ARGS, seeded("{")),
    "first-use-log": (LOG_ARGS, None),
    "first-use-all": ([*LOG_ARGS, "--all"], None),
    "first-use-due": (DUE_ARGS, None),
    "first-use-with-a-log": (LOG_ARGS, seeded(None, LOGS["plain"])),
    "first-use-in-a-repository": (LOG_ARGS, git_store),
    "first-use-gitignore-lacks-lines": (DUE_ARGS, gitignore(b"*.pyc")),
    "first-use-gitignore-complete": (LOG_ARGS, gitignore(SETTLE_LINES.encode())),
    "first-use-gitignore-crlf": (LOG_ARGS, gitignore(b"*.pyc\r\n.settle-log\r\n")),
    "first-use-gitignore-invalid-utf8": (LOG_ARGS, gitignore(b"\xff\n")),
    "first-use-gitignore-is-a-folder": (
        LOG_ARGS,
        lambda work: (
            gitignore(None)(work),
            (work / "home" / "store" / ".gitignore").mkdir(),
        ),
    ),
    "first-use-gitignore-is-a-link": (LOG_ARGS, gitignore(None, link_to="elsewhere")),
    "first-use-gitignore-is-a-link-to-a-file": (
        LOG_ARGS,
        lambda work: (
            (work / "home" / "store" / "target").write_text("x\n"),
            gitignore(None, link_to="target")(work),
        ),
    ),
    "first-use-unreadable-log-after": (LOG_ARGS, seeded(None, b'{"seq": 1}\n\xff\n')),
    "first-use-dangling-state-link": (DUE_ARGS, dangling_state),
    "state-is-a-link": (LOG_ARGS, linked_state),
    "state-empty": (LOG_ARGS, seeded("")),
    "state-blank": (DUE_ARGS, seeded(" \r\n\t\n")),
    "state-list": (LOG_ARGS, seeded("[]")),
    "state-text": (DUE_ARGS, seeded('"judged"')),
    "state-no-judged": (LOG_ARGS, seeded('{"acked": 0}')),
    "state-judged-text": (DUE_ARGS, seeded('{"judged": "x"}')),
    "state-bom": (LOG_ARGS, seeded("\ufeff" + state())),
    "state-bom-alone": (DUE_ARGS, seeded("\ufeff")),
    "state-invalid-utf8": (LOG_ARGS, write_state_bytes(b"\xff")),
    "state-invalid-utf8-late": (DUE_ARGS, write_state_bytes(b'{"judged": []}\xe2\x82')),
    "state-is-a-folder": (LOG_ARGS, lambda work: (memories_path(work) / STATE).mkdir()),
    "log-invalid-utf8": (LOG_ARGS, seeded(state(), b'{"seq": 1}\n\xff\n')),
    "log-invalid-utf8-all": ([*LOG_ARGS, "--all"], seeded(state(), b"\xc3")),
    "log-float-date": (LOG_ARGS, seeded(state(), '{"seq": 1, "date": 1.5, "decision": "m"}\n')),
    "log-float-claim": (
        LOG_ARGS,
        seeded(
            state(),
            '{"seq": 1, "date": "d", "decision": "m", "claims": {"older": 1e2, "newer": -0.5}}\n',
        ),
    ),
    "log-all-with-an-undone-float-date": (
        [*LOG_ARGS, "--all"],
        seeded(state(), lines(entry(1), '{"undo": 1, "date": 1.5}')),
    ),
}


@pytest.mark.parametrize("case", list(COMPARED))
def test_a_first_use_or_a_state_python_words_is_answered_natively(case, lone, machine, tmp_path):
    args, setup = COMPARED[case]
    compare(lone, machine, tmp_path, [Call(args)], setup)


def python_float_texts() -> list[str]:
    """Floats of every magnitude, as the shortest text Python writes them (`1e+16`, `1e-05`, `5e-324` ...)."""
    rng = random.Random(7)
    bits = [rng.getrandbits(64) for _ in range(40)]
    doubles = [struct.unpack("<d", n.to_bytes(8, "little"))[0] for n in bits]
    fixed = [
        0.1,
        1e15,
        1e16,
        1e17,
        1e22,
        1e23,
        1.5e300,
        5e-324,
        1e-4,
        1e-5,
        -0.0,
        100000.0,
        2.5,
        1 / 3,
    ]
    return [repr(x) for x in (*fixed, *doubles) if math.isfinite(x)]


VALUES = [
    *python_float_texts(),
    "NaN",
    "Infinity",
    "-Infinity",
    "1e999",
    "-1e999",
    "true",
    "false",
    "null",
    "0",
    "-0",
    "-0.0",
    '[1, 2.5, "it\'s", null, true]',
    '{"k": [1e16, {"n": NaN}], "q": "a\\"b"}',
    '"caf\\u00e9 \\ud83d\\ude00 \\n \\t"',
    '["\\u0001", "\\u007f", "\u00a0"]',
    "[]",
    "{}",
    str(2**100),
    str(-(2**127)),
    str(2**127 - 1),
]
VALUES = list(dict.fromkeys(VALUES))


@pytest.mark.parametrize("value", VALUES)
def test_a_value_prints_as_python_prints_it(value, lone, machine, tmp_path):
    """The reader and the printer against Python on a generated set: each value as a date, a decision, a claim."""
    log = lines(
        f'{{"seq": 1, "date": {value}, "decision": {value}, "claims": {{"older": {value}}}}}'
    )
    compare(lone, machine, tmp_path, [Call([*LOG_ARGS, "--all"])], seeded(state(), log))


CRASHES = {
    "log-undo-entry-with-a-seq": (
        LOG_ARGS,
        seeded(state(), lines(entry(1), '{"undo": 1, "date": "d", "seq": 9}')),
    ),  # Python ends in a traceback, whose paths differ between two installations: only the deferral is compared
    "due-judged-not-text": (DUE_ARGS, seeded('{"judged": [1, "a"]}')),
    "due-judged-nested": (DUE_ARGS, seeded('{"judged": [["a"]]}')),
    "acked-text": (LOG_ARGS, seeded(state(acked="1"), LOGS["plain"])),
    "acked-null": (LOG_ARGS, seeded(state(acked=None), LOGS["plain"])),
    "log-no-date": (LOG_ARGS, seeded(state(), '{"seq": 1, "decision": "m"}\n')),
    "log-no-decision": (LOG_ARGS, seeded(state(), '{"seq": 1, "date": "d"}\n')),
    "log-null-claims": (
        LOG_ARGS,
        seeded(state(), '{"seq": 1, "date": "d", "decision": "m", "claims": null}\n'),
    ),
    "log-text-claims": (
        LOG_ARGS,
        seeded(state(), '{"seq": 1, "date": "d", "decision": "m", "claims": "x"}\n'),
    ),
}
ENVIRONMENTS = {
    "protocol": {"MEM_REQUIRE_PROTOCOL": "1"},
    "bad-clock-pin": {"MEM_TODAY": "not-a-day"},
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup = DEFERRED[case]
    if case == "log-lone-surrogate":
        lone, _, machine, tmp_path = rig
        calls = [Call(args)]
        refused_natively(lone, machine, tmp_path, calls, [".settle-log"], setup, code=None)
        return
    if case not in REFUSED:
        defers(rig, args, setup)
        return
    lone, _, machine, tmp_path = rig
    calls = [Call(args)]
    compare(lone, machine, tmp_path / "compared", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert (code, out) == (2, "") and "mem-py" not in err and REFUSED[case] in err, err


@pytest.mark.parametrize("case", list(CRASHES))
def test_what_makes_python_fail_is_refused_before_any_write(case, rig):
    args, setup = CRASHES[case]
    lone, _, machine, tmp_path = rig
    refused_natively(lone, machine, tmp_path, [Call(args)], [".settle-"], setup, code=None)


@pytest.mark.parametrize("args", [LOG_ARGS, DUE_ARGS], ids=["log", "due"])
@pytest.mark.parametrize("env", ["protocol", "bad-clock-pin"])
def test_an_accepted_protocol_or_a_bad_clock_pin_is_answered_natively(
    args, env, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, args, seeded(state()), env=ENVIRONMENTS[env])
