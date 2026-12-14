"""Differential test of the native `mem curate --new-since EPOCH`: the count of global memories (and notes) whose file
time is after the epoch and after the local midnight that follows the last pass over the global folder.

Each case runs through `mem-py` and the lone Rust binary on a fresh copy of one machine; stdout, stderr and files are
compared. The file times are set by `setup`, so the counts do not depend on the day the test runs. A note whose text is
what `mem synthesis integrate` last wrote (the digests of the store's `.curation-log`) is not counted. What the binary
leaves to Python (a log line only Python's json reads, a log that is not UTF-8, an undo marker naming its entry as a
float) is checked to be left before any write.
"""

from __future__ import annotations

import hashlib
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


NEW_NOTE = "knowledge/cache/new-one.md"
OLD_NOTE = "knowledge/cache/old-one.md"


def sha(text: str | bytes) -> str:
    return hashlib.sha256(text.encode("utf-8") if isinstance(text, str) else text).hexdigest()


def note_text(work: Path, rel: str) -> str:
    return (work / "home" / "store" / rel).read_text(encoding="utf-8")


def integrated(work: Path, rel: str, after: str | None = None, before: str = "older") -> dict:
    """The log entry `mem synthesis integrate` leaves for a note: `after` is the digest of its current text."""
    after = sha(note_text(work, rel).encode()) if after is None else after
    return {"t": "2026-12-06T08:00:00Z", "action": "integrate", "handle": rel, "before": before,
            "after": after}  # fmt: skip


def logged(*lines, newline: str = "\n"):
    """A setup: the notes of `with_notes`, then a log of these lines (a dict, or a function of `work` giving one)."""

    def setup(work: Path) -> None:
        with_notes(work)
        texts = [
            line if isinstance(line, str) else json.dumps(line(work) if callable(line) else line)
            for line in lines
        ]
        log = work / "home" / "store" / ".curation-log"
        log.write_bytes("".join(text + newline for text in texts).encode("utf-8"))

    return setup


def with_undone_integrate(by_number: bool, edited: bool = False, newline: str = "\n"):
    """An integrate entry that a restore cancelled: the note holds the text integrate put back (`before`)."""

    def setup(work: Path) -> None:
        with_notes(work)
        line = json.dumps(
            integrated(work, NEW_NOTE, after=sha("gone"), before=note_text(work, NEW_NOTE))
        )
        ref = 0 if by_number else hashlib.sha256(line.encode()).hexdigest()[:16]
        marker = {
            "t": "2026-12-06T08:01:00Z",
            "action": "restore",
            "handle": NEW_NOTE,
            "undone": ref,
        }
        log = work / "home" / "store" / ".curation-log"
        log.write_bytes(f"{line}{newline}{json.dumps(marker)}{newline}".encode())
        if edited:
            note = work / "home" / "store" / NEW_NOTE
            note.write_text(note_text(work, NEW_NOTE) + "More.\n", encoding="utf-8", newline="\n")
            os.utime(note, (NEW, NEW))

    return setup


def with_undone_confirm(work: Path) -> None:
    """The integrate entry, then a newer entry of another action that a restore cancelled: the integrate one is live."""
    logged(rewritten)(work)
    confirm = json.dumps({
        "t": "2026-12-06T08:02:00Z",
        "action": "confirm",
        "handle": NEW_NOTE,
        "before": "x",
    })
    key = hashlib.sha256(confirm.encode()).hexdigest()[:16]
    marker = {"t": "2026-12-06T08:03:00Z", "action": "restore", "handle": NEW_NOTE, "undone": key}
    log = work / "home" / "store" / ".curation-log"
    with log.open("a", encoding="utf-8", newline="\n") as out:
        out.write(f"{confirm}\n{json.dumps(marker)}\n")


def rewritten(work: Path) -> dict:
    return integrated(work, NEW_NOTE)


def edited_after(work: Path) -> dict:
    return integrated(work, NEW_NOTE, after=sha("the text integrate wrote"))


def of_a_missing_note(work: Path) -> dict:
    return {**integrated(work, NEW_NOTE), "handle": "knowledge/cache/gone.md"}


def of_the_old_note_after_the_cutoff(work: Path) -> dict:
    return integrated(work, OLD_NOTE)


def by_a_later_entry(work: Path) -> dict:
    return integrated(work, NEW_NOTE, after="x")


MEMORIES_ONLY = (
    "2\n"  # the two memories of `aged`; the new note adds one unless integrate wrote its text
)
WITH_NEW_NOTE = "3\n"


@pytest.mark.parametrize(
    ("setup", "expected"),
    [
        pytest.param(logged(), WITH_NEW_NOTE, id="empty-log"),
        pytest.param(logged(rewritten), MEMORIES_ONLY, id="rewritten-by-integrate"),
        pytest.param(logged(edited_after), WITH_NEW_NOTE, id="edited-after-integrate"),
        pytest.param(logged(of_a_missing_note), WITH_NEW_NOTE, id="log-naming-a-missing-note"),
        pytest.param(
            logged(of_a_missing_note, rewritten), MEMORIES_ONLY, id="missing-note-and-a-live-one"
        ),
        pytest.param(
            logged("not json", '{"handle": ', "[1]", '{"handle": 3}', rewritten),
            MEMORIES_ONLY,
            id="malformed-lines",
        ),
        pytest.param(logged(rewritten, newline="\r\n"), MEMORIES_ONLY, id="crlf-log"),
        pytest.param(logged(rewritten, newline="\r"), MEMORIES_ONLY, id="cr-log"),
        pytest.param(logged(rewritten, by_a_later_entry), WITH_NEW_NOTE, id="newest-entry-wins"),
        pytest.param(logged(by_a_later_entry, rewritten), MEMORIES_ONLY, id="newest-entry-wins-2"),
        pytest.param(
            logged(of_the_old_note_after_the_cutoff), WITH_NEW_NOTE, id="stamp-of-another-note"
        ),
        pytest.param(with_undone_confirm, MEMORIES_ONLY, id="newer-entry-undone"),
        pytest.param(with_undone_integrate(by_number=False), MEMORIES_ONLY, id="undone-by-key"),
        pytest.param(with_undone_integrate(by_number=True), MEMORIES_ONLY, id="undone-by-line"),
        pytest.param(
            with_undone_integrate(by_number=False, newline="\r\n"),
            MEMORIES_ONLY,
            id="undone-by-key-crlf",
        ),
        pytest.param(
            with_undone_integrate(by_number=False, edited=True),
            WITH_NEW_NOTE,
            id="undone-then-edited",
        ),
    ],
)
@NATIVE
def test_a_note_integrate_wrote_is_not_new(setup, expected, lone, machine, tmp_path):
    call = Call(["curate", "--new-since", "1500000000"])
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], setup)
    assert (code, out, err) == (0, expected, "")


def bytes_log(content: bytes):
    def setup(work: Path) -> None:
        with_notes(work)
        (work / "home" / "store" / ".curation-log").write_bytes(content)

    return setup


@pytest.mark.parametrize(
    "setup",
    [
        pytest.param(logged('{"handle": "a.md", "x": NaN}'), id="nan-in-a-line"),
        pytest.param(logged('{"handle": "a.md", "x": "\\ud800"}'), id="lone-surrogate"),
        pytest.param(
            logged('{"action": "restore", "handle": "a.md", "undone": 1.0}'), id="undone-float"
        ),
        pytest.param(
            logged('{"action": "restore", "handle": "a.md", "undone": true}'), id="undone-true"
        ),
        *([pytest.param(aged, id="windows-file-times")] if sys.platform == "win32" else []),
    ],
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


@pytest.mark.parametrize(
    "setup",
    [
        pytest.param(bytes_log(b"\xff\xfe\n"), id="not-utf8"),
        pytest.param(
            logged('{"action": "restore", "handle": "a.md", "undone": [1]}'), id="undone-list"
        ),
    ],
)
def test_a_log_that_crashes_python_is_left_to_it_before_any_write(
    setup, lone, beside, machine, tmp_path
):
    """Python ends in a traceback, whose paths differ by binary: only the code and the hand-over are compared."""
    call = Call(["curate", "--new-since", "0"])
    [(code, out, err)] = execute(
        beside, machine, reset_with(machine, tmp_path / "beside", setup), [call]
    )
    assert code == 1 and not out and "Traceback" in err
    work = reset_with(machine, tmp_path / "lone", setup)
    before = snapshot(work)
    [(lone_code, _, lone_err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before
    assert "mem-py" in lone_err and lone_code != 0


def reset_with(machine: Machine, folder: Path, setup) -> Path:
    work = reset(machine, folder)
    setup(work)
    return work


MEMORY = "memories/g-same-1.md"


def memory_logged(handle: str, logs_in: str = "store"):
    """A setup: `aged` and a log saying integrate wrote the current text of the global memory `g-same-1`."""

    def setup(work: Path) -> None:
        aged(work)
        memory = work / "home" / "store" / MEMORY
        line = {
            "t": "2026-12-06T08:00:00Z",
            "action": "integrate",
            "handle": handle,
            "before": "older",
            "after": sha(memory.read_bytes()),
        }
        log = work / "home" / logs_in / ".curation-log"
        log.write_bytes(f"{json.dumps(line)}\n".encode())

    return setup


@pytest.mark.parametrize(
    "shape",  # (--root, MEM_MEMORIES, the handle in the log, the folder holding the log)
    [
        pytest.param(("store", "store/memories", MEMORY, "store"), id="plain"),
        pytest.param(("./store", "store/memories", MEMORY, "store"), id="root-with-a-dot"),
        pytest.param(("store", "./store/memories", MEMORY, "store"), id="memories-with-a-dot"),
        pytest.param((".", "store/memories", f"store/{MEMORY}", "."), id="root-is-the-dot"),
    ],
)
@NATIVE
def test_a_dot_part_of_the_store_path_counts_for_nothing(shape, lone, machine, tmp_path):
    root, memories, handle, logs_in = shape
    """pathlib drops `.` parts: the memory is under the store however either path is written."""
    call = Call(
        ["--root", root, "curate", "--new-since", "1500000000"],
        env={"MEM_MEMORIES": memories},
        where=".",
    )
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], memory_logged(handle, logs_in))
    assert (code, out, err) == (0, "1\n", "")


def undo_marker_of_a_later_integrate(work: Path) -> None:
    """A restore marker with a list `undone` for a handle whose newest entry is a later integrate entry."""
    logged(
        '{"action": "restore", "handle": "knowledge/cache/new-one.md", "undone": [0]}', rewritten
    )(work)


@NATIVE
def test_an_odd_undo_marker_that_is_not_the_newest_entry_is_not_looked_at(lone, machine, tmp_path):
    call = Call(["curate", "--new-since", "1500000000"])
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], undo_marker_of_a_later_integrate)
    assert (code, out, err) == (0, MEMORIES_ONLY, "")
