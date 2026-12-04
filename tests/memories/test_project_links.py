"""Project links: normalized remotes, slugs, the `link:` mapping in `mem-project.yaml`, remote patterns."""

from __future__ import annotations

import datetime

import pytest
import yaml
from memory_cli.memories import project_links as pl
from memory_cli.memories.project_file import MAX_BYTES
from support.markers import posix_permissions
from support.privileges import running_as_root


@pytest.mark.parametrize(
    ("url", "expected"),
    [
        ("git@github.com:Owner/Repo.git", "github.com/owner/repo"),
        ("https://user:token@github.com/Owner/Repo.git", "github.com/owner/repo"),
        ("ssh://git@github.com:22/Owner/Repo", "github.com/owner/repo"),
        ("HTTPS://GitHub.com/O/R/", "github.com/o/r"),
        ("https://github.com:8443/O/R", "github.com/o/r"),
        ("/home/me/repo", None),
        ("file:///x", None),
        ("", None),
        ("https://github.com", None),
        ("github.com", None),
        ("alice:s3cret@github.com:o/r", None),
        ("https://user:tok/en@github.com/o/r", None),
        ("https://a@b@github.com/O/R", "github.com/o/r"),
        ("file:/home/me/repo", None),
        ("mailto:x@y.com", None),
        ("rel:path", None),
        ("localhost:o/r", "localhost/o/r"),
        ("https://github.com/o/r.GIT", "github.com/o/r"),
        ("https://github.com/o/%72", None),
        ("https://github.com/o/../r", None),
        ("https://github.com/o//r", None),
        ("https://[::1]/o/r", None),
        ("https://github.com/o/r s", None),
        ("git@github.com:o/r?x", None),
    ],
)
def test_normalize_remote(url, expected):
    assert pl.normalize_remote(url) == expected


@pytest.mark.parametrize(
    "url", ["https://user:s3cr3t@github.com/O/R.git", "https://s3cr3t@github.com/O/R"]
)
def test_normalize_remote_never_keeps_a_credential(url):
    assert "s3cr3t" not in (pl.normalize_remote(url) or "")


@pytest.mark.parametrize(
    ("remote", "folder", "expected"),
    [
        ("github.com/mili-ssm/agent-skills", "x", "mili-ssm-agent-skills"),
        (None, "My Project", "myproject"),
        (None, "a_b!c-d", "abc-d"),
        (None, "", "project"),
        (None, "!!!", "project"),
        ("github.com/" + "o" * 40 + "/" + "r" * 40, "x", ("o" * 40 + "-" + "r" * 19)),
        ("github.com/o/" + "r" * 58 + "-x", "x", "o-" + "r" * 58),
    ],
)
def test_slug_from(remote, folder, expected):
    assert pl.slug_from(remote, folder) == expected


def _put(store, slug, doc):
    folder = store / pl.PROJECTS_DIR / slug
    folder.mkdir(parents=True)
    (folder / "mem-project.yaml").write_text(
        doc if isinstance(doc, str) else yaml.safe_dump(doc), encoding="utf-8"
    )
    return folder


def test_read_links(tmp_path):
    _put(
        tmp_path,
        "b-two",
        {"link": {"remotes": ["github.com/b/two"], "aliases": ["Two"], "name": "Second"}},
    )
    _put(
        tmp_path,
        "a-one",
        {"link": {"remotes": ["github.com/a/one"], "unlinked": datetime.date(2026, 12, 1)}},
    )
    _put(tmp_path, "no-key", {"lifetimes": {"finding": 10}})
    _put(tmp_path, "broken", "link: [unclosed\n")
    _put(tmp_path, "big", "# " + "x" * MAX_BYTES + "\nlink: {remotes: [github.com/c/d]}\n")
    links, problems = pl.read_links(tmp_path)
    assert [link.slug for link in links] == ["a-one", "b-two"]
    assert links[0].unlinked == datetime.date(2026, 12, 1)
    assert links[0].aliases == ()
    assert links[0].name is None
    assert links[1].remotes == ("github.com/b/two",)
    assert links[1].aliases == ("Two",)
    assert links[1].name == "Second"
    assert links[1].folder == tmp_path / "projects" / "b-two"
    assert len(problems) == 2
    assert any("broken" in p for p in problems)
    assert any("big" in p and "larger" in p for p in problems)


def test_read_links_without_projects_dir(tmp_path):
    assert pl.read_links(tmp_path) == ([], [])


@pytest.mark.parametrize(
    ("value", "expected", "problem"),
    [
        ('"2026-12-01"', datetime.date(2026, 12, 1), False),
        ("2026-12-01", datetime.date(2026, 12, 1), False),
        ("2026-12-01T10:00:00", datetime.date(2026, 12, 1), False),
        ("yesterday", datetime.date.min, True),
        ("true", datetime.date.min, True),
        ("[1]", datetime.date.min, True),
        ('"2026-13-01"', datetime.date.min, True),
    ],
)
def test_unlinked_values(tmp_path, value, expected, problem):
    _put(tmp_path, "p", f"link:\n  remotes: [github.com/o/r]\n  unlinked: {value}\n")
    links, problems = pl.read_links(tmp_path)
    assert [link.unlinked for link in links] == [expected]
    assert bool(problems) is problem


@pytest.mark.skipif(running_as_root(), reason="root ignores permissions")
@posix_permissions
def test_read_links_reports_an_unlistable_projects_dir(tmp_path):
    (tmp_path / "projects").mkdir()
    (tmp_path / "projects").chmod(0)
    try:
        links, problems = pl.read_links(tmp_path)
    finally:
        (tmp_path / "projects").chmod(0o700)
    assert links == []
    assert len(problems) == 1
    assert str(tmp_path / "projects") in problems[0]


@pytest.mark.skipif(running_as_root(), reason="root ignores permissions")
@posix_permissions
def test_read_links_reports_an_unreadable_entry_folder(tmp_path):
    folder = _put(tmp_path, "locked", {"link": {"remotes": ["github.com/o/r"]}})
    _put(tmp_path, "fine", {"link": {"remotes": ["github.com/o/s"]}})
    folder.chmod(0)
    try:
        links, problems = pl.read_links(tmp_path)
    finally:
        folder.chmod(0o700)
    assert [link.slug for link in links] == ["fine"]
    assert len(problems) == 1
    assert str(folder) in problems[0]


def test_find_by_remote_first_slug_wins_and_returns_unlinked(tmp_path):
    for slug in ("b", "a"):
        _put(tmp_path, slug, {"link": {"remotes": ["github.com/o/r"], "unlinked": "2026-12-01"}})
    links, _ = pl.read_links(tmp_path)
    found = pl.find_by_remote(links, "github.com/o/r")
    assert found is not None
    assert found.slug == "a"
    assert pl.find_by_remote(links, "github.com/o/other") is None


def test_find_by_name_slug_then_alias_case_insensitive(tmp_path):
    _put(tmp_path, "alpha", {"link": {"remotes": [], "aliases": ["Beta"]}})
    _put(tmp_path, "beta", {"link": {"remotes": []}})
    links, _ = pl.read_links(tmp_path)
    by_slug = pl.find_by_name(links, "BETA")
    assert by_slug is not None
    assert by_slug.slug == "beta"
    by_alias = pl.find_by_name(links, "beta ")
    assert by_alias is not None
    assert pl.find_by_name(links, "nothing") is None
    only_alias = pl.find_by_name([links[0]], "beta")
    assert only_alias is not None
    assert only_alias.slug == "alpha"


def test_write_link_keeps_the_rest(tmp_path):
    folder = _put(tmp_path, "p", {"lifetimes": {"finding": 10}, "other": {"k": [1, 2]}})
    link = pl.Link("p", folder, ("github.com/o/r",), ("P",), "Project", datetime.date(2026, 12, 2))
    pl.write_link(folder, link)
    doc = yaml.safe_load((folder / "mem-project.yaml").read_text(encoding="utf-8"))
    assert doc["lifetimes"] == {"finding": 10}
    assert doc["other"] == {"k": [1, 2]}
    links, problems = pl.read_links(tmp_path)
    assert problems == []
    assert links == [link]


def test_write_link_never_writes_past_the_limit(tmp_path):
    folder = tmp_path / "p"
    folder.mkdir()
    link = pl.Link("p", folder, ("github.com/o/r",), (), None)
    base = len(pl.link_text({"lifetimes": {"forget_after": "x"}}, link)) - 1
    pad = "x" * (MAX_BYTES - base)
    path = folder / "mem-project.yaml"
    path.write_text(
        yaml.safe_dump({"lifetimes": {"forget_after": pad}, "link": {}}), encoding="utf-8"
    )
    pl.write_link(folder, link)  # exactly at the limit is written
    assert len(path.read_bytes()) == MAX_BYTES
    before = path.read_bytes()
    with pytest.raises(ValueError, match="nothing was written"):
        pl.write_link(
            folder, pl.Link("p", folder, link.remotes, (), None, datetime.date(2026, 1, 1))
        )
    assert path.read_bytes() == before


def test_write_link_creates_the_file(tmp_path):
    folder = tmp_path / "new"
    folder.mkdir()
    pl.write_link(folder, pl.Link("new", folder, ("github.com/o/r",), (), None))
    doc = yaml.safe_load((folder / "mem-project.yaml").read_text(encoding="utf-8"))
    assert doc == {"link": {"remotes": ["github.com/o/r"], "aliases": []}}


@pytest.mark.parametrize(
    ("remote", "patterns", "expected"),
    [
        ("github.com/mili-ssm/x", ["github.com/mili-ssm/*"], True),
        ("GitHub.com/Mili-SSM/x", ["github.com/mili-ssm/*"], True),
        ("github.com/other/x", ["github.com/mili-ssm/*"], False),
        ("github.com/mili-ssm/x", ["", "# comment", "github.com/mili-ssm/*"], True),
        ("github.com/mili-ssm/x", ["", "# github.com/mili-ssm/*"], False),
        (
            "github.com/mili-ssm/secret",
            ["github.com/mili-ssm/*", "!github.com/mili-ssm/secret"],
            False,
        ),
        ("github.com/mili-ssm/x", ["!github.com/mili-ssm/secret"], False),
        ("github.com/mili-ssm/x", [], False),
        ("github.com/o/r", ["github.com/*", "! github.com/o/r"], False),
        ("#x", ["#*"], False),
        ("", [""], False),
    ],
)
def test_matches_pattern(remote, patterns, expected):
    assert pl.matches_pattern(remote, patterns) is expected
