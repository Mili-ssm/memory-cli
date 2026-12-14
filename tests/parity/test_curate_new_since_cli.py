"""Differential test of the native `mem curate --new-since EPOCH`: the count of global memories (and notes) whose file
time is after the epoch and after the local midnight that follows the last pass over the global folder.

Each case runs through `mem-py` and the lone Rust binary on a fresh copy of one machine; stdout, stderr and files are
compared. The file times are set by `setup`, so the counts do not depend on the day the test runs. What the binary
leaves to Python (an integrate log beside the notes) is checked to be left before any write.
"""

from __future__ import annotations

import json
import os
from typing import TYPE_CHECKING

import pytest
from parity.curate_world import GLOBAL_QUEUE, PROJECT_QUEUE, build
from parity.write_cli_world import Call, compare, execute, reset, snapshot

if TYPE_CHECKING:
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow

OLD, MIDDLE, NEW = 1_000_000_000, 1_700_000_000, 2_000_000_000
# the global records of `GLOBAL_QUEUE` that are live and written by a person
TIMES = {"g-same-1": NEW, "g-same-2": MIDDLE}


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("curate-new-since"), PROJECT_QUEUE, GLOBAL_QUEUE)


def aged(work: Path) -> None:
    folder = work / "home" / "store" / "memories"
    for path in folder.glob("*.md"):
        stamp = TIMES.get(path.stem, OLD)
        os.utime(path, (stamp, stamp))


def passed_on(day: str):
    def setup(work: Path) -> None:
        aged(work)
        data = work / "home" / "data"
        data.mkdir(parents=True, exist_ok=True)
        folder = str((work / "home" / "store" / "memories").resolve())
        (data / "curated.json").write_text(
            json.dumps({folder: day}), encoding="utf-8", newline="\n"
        )

    return setup


@pytest.mark.parametrize("epoch", ["0", "1500000000", "1.7e9", "1e10", "nan", "inf"])
def test_the_files_written_since_the_epoch_are_counted(epoch, lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["curate", "--new-since", epoch])], aged
    )
    assert (code, err) == (0, "")
    expected = {"0": 2, "1500000000": 2, "1.7e9": 1, "1e10": 0, "nan": 0, "inf": 0}[epoch]
    assert int(out) == expected


@pytest.mark.parametrize("day", ["2001-09-09", "2023-11-14", "2023-11-15", "2033-05-18"])
@pytest.mark.parametrize("zone", ["UTC", "America/New_York", "Asia/Kolkata", "Pacific/Auckland"])
def test_the_local_midnight_after_the_last_pass_raises_the_cutoff(
    day, zone, lone, machine, tmp_path
):
    call = Call(["curate", "--new-since", "0"], env={"TZ": zone})
    [(_, out, _)] = compare(lone, machine, tmp_path, [call], passed_on(day))
    # 1.7e9 is 2023-11-14 22:13 UTC: before the next local midnight in UTC and New York, after it in Kolkata and Auckland
    midnight_before_middle = zone in {"Asia/Kolkata", "Pacific/Auckland"}
    expected = {
        "2001-09-09": 2,
        "2023-11-14": 2 if midnight_before_middle else 1,
        "2023-11-15": 1,
        "2033-05-18": 0,
    }
    assert int(out) == expected[day]


def test_a_store_that_is_not_a_folder_counts_the_memories_only(lone, machine, tmp_path):
    call = Call(["--root", str(machine.root / "nowhere"), "curate", "--new-since", "0"])
    compare(lone, machine, tmp_path, [call], aged)


def test_a_store_with_an_integrate_log_is_left_to_python(lone, beside, machine, tmp_path):
    def with_log(work: Path) -> None:
        aged(work)
        (work / "home" / "store" / ".curation-log").write_text("", encoding="utf-8", newline="\n")

    call = Call(["curate", "--new-since", "0"])
    compare(beside, machine, tmp_path / "beside", [call], with_log)
    work = reset(machine, tmp_path / "lone")
    with_log(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before
    assert "mem-py" in err and code != 0
