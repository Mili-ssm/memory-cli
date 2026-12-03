"""Project links: normalized remotes, slugs, the `link:` mapping in `mem-project.yaml`, remote patterns."""

from __future__ import annotations

import datetime

import pytest
import yaml
from memory_cli.memories import project_links as pl
from memory_cli.memories.lifetimes import MAX_BYTES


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
    ],
)
def test_matches_pattern(remote, patterns, expected):
    assert pl.matches_pattern(remote, patterns) is expected
