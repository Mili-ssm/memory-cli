import datetime
import os

import pytest
from memory_cli.memories import lifetimes, model
from support.markers import posix_fifo

TODAY = datetime.date(2026, 12, 3)


def test_builtin_table_and_keys():
    assert (*model.KINDS, "unconfirmed", "lapsed", "forget_after") == lifetimes.KEYS
    assert set(lifetimes.BUILTIN) == set(lifetimes.KEYS)
    assert lifetimes.BUILTIN["finding"] == 90
    assert lifetimes.BUILTIN["state"] == 30
    assert (
        lifetimes.BUILTIN["unconfirmed"],
        lifetimes.BUILTIN["lapsed"],
        lifetimes.BUILTIN["forget_after"],
    ) == (30, 60, 60)
    assert [k for k in model.KINDS if lifetimes.BUILTIN[k] is None] == [
        k for k in model.KINDS if k not in {"finding", "state"}
    ]
    assert model.UNCONFIRMED_DAYS == 30
    assert lifetimes.LAPSED_DAYS == 60


def test_parse_accepts_numbers_and_none():
    got, problems = lifetimes.parse(
        "lifetimes: {finding: 30, lesson: none, forget_after: none}", "f"
    )
    assert got == {"finding": 30, "lesson": None, "forget_after": None}
    assert problems == []


@pytest.mark.parametrize(
    "entry",
    [
        "finding: 0",
        "finding: -3",
        "finding: 40000",
        "finding: [1]",
        "finding: {a: 1}",
        "colour: 3",
        "unconfirmed: none",
        "lapsed: none",
        "finding: yes",
        "finding: 1.5",
        'finding: "30"',
        "finding:",
    ],
)
def test_parse_skips_and_reports_a_bad_entry(entry):
    got, problems = lifetimes.parse(f"lifetimes:\n  {entry}\n  state: 7\n", "mem-project.yaml")
    assert got == {"state": 7}
    assert len(problems) == 1
    assert "mem-project.yaml" in problems[0]
    assert entry.split(":")[0] in problems[0]


@pytest.mark.parametrize(
    "text", ["- a\n- b\n", "lifetimes: [1]\n", "a: [unclosed\n", "lifetimes: 3\n"]
)
def test_parse_skips_a_bad_document(text):
    got, problems = lifetimes.parse(text, "x.yaml")
    assert got == {}
    assert len(problems) == 1
    assert "x.yaml" in problems[0]


@pytest.mark.parametrize("text", ["", "format: 1\n", "format: 1\nother: [1]\n"])
def test_parse_ignores_other_top_level_keys(text):
    assert lifetimes.parse(text, "x.yaml") == ({}, [])


def test_parse_alias_bomb_is_bounded():
    text = "a: &a [x, x]\nb: &b [*a, *a]\nc: &c [*b, *b]\nlifetimes:\n  finding: *c\n"
    got, problems = lifetimes.parse(text, "x.yaml")
    assert got == {}
    assert len(problems) == 1


def test_merged_takes_each_key_from_the_highest_layer():
    result = lifetimes.merged([
        ("project", "lifetimes: {finding: 5}"),
        ("store", "lifetimes: {finding: 7, state: 9}"),
        ("user", None),
    ])
    assert result.of("finding") == 5
    assert result.of("state") == 9
    assert result.of("lesson") is None
    assert result.of("lapsed") == 60
    assert result.sources["finding"] == "project"
    assert result.sources["state"] == "store"
    assert result.sources["lapsed"] == "built-in"
    assert result.problems == ()


def test_merged_none_overrides_a_lower_number_and_falls_through_on_a_bad_entry():
    result = lifetimes.merged([
        ("top", "lifetimes: {finding: none, state: yes}"),
        ("low", "lifetimes: {state: 12}"),
    ])
    assert result.of("finding") is None
    assert result.sources["finding"] == "top"
    assert result.of("state") == 12
    assert result.sources["state"] == "low"
    assert len(result.problems) == 1


def test_end_adds_days_and_none_has_no_date():
    result = lifetimes.Lifetimes.builtin()
    assert result.end("finding", TODAY) == TODAY + datetime.timedelta(days=90)
    assert result.end("lesson", TODAY) is None
    assert result.problems == ()


def test_forget_after_below_lapsed_is_a_problem():
    result = lifetimes.merged([("u", "lifetimes: {forget_after: 10}")])
    assert result.of("forget_after") == 10
    assert len(result.problems) == 1
    assert "forget_after" in result.problems[0]
    assert not lifetimes.merged([("u", "lifetimes: {forget_after: none}")]).problems


def test_settings_paths_order_and_scope(tmp_path):
    env = {"XDG_CONFIG_HOME": str(tmp_path / "cfg")}
    store, project = tmp_path / "store", tmp_path / "proj"

    paths = [p for _, p in lifetimes.settings_paths(env, store, project / ".memory", "project")]
    assert paths == [
        project / ".memory" / "mem-project.yaml",
        tmp_path / "cfg" / "agent-memory" / "settings.yaml",
        store / "mem-store.yaml",
    ]
    glob = [p for _, p in lifetimes.settings_paths(env, store, project / ".memory", "global")]
    assert glob == paths[1:]
    assert lifetimes.settings_paths({}, None, None, "project") == []


def test_load_reads_files_and_reports_unreadable_and_oversized(tmp_path):
    env = {"XDG_CONFIG_HOME": str(tmp_path / "cfg")}
    store, project = tmp_path / "store", tmp_path / "proj"
    store.mkdir()
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes:\n  lesson: 20\n")
    (project / ".memory").mkdir(parents=True)
    (project / ".memory" / "mem-project.yaml").write_text(
        "lifetimes: {finding: 3}\n" + "#" * 70_000
    )
    result = lifetimes.load(env, store, project / ".memory", "project")
    assert result.of("lesson") == 20
    assert result.of("finding") == 90
    assert len(result.problems) == 1
    assert "mem-project.yaml" in result.problems[0]
    assert lifetimes.load(env, store, project / ".memory", "global").problems == ()
    assert lifetimes.load({}, None, None, "global") == lifetimes.Lifetimes.builtin()


def test_load_an_unreadable_file_is_a_problem(tmp_path):
    store = tmp_path / "store"
    (store / "mem-store.yaml").mkdir(parents=True)
    result = lifetimes.load({}, store, None, "global")
    assert len(result.problems) == 1
    assert result.of("finding") == 90


def test_a_settings_path_that_is_a_directory_is_a_problem(tmp_path):
    store = tmp_path / "store"
    (store / "mem-store.yaml").mkdir(parents=True)
    folder = tmp_path / "project" / ".memory" / "mem-project.yaml"
    folder.mkdir(parents=True)

    result = lifetimes.load({}, store, tmp_path / "project" / ".memory", "project")

    assert result.days == dict(lifetimes.BUILTIN)
    assert len(result.problems) == 2


@posix_fifo
def test_a_settings_path_that_is_a_fifo_is_a_problem_and_is_never_opened(tmp_path):
    store = tmp_path / "store"
    (store / "mem-store.yaml").mkdir(parents=True)
    fifo = tmp_path / "project" / ".memory" / "mem-project.yaml"
    fifo.parent.mkdir(parents=True)
    os.mkfifo(fifo)

    result = lifetimes.load({}, store, tmp_path / "project" / ".memory", "project")

    assert result.days == dict(lifetimes.BUILTIN)
    assert sum("not a regular file" in problem for problem in result.problems) == 2


def test_a_settings_path_that_is_a_symlink_to_a_regular_file_is_a_problem_and_is_not_read(tmp_path):
    real = tmp_path / "real.yaml"
    real.write_text("lifetimes: {finding: 3}\n", encoding="utf-8")
    link = tmp_path / "project" / ".memory" / "mem-project.yaml"
    link.parent.mkdir(parents=True)
    link.symlink_to(real)

    result = lifetimes.load({}, None, tmp_path / "project" / ".memory", "project")

    assert result.of("finding") == 90
    assert any("not a regular file" in problem for problem in result.problems)
