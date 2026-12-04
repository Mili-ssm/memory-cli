"""Moving a project's files between `.memory/` and its store folder: copy, compare, then delete (plan D6, D6b)."""

import os
import shutil
import stat
from pathlib import Path

import pytest
import yaml
from memory_cli.core import safe_io
from memory_cli.memories import project_links, project_move
from support.markers import posix_permissions


def put(root: Path, rel: str, text: str) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


@pytest.fixture
def sides(tmp_path):
    local, folder = tmp_path / "repo" / ".memory", tmp_path / "store" / "projects" / "p"
    local.mkdir(parents=True)
    folder.mkdir(parents=True)
    return local, folder


def tree(root: Path) -> dict[str, str]:
    return {
        p.relative_to(root).as_posix(): p.read_text(encoding="utf-8")
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


def test_into_store_moves_every_file_and_removes_the_local_folder(sides):
    local, folder = sides
    put(local, "a.md", "A")
    put(local, "syntheses/s.md", "S")
    put(local, "workspace.toml", "parents = true\n")
    put(local, ".curation-log", "log\n")
    report = project_move.into_store(local, folder)
    assert tree(folder) == {
        "a.md": "A",
        "syntheses/s.md": "S",
        "workspace.toml": "parents = true\n",
        ".curation-log": "log\n",
    }
    assert not local.exists()
    assert sorted(report.moved) == [".curation-log", "a.md", "syntheses/s.md", "workspace.toml"]
    assert not (report.skipped or report.renamed or report.left)


def test_a_file_equal_to_the_stores_is_skipped_and_removed_locally(sides):
    local, folder = sides
    put(local, "a.md", "same")
    put(folder, "a.md", "same")
    report = project_move.into_store(local, folder)
    assert report.skipped == ["a.md"] and report.moved == []
    assert not local.exists() and tree(folder) == {"a.md": "same"}


def test_a_differing_memory_is_stored_under_the_next_free_name(sides):
    local, folder = sides
    put(local, "a.md", "mine")
    put(folder, "a.md", "theirs")
    put(folder, "a-2.md", "another")
    report = project_move.into_store(local, folder)
    assert report.renamed == [("a.md", "a-3.md")]
    assert tree(folder) == {"a.md": "theirs", "a-2.md": "another", "a-3.md": "mine"}
    assert not local.exists()


def test_a_differing_non_memory_file_is_kept_in_the_store_and_left_behind(sides):
    local, folder = sides
    put(local, "syntheses/s.md", "mine")
    put(folder, "syntheses/s.md", "theirs")
    put(local, "workspace.toml", "parents = false\n")
    put(folder, "workspace.toml", "parents = true\n")
    put(local, ".curation-log", "mine\n")
    put(folder, ".curation-log", "theirs\n")
    put(local, "b.md", "b")
    report = project_move.into_store(local, folder)
    assert sorted(report.left) == [".curation-log", "syntheses/s.md", "workspace.toml"]
    assert tree(local) == {
        "syntheses/s.md": "mine",
        "workspace.toml": "parents = false\n",
        ".curation-log": "mine\n",
    }
    assert tree(folder)["syntheses/s.md"] == "theirs" and tree(folder)["b.md"] == "b"


def test_the_stores_link_wins_and_local_lifetimes_fill_a_gap(sides):
    local, folder = sides
    put(
        local,
        "mem-project.yaml",
        "lifetimes: {forget_after: 7}\nlink: {remotes: [evil.example/x/y]}\n",
    )
    put(folder, "mem-project.yaml", "link: {remotes: [github.com/o/r], aliases: []}\n")
    project_move.into_store(local, folder)
    doc = yaml.safe_load((folder / "mem-project.yaml").read_text(encoding="utf-8"))
    assert doc["link"]["remotes"] == ["github.com/o/r"]
    assert doc["lifetimes"] == {"forget_after": 7}
    assert not local.exists()


def test_the_stores_lifetimes_win_over_the_local_ones(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: {forget_after: 7}\n")
    put(folder, "mem-project.yaml", "lifetimes: {forget_after: 30}\nlink: {remotes: []}\n")
    project_move.into_store(local, folder)
    doc = yaml.safe_load((folder / "mem-project.yaml").read_text(encoding="utf-8"))
    assert doc["lifetimes"] == {"forget_after": 30}
    assert not local.exists()


def test_the_settings_merge_is_reported_with_kept_added_and_dropped_keys(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: {forget_after: 7}\nnotes: mine\n")
    put(folder, "mem-project.yaml", "lifetimes: {forget_after: 30}\nlink: {remotes: []}\n")
    (merge,) = project_move.into_store(local, folder).merged
    assert (merge.kept, merge.added) == (["lifetimes"], [])
    assert merge.dropped == {"lifetimes": ({"forget_after": 7}, {"forget_after": 30})}


def test_only_known_settings_keys_come_from_a_repository_and_the_rest_are_listed(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: {forget_after: 7}\nnotes: mine\nextra: 1\n")
    report = project_move.into_store(local, folder)
    doc = yaml.safe_load((folder / "mem-project.yaml").read_text(encoding="utf-8"))
    assert doc == {"lifetimes": {"forget_after": 7}}
    assert report.unknown_keys == {"mem-project.yaml": ["notes", "extra"]}


def test_an_unreadable_local_settings_file_stays_and_is_reported_as_left_behind(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: [unclosed\n")
    put(folder, "mem-project.yaml", "lifetimes: {forget_after: 30}\n")
    report = project_move.into_store(local, folder)
    assert report.left == ["mem-project.yaml"]
    assert (local / "mem-project.yaml").is_file()


def test_a_failure_part_way_loses_nothing_and_a_second_run_finishes(sides, monkeypatch):
    local, folder = sides
    for name in ("a.md", "b.md", "c.md"):
        put(local, name, name)
    real = shutil.copyfile
    seen = []

    def flaky(src, dst, **kwargs):
        seen.append(src)
        if len(seen) == 2:
            raise OSError(28, "No space left on device")
        return real(src, dst, **kwargs)

    monkeypatch.setattr(project_move.shutil, "copyfile", flaky)
    with pytest.raises(OSError, match="No space"):
        project_move.into_store(local, folder)
    # every file is in one place at least, and no temporary file stays in the store
    for name in ("a.md", "b.md", "c.md"):
        assert (local / name).is_file() or (folder / name).is_file()
    assert not [p for p in folder.rglob("*") if p.name.endswith(".tmp")]
    monkeypatch.undo()
    report = project_move.into_store(local, folder)
    assert tree(folder) == {"a.md": "a.md", "b.md": "b.md", "c.md": "c.md"}
    assert not local.exists() and not report.left


def test_a_file_copied_but_not_yet_removed_is_finished_by_the_next_run(sides, monkeypatch):
    local, folder = sides
    put(local, "a.md", "mine")
    put(folder, "a.md", "theirs")
    real_unlink = Path.unlink

    def deny(self, *args, **kwargs):
        if self.parent == local:
            raise OSError(13, "denied")
        return real_unlink(self, *args, **kwargs)

    monkeypatch.setattr(Path, "unlink", deny)
    with pytest.raises(OSError, match="denied"):
        project_move.into_store(local, folder)
    monkeypatch.undo()
    report = project_move.into_store(local, folder)
    assert tree(folder) == {"a.md": "theirs", "a-2.md": "mine"}  # not a third copy
    assert report.skipped == ["a.md"] and not local.exists()


@posix_permissions
def test_a_read_only_target_leaves_the_source_whole(sides):
    local, folder = sides
    put(local, "a.md", "A")
    folder.chmod(stat.S_IRUSR | stat.S_IXUSR)
    try:
        with pytest.raises(OSError):
            project_move.into_store(local, folder)
    finally:
        folder.chmod(stat.S_IRWXU)
    assert tree(local) == {"a.md": "A"}


def test_a_symlink_in_either_folder_stops_before_anything_moves(sides, tmp_path):
    local, folder = sides
    put(local, "a.md", "A")
    os.symlink(tmp_path, local / "link")
    with pytest.raises(safe_io.UnsafePathError):
        project_move.into_store(local, folder)
    assert tree(folder) == {} and (local / "a.md").is_file()
    (local / "link").unlink()
    os.symlink(tmp_path / "x", folder / "dangling.md")
    with pytest.raises(safe_io.UnsafePathError):
        project_move.back(folder, local)


def test_back_copies_and_keeps_the_store(sides):
    local, folder = sides
    put(folder, "a.md", "A")
    put(folder, "syntheses/s.md", "S")
    put(folder, "mem-project.yaml", "lifetimes: {forget_after: 9}\nlink: {remotes: [h.io/o/r]}\n")
    shutil.rmtree(local)
    report = project_move.back(folder, local)
    assert tree(local)["a.md"] == "A" and tree(local)["syntheses/s.md"] == "S"
    assert tree(folder)["a.md"] == "A"
    restored = yaml.safe_load((local / "mem-project.yaml").read_text(encoding="utf-8"))
    assert restored == {"lifetimes": {"forget_after": 9}}  # a repository's file carries no link
    assert sorted(report.moved) == ["a.md", "mem-project.yaml", "syntheses/s.md"]


def test_back_skips_equal_files_renames_memories_and_keeps_local_files(sides):
    local, folder = sides
    put(folder, "same.md", "x")
    put(local, "same.md", "x")
    put(folder, "a.md", "store")
    put(local, "a.md", "local")
    put(folder, "workspace.toml", "store\n")
    put(local, "workspace.toml", "local\n")
    report = project_move.back(folder, local)
    assert report.skipped == ["same.md"] and report.renamed == [("a.md", "a-2.md")]
    assert report.left == ["workspace.toml"]
    assert tree(local)["workspace.toml"] == "local\n" and tree(local)["a-2.md"] == "store"
    assert tree(folder)["a.md"] == "store" and tree(folder)["workspace.toml"] == "store\n"


def test_local_folder_is_the_project_dot_memory(tmp_path):
    assert project_move.local_folder(tmp_path) == tmp_path / ".memory"


def test_a_file_outside_the_known_names_is_ignored_in_both_directions(sides):
    local, folder = sides
    put(local, ".gitignore", "*\n")
    put(local, "syntheses/x.txt", "x")
    put(local, "a.md", "A")
    report = project_move.into_store(local, folder)
    assert sorted(report.ignored) == [".gitignore", "syntheses/x.txt"]
    assert tree(folder) == {"a.md": "A"} and (local / ".gitignore").is_file()
    put(folder, ".gitattributes", "* -text\n")
    report = project_move.back(folder, local)
    assert report.ignored == [".gitattributes"] and not (local / ".gitattributes").exists()


def test_an_oversized_local_settings_file_is_left_and_not_merged(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "notes: " + "x" * 5000 + "\n")
    report = project_move.into_store(local, folder)
    assert report.left == ["mem-project.yaml"] and not (folder / "mem-project.yaml").exists()


def test_preflight_refuses_settings_that_cannot_hold_the_link(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: {forget_after: " + "x" * 4000 + "}\n")
    link = project_links.Link("p", folder, ("h.io/o/r",), (), None)
    with pytest.raises(ValueError, match="4 KiB"):
        project_move.preflight(local, folder, link)
    assert tree(folder) == {}


def test_preflight_keeps_headroom_under_the_limit(sides):
    local, folder = sides
    link = project_links.Link("p", folder, ("h.io/o/r",), (), None)
    size = len(project_links.link_text({"lifetimes": {"forget_after": "x"}}, link)) - 1
    fits = project_move.MAX_BYTES - project_move.HEADROOM
    put(local, "mem-project.yaml", "lifetimes: {forget_after: " + "x" * (fits - size) + "}\n")
    project_move.preflight(local, folder, link)  # exactly at the line
    put(local, "mem-project.yaml", "lifetimes: {forget_after: " + "x" * (fits - size + 1) + "}\n")
    with pytest.raises(ValueError, match="room to grow"):
        project_move.preflight(local, folder, link)


def test_preflight_ignores_the_size_of_keys_that_will_be_dropped(sides):
    local, folder = sides
    put(local, "mem-project.yaml", "lifetimes: {forget_after: 7}\nnotes: " + "x" * 3900 + "\n")
    project_move.preflight(local, folder, project_links.Link("p", folder, ("h.io/o/r",), (), None))


def test_preflight_refuses_a_file_name_longer_than_200_bytes(sides):
    local, folder = sides
    put(local, "a" * 197 + ".md", "ok")
    link = project_links.Link("p", folder, (), (), None)
    project_move.preflight(local, folder, link)
    put(local, "syntheses/" + "b" * 198 + ".md", "long")
    with pytest.raises(ValueError, match="200 bytes"):
        project_move.preflight(local, folder, link)


@pytest.mark.parametrize("rel", ["big.md", ".curation-log", "syntheses/s.md", "workspace.toml"])
def test_a_file_over_a_mebibyte_is_left_behind_with_its_reason(sides, rel):
    local, folder = sides
    big = local / rel
    big.parent.mkdir(parents=True, exist_ok=True)
    with big.open("wb") as handle:
        handle.truncate(project_move.MAX_FILE_BYTES + 1)  # sparse
    put(local, "ok.md", "ok")
    report = project_move.into_store(local, folder)
    assert report.left == [rel] and "larger than 1024 KiB" in report.why[rel]
    assert big.is_file() and not (folder / rel).exists() and (folder / "ok.md").is_file()
