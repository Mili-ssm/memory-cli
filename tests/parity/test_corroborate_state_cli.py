"""`mem-corroborate undo`, `status` and `ack`: Python against the Rust binary on equal data folders, and the journal
and `seen.json` one version writes read by the other."""

from __future__ import annotations

import hashlib
import json
import os
import sys
import time
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from memory_cli.corroborate.state import Journal
from parity import driver_world as dw
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

ENTRY = "mem-corroborate"
GOLDEN = Path(__file__).with_name("corroborate_journal.golden.jsonl")
SEEN = {
    "refused": {"L1": "2026-01-01", "L2": "2026-01-01", "é": "x"},
    "fingerprint": "f",
    "retry": {"fingerprint": "g", "count": 1},
}


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("corroborate-install"), (ENTRY,))


def world(root: Path, impl: str, tools: dw.Install) -> dw.World:
    store = root / "gmem"
    store.mkdir(parents=True)
    fake = FakeClaude(root / "fake")
    env = dw.environment(root, tools, fake)
    state = root / "data" / "corroborate"
    return dw.World(root, impl, ENTRY, tools, store, state, fake, env)


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def make_run(w: dw.World, stamp: str) -> Path:
    run = w.state / "runs" / stamp
    run.mkdir(parents=True, mode=0o700)
    return run


def python_run(w: dw.World, stamp: str = "one") -> Path:
    """A run as the Python pass journals it: a record changed twice, one created, one created and removed."""
    run = make_run(w, stamp)
    a, b = w.store / "a.md", w.store / "b.md"
    if not a.exists():
        write(a, "one\n")
    journal = Journal(run)
    before = journal.watch_folder(w.store)
    write(a, f"two {stamp}\n")
    write(b, "new\n")
    write(w.store / ".curation-log", f"x {stamp}\n")
    journal.commit("write_global", before, w.store)
    before = journal.watch([a])
    write(a, f"three {stamp}\n")
    journal.commit("merge", before)
    write(w.state / "seen.json", json.dumps(SEEN))
    write(run / "seen-added.json", json.dumps({"marked": ["L2", "é"]}))
    return run


def seen_state(w: dw.World) -> dict:
    """The state and store trees, the saved copies named by the file they copy (their names hash its path)."""
    files = [w.store / name for name in ("a.md", "b.md", ".curation-log")]
    names = {hashlib.sha1(str(p).encode()).hexdigest()[:16]: p.name for p in files}
    state = {}
    for key, value in dw.tree(w, w.state).items():
        head, _, name = key.rpartition("/")
        state[f"{head}/{names.get(name, name)}"] = value
    return {"state": state, "store": dw.tree(w, w.store)}


Step = tuple[str, ...] | str


def both(
    tmp_path: Path,
    tools: dw.Install,
    setup: Callable[[dw.World], object],
    *calls: tuple[str, ...],
    same_err: bool = True,
) -> list[tuple[int, str, str]]:
    """The same setup and calls on a Python world and a Rust world: equal outcomes and files after each call."""
    worlds = [world(tmp_path / impl, impl, tools) for impl in dw.IMPLS]
    for w in worlds:
        setup(w)
    seen = []
    for args in calls:
        shown = []
        for w in worlds:
            done = w.run(*args)
            err = dw.norm(w, done.err) if same_err else bool(done.err)
            shown.append(((done.code, dw.norm(w, done.out), err), seen_state(w)))
        assert shown[1] == shown[0], args
        seen.append(shown[0][0])
    rust = worlds[1]
    assert rust.native_drivers and not rust.python_drivers
    return seen


def test_the_log_of_python_starts_sees_a_hand_over(tmp_path, tools):
    w = world(tmp_path / "w", "rs", tools)
    assert w.run("status", env={"MEM_IMPL": "python"}).code == 0
    assert w.python_drivers, "without this the native cases prove nothing"


def test_undo_of_a_run_and_a_second_undo(tmp_path, tools):
    first, second = both(tmp_path, tools, python_run, ("undo", "one"), ("undo", "one"))
    assert first == (0, "mem-corroborate: undone: 3 files\n", "")
    assert second == (0, "mem-corroborate: run one was already undone\n", "")
    store = tmp_path / "rs" / "gmem"
    assert (store / "a.md").read_text(encoding="utf-8") == "one\n"
    assert not (store / "b.md").exists() and not (store / ".curation-log").exists()


def two_runs(w: dw.World) -> None:
    python_run(w, "one")
    python_run(w, "two")


def test_undo_of_the_last_run_then_of_a_named_earlier_one(tmp_path, tools):
    refused, last, named = both(
        tmp_path, tools, two_runs, ("undo", "one"), ("undo", "two"), ("undo", "one")
    )
    assert refused[0] == 1 and "changed since the run" in refused[2]
    assert last[0] == named[0] == 0


def edited(w: dw.World) -> None:
    python_run(w)
    write(w.store / "a.md", "mine\n")


def backup(w: dw.World) -> Path:
    name = hashlib.sha1(str(w.store / "a.md").encode()).hexdigest()[:16]
    return python_run(w) / "before" / name


def missing_backup(w: dw.World) -> None:
    backup(w).unlink()


def damaged_backup(w: dw.World) -> None:
    path = backup(w)
    path.unlink()
    path.mkdir(mode=0o700)


def journal_line(line: bytes) -> Callable[[dw.World], None]:
    def setup(w: dw.World) -> None:
        with (python_run(w) / "journal.jsonl").open("ab") as journal:
            journal.write(line)

    return setup


def no_journal(w: dw.World) -> None:
    (python_run(w) / "journal.jsonl").unlink()


@pytest.mark.parametrize(
    "setup",
    [
        edited,
        missing_backup,
        damaged_backup,
        no_journal,
        journal_line(b"{half"),
        journal_line(b"\n"),
    ],
    ids=["edited", "missing-backup", "damaged-backup", "no-journal", "half-row", "empty-row"],
)
def test_a_refused_undo_writes_nothing(tmp_path, tools, setup):
    w = world(tmp_path / "before", "rs", tools)
    setup(w)
    expected = seen_state(w)
    (done,) = both(tmp_path, tools, setup, ("undo", "one"))
    assert done[0] == 1 and not done[1]
    after = world_again(tmp_path / "rs", tools)
    lock = "/run.lock"  # taking the lock makes its file
    got = seen_state(after)
    got["state"].pop(lock, None)
    assert got == expected


def world_again(root: Path, tools: dw.Install) -> dw.World:
    """The world at `root`, already made, for reading its files."""
    fake = FakeClaude(root / "fake")
    state = root / "data" / "corroborate"
    return dw.World(root, "rs", ENTRY, tools, root / "gmem", state, fake, {})


def test_a_journal_that_is_not_utf8_is_refused(tmp_path, tools):
    (done,) = both(tmp_path, tools, journal_line(b"\xff\n"), ("undo", "one"), same_err=False)
    assert done[0] == 1 and done[2]


def test_a_row_that_names_no_file_is_skipped(tmp_path, tools):
    (done,) = both(tmp_path, tools, journal_line(b'[1]\n{"file": 3}\n'), ("undo", "one"))
    assert done[0] == 0


def killed_before_the_write(w: dw.World) -> None:
    """Rows on disk, the files still as before the run: one with a saved copy and one to be created."""
    run = make_run(w, "one")
    a, b = w.store / "a.md", w.store / "b.md"
    write(a, "one\n")
    write(run / "before" / hashlib.sha1(str(a).encode()).hexdigest()[:16], "one\n")
    rows = [
        {"action": "merge", "file": str(path), "created": created, "hash": "0" * 64}
        for path, created in ((a, False), (b, True))
    ]
    write(run / "journal.jsonl", "".join(f"{json.dumps(row)}\n" for row in rows))


def test_a_run_killed_after_the_row_and_before_the_write(tmp_path, tools):
    (done,) = both(tmp_path, tools, killed_before_the_write, ("undo", "one"))
    assert done == (0, "mem-corroborate: undone: 0 files\n", "")


def fill_run(w: dw.World) -> None:
    write(python_run(w) / "fill", "")


def test_the_undo_of_a_fill_run_leaves_seen_json(tmp_path, tools):
    both(tmp_path, tools, fill_run, ("undo", "one"))
    seen = tmp_path / "rs" / "data" / "corroborate" / "seen.json"
    assert json.loads(seen.read_text(encoding="utf-8")) == SEEN


@pytest.mark.parametrize("stamp", ["..", "a/b", "none"])
def test_a_stamp_that_names_no_run(tmp_path, tools, stamp):
    (done,) = both(tmp_path, tools, python_run, ("undo", stamp))
    assert done[0] == 2


@pytest.mark.skipif(
    sys.platform == "win32" or os.geteuid() == 0, reason="needs a folder that refuses new files"
)
def test_an_undo_that_cannot_forget_the_run_can_be_run_again(tmp_path, tools):
    """The Rust order, unlike Python's: `seen.json` before the `undone` marker."""
    w = world(tmp_path / "w", "rs", tools)
    run = python_run(w)
    write(w.state / "run.lock", "")
    w.state.chmod(0o500)
    try:
        failed = w.run("undo", "one")
    finally:
        w.state.chmod(0o700)
    assert failed.code == 1 and "seen.json" in failed.err
    assert not (run / "undone").exists()
    assert w.run("undo", "one").code == 0
    seen = json.loads((w.state / "seen.json").read_text(encoding="utf-8"))
    assert "fingerprint" not in seen and list(seen["refused"]) == ["L1"]
    assert (run / "undone").exists()


def test_a_created_memory_that_cannot_be_read_refuses_the_undo(tmp_path, tools):
    """Python takes any read error for a file that is gone; only "not found" does here."""
    w = world(tmp_path / "w", "rs", tools)
    run = python_run(w)
    (w.store / "b.md").unlink()
    (w.store / "b.md").mkdir()
    before = seen_state(w)
    done = w.run("undo", "one")
    assert done.code == 1 and "b.md" in done.err and not done.out
    after = seen_state(w)
    after["state"].pop("/run.lock", None)
    assert after == before and not (run / "undone").exists()


def status_file(**data: object) -> Callable[[dw.World], None]:
    def setup(w: dw.World) -> None:
        write(w.state / "status.json", json.dumps(data))

    return setup


STATUSES = {
    "none": lambda _w: None,
    "empty": status_file(),
    "ok": status_file(state="ok", started=5.0, cost=0.12345, log="/l/é.txt", failure=None),
    "failed": status_file(state="failed", failure={"at": 1, "reason": "boom", "log": ""}),
    "stale": status_file(state="running", started=1),
    "running": status_file(state="running", started=time.time()),
    "fill": status_file(
        state="ok",
        fill={"written": 2, "refused_code": 1, "refused_check": 0, "to_triage": 3, "stopped": "x"},
    ),
    "quiet-fill": status_file(state="ok", fill={"written": 0}),
}


@pytest.mark.parametrize("setup", STATUSES.values(), ids=STATUSES.keys())
def test_status_then_ack_then_status(tmp_path, tools, setup):
    calls = both(tmp_path, tools, setup, ("status",), ("ack",), ("status",))
    assert [done[0] for done in calls] == [0, 0, 0]


@pytest.mark.parametrize("command", ["run", "auto", "fill", "reword", "digest"])
def test_a_command_not_ported_is_refused(tmp_path, tools, command):
    w = world(tmp_path / "w", "rs", tools)
    done = w.run(command, "--dry-run")
    assert (done.code, done.out) == (2, "")
    assert "not ported" in done.err and command in done.err
    assert not w.state.exists() and not w.python_drivers


def scenario(root: Path) -> tuple[Path, Path]:
    """The actions of the Rust test `the_rows_and_the_saved_copy_are_those_python_writes`, journaled by Python."""
    run, gmem = root / "run", root / "gmem"
    run.mkdir(parents=True)
    gmem.mkdir()
    a, b = gmem / "a.md", gmem / "b.md"
    write(a, "one\n")
    journal = Journal(run)
    before = journal.watch_folder(gmem)
    write(a, "two\n")
    write(b, "new\n")
    write(gmem / ".curation-log", "x\n")
    journal.commit("write_global", before, gmem)
    before = journal.watch([a])
    write(a, "three\n")
    journal.commit("merge", before)
    before = journal.watch([b])
    b.unlink()
    journal.commit("cases", before)
    return run, gmem


def test_the_journal_the_rust_writer_is_held_to_is_the_python_one(tmp_path):
    """The Rust unit test compares the Rust writer with this file, so the undo of Python's journal in the cases above
    and of Rust's one is the same undo."""
    run, _ = scenario(tmp_path)
    written = (run / "journal.jsonl").read_text(encoding="utf-8")
    root = json.dumps(str(tmp_path))[1:-1]
    assert written.replace(root, "<ROOT>").replace("\\\\", "/") == GOLDEN.read_text(
        encoding="utf-8"
    )


def rust_run(w: dw.World) -> None:
    """The run of the golden journal, as the Rust writer leaves it (the same bytes, in this world's paths)."""
    run = make_run(w, "one")
    write(w.store / "a.md", "three\n")
    write(w.store / ".curation-log", "x\n")
    a = w.store / "a.md"
    write(run / "before" / hashlib.sha1(str(a).encode()).hexdigest()[:16], "one\n")
    rows = []
    for line in GOLDEN.read_text(encoding="utf-8").splitlines():
        row = json.loads(line)
        row["file"] = str(Path(row["file"].replace("<ROOT>/gmem", str(w.store))))
        rows.append(f"{json.dumps(row, ensure_ascii=False)}\n")
    write(run / "journal.jsonl", "".join(rows))


@pytest.mark.parametrize("impl", dw.IMPLS)
def test_both_versions_undo_the_run_of_the_rust_writer(tmp_path, tools, impl):
    w = world(tmp_path / impl, impl, tools)
    rust_run(w)
    done = w.run("undo", "one")
    assert (done.code, done.out) == (0, "mem-corroborate: undone: 2 files\n")
    assert (w.store / "a.md").read_text(encoding="utf-8") == "one\n"
    assert not (w.store / ".curation-log").exists() and not (w.store / "b.md").exists()
