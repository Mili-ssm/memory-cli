"""A memory file or curation log from a cloned repository is read within a size cap, never whole."""

import contextlib
import json
import os

import pytest
from memory_cli.commands.memory import moves as memory_command
from memory_cli.core import safe_io
from memory_cli.memories import journal, model, parse
from support.markers import posix_fifo

GOOD = "---\nkind: lesson\nclaim: A claim that is long enough to be a claim.\n---\nBody\n"


class Logged:
    handle = "m"

    def __init__(self, path):
        self.path = path


def sparse(path, size):
    with path.open("wb") as handle:
        handle.truncate(size)


@pytest.fixture
def no_whole_reads(monkeypatch):
    """A whole-file read of a memory folder would be the defect: make it fail loudly."""

    def refuse(*_args, **_kwargs):
        raise AssertionError("a memory file was read whole")

    monkeypatch.setattr("pathlib.Path.read_text", refuse)
    monkeypatch.setattr("pathlib.Path.read_bytes", refuse)


class Spy:
    """Every read the engine makes on the handles `safe_io` opens: `(bytes asked, bytes returned)`."""

    def __init__(self, handle, reads):
        self._handle = handle
        self._reads = reads

    def read(self, size=-1):
        data = self._handle.read(size)
        self._reads.append((size, len(data)))
        return data

    def __getattr__(self, name):
        return getattr(self._handle, name)


@pytest.fixture
def reads(monkeypatch):
    """The sizes of the reads on the handles `safe_io` opens: an unbounded `read()` would show as a size below 0."""
    seen: list[tuple[int | None, int]] = []
    real = safe_io._open_regular

    @contextlib.contextmanager
    def spied(path, follow_symlinks):
        with real(path, follow_symlinks) as handle:
            yield Spy(handle, seen)

    monkeypatch.setattr(safe_io, "_open_regular", spied)
    return seen


def assert_bounded(reads, limit):
    """Each read asks for at most `limit` bytes and the files together hand back no more than that plus one read."""
    assert reads
    assert all(asked is not None and 0 <= asked <= limit for asked, _ in reads), reads


def test_a_huge_memory_file_is_an_unparseable_record_and_is_never_read(
    tmp_path, no_whole_reads, reads
):
    folder = tmp_path / ".memory"
    folder.mkdir()
    # 16x the cap is as refused as 4 GiB; Windows (NTFS) zero-fills what it cannot keep sparse, which took 33 s of
    # disk and stalled every other worker
    sparse(folder / "big.md", 16 * model.MAX_FILE_BYTES)
    (folder / "ok.md").write_text(GOOD, encoding="utf-8")
    found = {m.handle: m for m in parse.load_memories(folder, "project")}
    assert found["ok"].error is None
    assert "larger than 1024 KiB" in (found["big"].error or "")
    assert_bounded(reads, model.MAX_FILE_BYTES + 1)
    assert sum(got for _, got in reads) <= model.MAX_FILE_BYTES + 1 + len(
        GOOD
    )  # the huge file gave one capped read


def test_a_memory_file_just_over_the_cap_is_refused_and_one_at_the_cap_is_read(tmp_path):
    folder = tmp_path / ".memory"
    folder.mkdir()
    body = "x" * (model.MAX_FILE_BYTES - len(GOOD.encode()))
    (folder / "at.md").write_text(GOOD + body, encoding="utf-8")
    (folder / "over.md").write_text(GOOD + body + "x", encoding="utf-8")
    found = {m.handle: m for m in parse.load_memories(folder, "project")}
    assert found["at"].error is None
    assert found["over"].error is not None


@posix_fifo
def test_a_fifo_named_as_a_memory_is_not_read(tmp_path):
    folder = tmp_path / ".memory"
    folder.mkdir()
    os.mkfifo(folder / "pipe.md")
    # a FIFO is not a regular file: the listing skips it, and reading it directly is refused without blocking
    with pytest.raises(safe_io.UnsafePathError):
        safe_io.read_bounded(folder / "pipe.md", 10)


def test_a_symlink_is_refused_unless_followed(tmp_path):
    real = tmp_path / "real.md"
    real.write_text("x", encoding="utf-8")
    link = tmp_path / "link.md"
    link.symlink_to(real)
    with pytest.raises(safe_io.UnsafePathError):
        safe_io.read_bounded(link, 10)
    assert safe_io.read_bounded(link, 10, follow_symlinks=True) == b"x"


def test_a_global_memory_that_is_a_symlink_is_still_read(tmp_path):
    folder = tmp_path / "memories"
    folder.mkdir()
    real = tmp_path / "real.md"
    real.write_text(GOOD, encoding="utf-8")
    (folder / "linked.md").symlink_to(real)
    assert parse.load_memories(folder, "global")[0].error is None


def test_a_huge_curation_log_is_read_only_from_its_tail(
    tmp_path, monkeypatch, no_whole_reads, reads
):
    tail = 64 * 1024  # a small tail keeps the file small: 16x the cap is as refused as 4 GiB
    monkeypatch.setattr(journal, "LOG_TAIL_BYTES", tail)
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    entry = json.dumps({"action": "edit", "handle": "m", "before": "old"}) + "\n"
    with (tmp_path / journal.CURATION_LOG).open("wb") as log:
        log.write(
            entry.encode()
        )  # a valid entry far before the tail: a read of the whole file would find it
        log.truncate(16 * tail)
    assert journal.last_log_entry(Logged(memory)) is None
    assert_bounded(reads, tail + 1)
    assert sum(got for _, got in reads) <= tail + 1


def test_a_curation_log_over_one_mib_still_yields_its_last_entry(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    log = tmp_path / journal.CURATION_LOG
    old = json.dumps({"action": "x", "handle": "m", "before": "o" * 3000}) + "\n"
    last = json.dumps({"action": "y", "handle": "m", "before": "newest"}) + "\n"
    log.write_text(old * 400 + last, encoding="utf-8")  # about 1.2 MiB
    assert log.stat().st_size > model.MAX_FILE_BYTES
    entry = journal.last_log_entry(Logged(memory))
    assert entry is not None
    assert entry["before"] == "newest"
    assert entry["skipped"] == 0  # the cut first line is dropped, not counted as damage


def test_a_curation_log_larger_than_the_tail_is_read_from_its_end(tmp_path, monkeypatch):
    monkeypatch.setattr(journal, "LOG_TAIL_BYTES", 500)
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    lines = [json.dumps({"action": "y", "handle": "m", "before": f"v{i}"}) for i in range(50)]
    (tmp_path / journal.CURATION_LOG).write_text("\n".join(lines) + "\n", encoding="utf-8")
    entry = journal.last_log_entry(Logged(memory))
    assert entry is not None
    assert entry["before"] == "v49"
    assert entry["skipped"] == 0


def test_a_curation_log_that_is_a_symlink_is_refused(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    real = tmp_path / "real.log"
    real.write_text(json.dumps({"handle": "m", "before": "x"}) + "\n", encoding="utf-8")
    log = tmp_path / journal.CURATION_LOG
    try:
        log.symlink_to(real)
    except OSError as error:  # Windows without the symlink privilege
        pytest.skip(f"cannot create a symlink: {error}")
    assert journal.last_log_entry(Logged(memory)) is None


@posix_fifo
def test_a_curation_log_that_is_a_fifo_is_refused(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    os.mkfifo(tmp_path / journal.CURATION_LOG)
    assert journal.last_log_entry(Logged(memory)) is None


def _line(handle, before, **more):
    return json.dumps({"action": "edit", "handle": handle, "before": before, **more})


def test_an_undo_marker_still_pairs_with_its_entry_after_the_log_grows_past_the_tail(
    tmp_path, monkeypatch
):
    monkeypatch.setattr(journal, "LOG_TAIL_BYTES", 2500)
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    log = tmp_path / journal.CURATION_LOG
    fill = [_line("other", "f")] * 30
    log.write_text("\n".join([*fill, _line("m", "v0"), _line("m", "v1")]) + "\n", encoding="utf-8")
    first = journal.last_log_entry(Logged(memory))
    assert first is not None
    assert first["before"] == "v1"
    journal.restore(Logged(memory), first)
    with log.open("a", encoding="utf-8") as out:
        out.write("\n".join([_line("other", "f")] * 40) + "\n")  # the window moves on
    assert log.stat().st_size > 2500
    entry = journal.last_log_entry(Logged(memory))
    assert entry is not None
    assert entry["before"] == "v0"


def test_an_undo_marker_pairs_after_older_lines_are_cut_from_the_log(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    log = tmp_path / journal.CURATION_LOG
    lines = [_line("m", "v0"), _line("m", "v1"), _line("m", "v2")]
    log.write_text("\n".join(lines) + "\n", encoding="utf-8")
    entry = journal.last_log_entry(Logged(memory))
    assert entry is not None
    journal.restore(Logged(memory), entry)
    log.write_text("\n".join(log.read_text(encoding="utf-8").split("\n")[1:]), encoding="utf-8")
    after = journal.last_log_entry(Logged(memory))
    assert after is not None
    assert after["before"] == "v1"


def test_a_numeric_undo_marker_of_an_older_version_still_cancels_its_line(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    marker = json.dumps({"action": "restore", "handle": "m", "undone": 1})
    lines = [_line("m", "v0"), _line("m", "v1"), marker]
    (tmp_path / journal.CURATION_LOG).write_text("\n".join(lines) + "\n", encoding="utf-8")
    entry = journal.last_log_entry(Logged(memory))
    assert entry is not None
    assert entry["before"] == "v0"


def test_the_group_members_come_from_the_tail_and_pair_with_their_markers_by_key(
    tmp_path, monkeypatch
):
    monkeypatch.setattr(journal, "LOG_TAIL_BYTES", 2500)
    log = tmp_path / journal.CURATION_LOG
    a, b = _line("a.md", "A", group="g1"), _line("b.md", "B", group="g1")
    log.write_text("\n".join([*[_line("other", "f")] * 30, a, b]) + "\n", encoding="utf-8")
    first, second = memory_command._restore_group_members(tmp_path, {"group": "g1"})
    marker = journal.undo_marker_line("a.md", {"key": first[0]})
    with log.open("a", encoding="utf-8") as out:
        out.write(marker + "\n".join([_line("other", "f")] * 40) + "\n")
    assert log.stat().st_size > 2500
    left = memory_command._restore_group_members(tmp_path, {"group": "g1"})
    assert [e["handle"] for _, e in left] == ["b.md"]
    assert second[0] == left[0][0]


def test_two_identical_log_lines_are_undone_one_at_a_time(tmp_path):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    same = _line("m", "same", t="2026-01-01T00:00:00Z")
    (tmp_path / journal.CURATION_LOG).write_text(same + "\n" + same + "\n", encoding="utf-8")
    first = journal.last_log_entry(Logged(memory))
    assert first is not None
    journal.restore(Logged(memory), first)
    second = journal.last_log_entry(Logged(memory))
    assert second is not None
    assert second["key"] != first["key"]
    journal.restore(Logged(memory), second)
    assert journal.last_log_entry(Logged(memory)) is None
