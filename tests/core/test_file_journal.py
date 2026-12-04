import json
from pathlib import Path

import pytest
from memory_cli.core import safe_io
from memory_cli.core.file_journal import SPLIT_VERSION, DivergedError, FileJournal


def test_create_delete_empty_and_retry(tmp_path: Path, monkeypatch):
    journal = FileJournal(tmp_path, ".split-recovery")
    new, deleted, empty = (tmp_path / name for name in ("new", "deleted", "empty"))
    deleted.write_bytes(b"old")
    empty.write_bytes(b"")
    with journal.locked():
        journal.publish({new: (None, b""), deleted: (b"old", None), empty: (b"", b"changed")})
        assert (
            json.loads((tmp_path / ".split-recovery/journal.json").read_text())["version"]
            == SPLIT_VERSION
        )
        new.write_bytes(b"")
        deleted.unlink()
        empty.write_bytes(b"changed")
        replace = safe_io.replace_file
        calls = 0

        def interrupt(path, data):
            nonlocal calls
            calls += 1
            if calls == 2:
                raise OSError("interrupted")
            replace(path, data)

        monkeypatch.setattr(safe_io, "replace_file", interrupt)
        with pytest.raises(OSError, match="interrupted"):
            journal.rollback()
        monkeypatch.setattr(safe_io, "replace_file", replace)
        journal.rollback()
        journal.rollback()
        assert not new.exists()
        assert deleted.read_bytes() == b"old"
        assert empty.read_bytes() == b""
        journal.clear()
        assert not journal.pending()


def test_divergence_preflight_and_expected_original(tmp_path: Path):
    a, b = tmp_path / "a", tmp_path / "b"
    a.write_bytes(b"old")
    b.write_bytes(b"")
    journal = FileJournal(tmp_path, ".split-recovery")
    with journal.locked():
        with pytest.raises(ValueError):
            journal.publish({a: (b"wrong", b"new")})
        assert not journal.pending()
        journal.publish({a: (b"old", b"new"), b: (b"", None)})
        a.write_bytes(b"new")
        b.write_bytes(b"edited")
        with pytest.raises(DivergedError):
            journal.rollback()
        assert a.read_bytes() == b"new"


def test_rejects_unsafe_paths(tmp_path: Path):
    journal = FileJournal(tmp_path, ".split-recovery")
    with journal.locked():
        for path in (tmp_path, tmp_path / ".." / "escape", tmp_path / ".split-recovery" / "x"):
            with pytest.raises(ValueError):
                journal.publish({path: (None, b"x")})
        (tmp_path / "link").symlink_to(tmp_path / "elsewhere")
        with pytest.raises(OSError):
            journal.publish({tmp_path / "link" / "x": (None, b"x")})


def test_reads_existing_version_one_journal(tmp_path: Path):
    target = tmp_path / "note"
    target.write_bytes(b"new")
    folder = tmp_path / ".import-recovery"
    folder.mkdir()
    (folder / "journal.json").write_text(
        '{"version": 1, "entries": [{"path": "note", "original": "b2xk", '
        '"after": "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437"}]}'
    )
    journal = FileJournal(tmp_path, ".import-recovery", version=1)
    with journal.locked():
        journal.rollback()
    assert target.read_bytes() == b"old"


@pytest.mark.parametrize("malformation", ["missing_original", "duplicate_path"])
def test_rejects_malformed_v2_before_restoring(tmp_path: Path, malformation: str):
    target = tmp_path / "note"
    target.write_bytes(b"new")
    journal = FileJournal(tmp_path, ".split-recovery")
    with journal.locked():
        journal.publish({target: (b"new", b"new")})
        data = json.loads(journal.journal.read_text())
        row = data["entries"][0]
        row["original"] = "b2xk"
        if malformation == "missing_original":
            data["entries"].append({"path": "note2", "after": None})
        else:
            data["entries"].append({**row, "path": "./note", "original": None})
        journal.journal.write_text(json.dumps(data))
        with pytest.raises(ValueError):
            journal.rollback()
        assert target.read_bytes() == b"new"
        assert journal.pending()


def tree(root: Path) -> dict[str, bytes | None]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes() if p.is_file() else None
        for p in sorted(root.rglob("*"))
    }


def entry_text(original: str = "b2xk", after: str = "") -> str:
    row = {"path": "note", "original": original, "after": after or GOOD_DIGEST}
    return json.dumps({"version": 2, "entries": [row]})


GOOD_DIGEST = "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437"
INVALID_JOURNALS = {
    "json_list": ("[]", ValueError, "invalid file recovery journal"),
    "wrong_version": ('{"version": 1, "entries": []}', ValueError, "invalid file recovery journal"),
    "entries_not_list": (
        '{"version": 2, "entries": {}}',
        ValueError,
        "invalid file recovery journal",
    ),
    "entry_without_path": (
        '{"version": 2, "entries": [{}]}',
        TypeError,
        "invalid file recovery entry",
    ),
    "entry_not_dict": (
        '{"version": 2, "entries": ["note"]}',
        TypeError,
        "invalid file recovery entry",
    ),
    "after_63_hex": (
        entry_text(after=GOOD_DIGEST[:63]),
        ValueError,
        "invalid file recovery digest",
    ),
    "after_missing": (
        '{"version": 2, "entries": [{"path": "note", "original": "b2xk"}]}',
        ValueError,
        "invalid file recovery digest",
    ),
}


@pytest.mark.parametrize("name", INVALID_JOURNALS)
def test_rollback_rejects_an_invalid_journal_and_leaves_the_tree(tmp_path: Path, name: str):
    text, error, message = INVALID_JOURNALS[name]
    (tmp_path / "note").write_bytes(b"new")
    folder = tmp_path / ".split-recovery"
    folder.mkdir()
    (folder / "journal.json").write_text(text)
    before = tree(tmp_path)
    with pytest.raises(error, match=message):
        FileJournal(tmp_path, ".split-recovery").rollback()
    assert tree(tmp_path) == before


def test_rollback_rejects_an_original_that_is_not_base64(tmp_path: Path):
    (tmp_path / "note").write_bytes(b"new")
    folder = tmp_path / ".split-recovery"
    folder.mkdir()
    (folder / "journal.json").write_text(entry_text(original="!!"))
    before = tree(tmp_path)
    with pytest.raises(ValueError, match=r"base64|padding|alphabet"):
        FileJournal(tmp_path, ".split-recovery").rollback()
    assert tree(tmp_path) == before


def test_rollback_rejects_a_version_one_entry_without_a_digest(tmp_path: Path):
    (tmp_path / "note").write_bytes(b"new")
    folder = tmp_path / ".import-recovery"
    folder.mkdir()
    (folder / "journal.json").write_text(
        '{"version": 1, "entries": [{"path": "note", "original": "b2xk", "after": null}]}'
    )
    before = tree(tmp_path)
    with pytest.raises(ValueError, match="invalid import recovery digest"):
        FileJournal(tmp_path, ".import-recovery", version=1).rollback()
    assert tree(tmp_path) == before


ABSOLUTE = Path("/tmp").resolve()  # `/tmp` alone has no drive, so it is not absolute on Windows


@pytest.mark.parametrize(
    ("root", "directory", "version", "message"),
    [
        (Path("relative"), ".split-recovery", 2, "absolute and contained"),
        (ABSOLUTE / "a" / ".." / "b", ".split-recovery", 2, "absolute and contained"),
        (ABSOLUTE, "a/b", 2, "invalid journal directory"),
        (ABSOLUTE, "", 2, "invalid journal directory"),
        (ABSOLUTE, "..", 2, "invalid journal directory"),
        (ABSOLUTE, ".split-recovery", 3, "invalid journal version"),
    ],
)
def test_constructor_rejects_invalid_arguments(root, directory, version, message):
    with pytest.raises(ValueError, match=message):
        FileJournal(root, directory, version)
