"""Differential test of the native `mem curate --new-since EPOCH`: the count of global memories (and notes) whose file
time is after the epoch and after the local midnight that follows the last pass over the global folder.

Each case runs through `mem-py` and the lone Rust binary on a fresh copy of one machine; stdout, stderr and files are
compared. The file times are set by `setup`, so the counts do not depend on the day the test runs. What the binary
leaves to Python (an integrate log beside the notes) is checked to be left before any write.
"""

from __future__ import annotations

import json
import os
import sys
from typing import TYPE_CHECKING

import pytest
from parity.curate_world import GLOBAL_QUEUE, PROJECT_QUEUE, build
from parity.write_cli_world import Call, compare, execute, reset, snapshot

if TYPE_CHECKING:
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow

# the binary leaves the count to Python on Windows (file times): the native comparisons run on the other systems
NATIVE = pytest.mark.skipif(
    sys.platform == "win32", reason="file times on Windows are left to Python"
)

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


def with_notes(work: Path) -> None:
    """A note written after the cutoff of `1500000000` and one written before it, both in the store."""
    aged(work)
    for name, stamp in {"new-one": NEW, "old-one": OLD}.items():
        path = work / "home" / "store" / "knowledge" / "cache" / f"{name}.md"
        path.parent.mkdir(parents=True, exist_ok=True)
        text = f"---\nclaim: {name}\ntopics: [cache]\n---\n\n## Claim\n\nA claim.\n"
        path.write_text(text, encoding="utf-8", newline="\n")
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
@NATIVE
def test_the_files_written_since_the_epoch_are_counted(epoch, lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["curate", "--new-since", epoch])], aged
    )
    assert (code, err) == (0, "")
    expected = {"0": 2, "1500000000": 2, "1.7e9": 1, "1e10": 0, "nan": 0, "inf": 0}[epoch]
    assert int(out) == expected


@pytest.mark.parametrize("day", ["2001-09-09", "2023-11-14", "2023-11-15", "2033-05-18"])
@pytest.mark.parametrize("zone", ["UTC", "America/New_York", "Asia/Kolkata", "Pacific/Auckland"])
@NATIVE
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


@NATIVE
def test_the_epoch_wins_over_an_earlier_midnight_after_the_pass(lone, machine, tmp_path):
    # the day after 2001-09-09 starts before the epoch (2023-11-14): only the epoch cuts, so one file is newer
    call = Call(["curate", "--new-since", "1700000000"])
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], passed_on("2001-09-09"))
    assert (code, out, err) == (0, "1\n", "")


@pytest.mark.parametrize("epoch", ["0", "1500000000", "1.7e9"])
@NATIVE
def test_the_notes_written_since_the_epoch_are_counted(epoch, lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["curate", "--new-since", epoch])], with_notes
    )
    assert (code, err) == (0, "")
    # the memories give 2, 2 and 1 (see above); the new note adds one, the old one counts only above epoch 0
    assert int(out) == {"0": 4, "1500000000": 3, "1.7e9": 2}[epoch]


@pytest.mark.parametrize(
    "env",
    [{"MEM_PROJECT_ID": "ghost"}, {"MEM_PROJECT": "~nosuchuser_zz"}],
    ids=["unreachable-link", "bad-project"],
)
@NATIVE
def test_the_project_is_never_looked_at(env, lone, machine, tmp_path):
    # `mem curate --global` refuses the first and crashes on the second, where the count prints
    call = Call(["curate", "--new-since", "0"], env=env)
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], aged)
    assert (code, out, err) == (0, "2\n", "")


@pytest.mark.parametrize(
    "flags",
    [["--done"], ["--notes"], ["--project"], ["--global"], ["--notes", "--done", "--global"]],
    ids=lambda flags: "+".join(flag.strip("-") for flag in flags),
)
@NATIVE
def test_the_count_wins_over_the_other_forms(flags, lone, machine, tmp_path):
    call = Call(["curate", *flags, "--new-since", "1500000000"])
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], with_notes)
    assert (code, out, err) == (0, "3\n", "")


@NATIVE
def test_a_store_that_is_not_a_folder_counts_the_memories_only(lone, machine, tmp_path):
    call = Call(["--root", str(machine.root / "nowhere"), "curate", "--new-since", "0"])
    compare(lone, machine, tmp_path, [call], aged)


def with_log(work: Path) -> None:
    aged(work)
    (work / "home" / "store" / ".curation-log").write_text("", encoding="utf-8", newline="\n")


@pytest.mark.parametrize(
    "setup",
    [with_log, *([aged] if sys.platform == "win32" else [])],
    ids=["integrate-log", *(["windows-file-times"] if sys.platform == "win32" else [])],
)
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    setup, lone, beside, machine, tmp_path
):
    call = Call(["curate", "--new-since", "0"])
    compare(beside, machine, tmp_path / "beside", [call], setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before
    assert "mem-py" in err and code != 0
