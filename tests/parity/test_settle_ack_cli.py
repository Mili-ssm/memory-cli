"""Differential test of the native `mem settle ack` against the Python launcher.

One machine (a store with global memories) is built once; each case seeds `.settle-state.json` and `.settle-log` in a
fresh copy, runs the command through `mem-py` and then through the Rust binary on a reset copy. Compared: exit code,
both streams and every file and folder (the state is written back with `acked` set; a first use also writes the state
and the `.gitignore` lines). The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show the binary leaves the machine as it was (no state, no `.gitignore`, no lock) and hands over.
"""

from __future__ import annotations

import json
from typing import TYPE_CHECKING, Any

import pytest
from parity.refusals_w2a import refused_natively
from parity.usage_parity import handed_over
from parity.write_cli_world import (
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

STATE = ".settle-state.json"
LOG = ".settle-log"
ACK = ["settle", "ack"]


def record(claim: str) -> str:
    return "\n".join(
        ["---", "kind: lesson", f"claim: {claim}", "created: 2026-11-01", "observed: 2",
         "status: active", "---", "Body.\n"]
    )  # fmt: skip


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    folder = machine.store / "memories"
    folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name in ("judged-one", "new-one"):
        (folder / f"{name}.md").write_bytes(record(name).encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("settle-ack-cli"))


def entry(seq: int, **extra: Any) -> str:
    body = {"seq": seq, "date": "2026-12-01", "decision": "merge", "claims": {"older": "a"}}
    return json.dumps({**body, **extra})


def lines(*entries: str) -> str:
    return "".join(f"{line}\n" for line in entries)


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


UNDO_1 = json.dumps({"undo": 1, "date": "2026-12-05"})
CASES = {
    "no-log": (state(), None),
    "empty-log": (state(), ""),
    "three": (state(), lines(entry(1), entry(2), entry(3))),
    "partly-acked": (state(acked=2), lines(entry(1), entry(2), entry(3))),
    "all-acked": (state(acked=3), lines(entry(1), entry(2), entry(3))),
    "acked-beyond": (state(acked=99), lines(entry(1), entry(2))),
    "acked-negative": (state(acked=-3), lines(entry(1), entry(2))),
    "acked-float": (state(acked=1.5), lines(entry(1), entry(2))),
    "acked-nan": ('{"judged": [], "acked": NaN}', lines(entry(1), entry(2))),
    "acked-infinity": ('{"judged": [], "acked": Infinity}', lines(entry(1), entry(2))),
    "acked-bool": (state(acked=True), lines(entry(1), entry(2))),
    "acked-huge": ('{"judged": [], "acked": 18446744073709551615}', lines(entry(1), entry(2))),
    "no-acked-key": (json.dumps({"judged": []}), lines(entry(1), entry(2))),
    "undone": (state(), lines(entry(1), entry(2), UNDO_1)),
    "undone-falsy-date": (state(), lines(entry(1), json.dumps({"undo": 1, "date": ""}))),
    "undone-float-date": (state(), lines(entry(1), json.dumps({"undo": 1, "date": 1.5}))),
    "undo-entry-with-a-seq": (
        state(),
        lines(entry(1), '{"undo": 1, "date": "d", "seq": 9}'),
    ),
    "unordered": (state(), lines(entry(3), entry(1), entry(2))),
    "duplicate-seq": (state(), lines(entry(1), entry(1))),
    "negative-seq": (state(), lines(entry(-1), entry(-2))),
    "zero-seq": (state(), lines(entry(0))),
    "float-seq-ignored": (state(), lines('{"seq": 1.0}', entry(2))),
    "bad-lines": (state(), "not json\n" + lines(entry(1), "[1]", "7") + entry(2)),
    "crlf": (state(), entry(1) + "\r\n" + entry(2) + "\r\n"),
    "extra-state-keys": (
        state(extra={"a": [1, 2]}, offered_pairs=[["a", "b"]], offers={"a|b": 2}),
        lines(entry(1)),
    ),
    "no-claims": (state(), lines('{"seq": 4}')),  # `ack` never reads the claims
    "log-invalid-utf8": (state(), b'{"seq": 1}\n\xff\n'),  # refused after the state is read
    "state-not-json": ("{", lines(entry(1))),
    "state-no-judged": ('{"acked": 0}', lines(entry(1))),
    "state-whitespace": (" \n" + state() + "\n", lines(entry(1))),
    "first-use-no-log": (None, None),
    "first-use-with-log": (None, lines(entry(1), entry(2))),
    "first-use-bad-log": (None, b"\xff"),
}


@pytest.mark.parametrize("case", list(CASES))
def test_ack_acknowledges_every_settling_as_python_does(case, lone, machine, tmp_path):
    state_text, log_text = CASES[case]
    results = compare(lone, machine, tmp_path, [Call(ACK)], seeded(state_text, log_text))
    [(code, out, _)] = results
    if case == "partly-acked":
        assert (code, out) == (0, "acknowledged 1\n")
    if case == "three":
        assert (code, out) == (0, "acknowledged 3\n")


def test_a_missing_memories_folder_is_refused_without_a_state(lone, machine, tmp_path):
    nowhere = str(machine.root / "home" / "nowhere")
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(ACK, env={"MEM_MEMORIES": nowhere})]
    )
    assert (code, out, err) == (2, "", "mem: there is no global memories folder.\n")


def test_a_read_only_store_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        seeded(state(), lines(entry(1)))(work)
        (work / "home" / "store" / "mem-store.yaml").unlink()

    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(ACK, env=env)], setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the memories folder is inside the store")


def test_acknowledging_twice_counts_nothing_the_second_time(lone, machine, tmp_path):
    results = compare(
        lone, machine, tmp_path, [Call(ACK), Call(ACK)], seeded(state(), lines(entry(1), entry(2)))
    )
    assert [out for _, out, _ in results] == ["acknowledged 2\n", "acknowledged 0\n"]


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, args, setup, *, kind=None):
    """Python answers (the call crashes there): the binary leaves the machine as it was and names `mem-py`."""
    lone, _, machine, tmp_path = rig
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (code, err)
    assert kind is None or f"hand-over ({kind})" in err, err


CRASHES = {
    "acked-text": seeded(state(acked="1"), lines(entry(1))),
    "acked-null": seeded(state(acked=None), lines(entry(1))),
    "acked-list": seeded(state(acked=[1]), lines(entry(1))),
}
HANDED_OVER = {
    "boolean-seq": seeded(state(), lines('{"seq": true}')),
    "seq-above-128-bits": seeded(state(), '{"seq": 1' + "0" * 40 + "}\n"),
    "judged-not-text": seeded('{"judged": [1]}', lines(entry(1))),
}


@pytest.mark.parametrize("case", list(CRASHES))
def test_what_makes_python_fail_is_refused_before_any_write(case, rig):
    lone, _, machine, tmp_path = rig
    calls = [Call(ACK)]
    refused_natively(lone, machine, tmp_path, calls, ["settle"], CRASHES[case], code=None)


@pytest.mark.parametrize("case", list(HANDED_OVER))
def test_what_the_port_does_not_hold_is_left_to_python_before_any_write(case, rig):
    lone, _, machine, tmp_path = rig
    if case == "boolean-seq":
        work = reset(machine, tmp_path / "lone")
        HANDED_OVER[case](work)
        [(code, _, err)] = execute(lone, machine, work, [Call(ACK)])
        assert code == 0 and "mem-py" not in err, (code, err)
        return
    refused_natively(
        lone, machine, tmp_path, [Call(ACK)], [".settle-"], HANDED_OVER[case], code=None
    )


@pytest.mark.parametrize(
    "words", [["settle", "ac"], ["settle", "ack", "x"], ["settle", "ack", "-h"]]
)
def test_an_abbreviation_an_extra_word_or_help_stays_python(words, rig):
    defers(rig, words, seeded(state(), lines(entry(1))))
