"""A memory file or curation log from a cloned repository is read within a size cap, never whole."""

import os

import pytest
from memory_cli.core import safe_io
from memory_cli.memories import journal, model, parse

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


def test_a_huge_memory_file_is_an_unparseable_record_and_is_never_read(tmp_path, no_whole_reads):
    folder = tmp_path / ".memory"
    folder.mkdir()
    sparse(folder / "big.md", 4 * 1024**3)  # sparse: no disk, and refused before any read
    (folder / "ok.md").write_text(GOOD, encoding="utf-8")
    found = {m.handle: m for m in parse.load_memories(folder, "project")}
    assert found["ok"].error is None
    assert "larger than 1024 KiB" in (found["big"].error or "")


def test_a_memory_file_just_over_the_cap_is_refused_and_one_at_the_cap_is_read(tmp_path):
    folder = tmp_path / ".memory"
    folder.mkdir()
    body = "x" * (model.MAX_FILE_BYTES - len(GOOD.encode()))
    (folder / "at.md").write_text(GOOD + body, encoding="utf-8")
    (folder / "over.md").write_text(GOOD + body + "x", encoding="utf-8")
    found = {m.handle: m for m in parse.load_memories(folder, "project")}
    assert found["at"].error is None
    assert found["over"].error is not None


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


def test_a_huge_curation_log_is_not_read_so_there_is_nothing_to_undo(tmp_path, no_whole_reads):
    memory = tmp_path / "m.md"
    memory.write_text(GOOD, encoding="utf-8")
    sparse(tmp_path / journal.CURATION_LOG, 4 * 1024**3)
    assert journal.last_log_entry(Logged(memory)) is None
