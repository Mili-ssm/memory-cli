"""Written dates, standing, capture and corroboration read the lifetimes; with no settings every date is as before."""

import dataclasses
import datetime
from pathlib import Path

import pytest
from memory_cli.capture import prompt as capture
from memory_cli.corroborate import decide
from memory_cli.memories import lifetimes, records

TODAY = datetime.date(2026, 12, 3)


def days(n: int) -> datetime.date:
    return TODAY + datetime.timedelta(days=n)


def table(**given: object) -> lifetimes.Lifetimes:
    text = "lifetimes: {" + ", ".join(f"{k}: {v}" for k, v in given.items()) + "}"
    return lifetimes.merged([("t", text)])


def write(folder: Path, kind: str, lt: lifetimes.Lifetimes | None = None, **extra):
    options = {"lifetimes": lt} if lt is not None else {}
    sources = ["session a"] if kind in {"finding", "document"} else []
    return records.write_memory(
        folder,
        "project",
        kind=kind,
        claim=f"A {kind} claim.",
        body="b",
        today=TODAY,
        sources=sources,
        **options,
        **extra,
    )


@pytest.mark.parametrize(
    ("kind", "expected"),
    [("finding", 90), ("state", 30), ("lesson", None), ("pitfall", None)],
)
def test_without_settings_every_date_is_the_old_default(tmp_path, kind, expected):
    got = write(tmp_path / ".memory", kind).valid_until
    assert got == (None if expected is None else days(expected))


@pytest.mark.parametrize(
    ("kind", "given", "expected"),
    [
        ("finding", {"finding": 30}, days(30)),
        ("lesson", {"lesson": 365}, days(365)),
        ("finding", {"finding": "none"}, None),
        ("state", {"finding": 5}, days(30)),
    ],
)
def test_a_new_memory_ends_after_the_lifetime_of_its_kind(tmp_path, kind, given, expected):
    assert write(tmp_path / ".memory", kind, table(**given)).valid_until == expected


def test_an_explicit_date_wins_over_the_lifetime(tmp_path):
    got = write(tmp_path / ".memory", "finding", table(finding=30), valid_until=days(4))
    assert got.valid_until == days(4)


def test_the_project_file_overrides_the_store_for_a_project_memory_only(tmp_path):
    project, store = tmp_path / "proj", tmp_path / "store"
    (project / ".memory").mkdir(parents=True)
    store.mkdir()
    (project / ".memory" / "mem-project.yaml").write_text("lifetimes: {lesson: 10}\n")
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {lesson: 200}\n")
    env = {"XDG_CONFIG_HOME": str(tmp_path / "none")}
    for scope, days_expected in (("project", 10), ("global", 200)):
        lt = lifetimes.load(env, store, project / ".memory", scope)
        got = records.write_memory(
            tmp_path / scope,
            scope,
            kind="lesson",
            claim="Lessons last.",
            body="b",
            today=TODAY,
            lifetimes=lt,
        )
        assert got.valid_until == days(days_expected)


def test_an_unconfirmed_transcript_memory_ends_after_the_unconfirmed_lifetime(tmp_path):
    folder = tmp_path / ".memory"
    got = write(folder, "lesson", table(unconfirmed=7), origin="transcript", weight="medium")
    assert records.standing(got) == "unconfirmed"
    assert got.valid_until == days(7)
    assert write(folder, "state", origin="transcript").valid_until == days(30)


def test_an_established_transcript_memory_has_no_date_whatever_the_settings(tmp_path):
    kind_days = table(unconfirmed=7, lesson=50)
    got = write(tmp_path / ".memory", "lesson", kind_days, origin="transcript")
    confirmed = dataclasses.replace(got, owner_confirmed=TODAY)
    assert records.standing_changes(got, confirmed, TODAY, kind_days)["valid_until"] is None


def test_standing_changes_defaults_to_thirty_days(tmp_path):
    got = write(tmp_path / ".memory", "lesson", origin="transcript")
    assert records.standing_changes(None, got, TODAY)["valid_until"] == days(30)


def test_a_new_sighting_renews_by_the_unconfirmed_lifetime(tmp_path):
    first = write(tmp_path / ".memory", "lesson", origin="transcript")
    later = TODAY + datetime.timedelta(days=3)
    seen, _ = records.add_sighting(first, "session b", later, lifetimes=table(unconfirmed=7))
    assert seen.valid_until == later + datetime.timedelta(days=7)


def lapsed_record(folder: Path, claim: str, ended_days_ago: int):
    m = records.write_memory(
        folder,
        "project",
        kind="lesson",
        claim=claim,
        body="b",
        today=TODAY,
        origin="transcript",
        sources=["session a"],
    )
    return records.update(m, TODAY, valid_until=days(-ended_days_ago))


@pytest.mark.parametrize(
    ("lapsed", "ago", "readable"),
    [(None, 60, True), (None, 61, False), (10, 10, True), (10, 11, False), (90, 80, True)],
)
def test_corroboration_reads_a_lapsed_record_for_the_lapsed_lifetime(
    tmp_path, lapsed, ago, readable
):
    folder = tmp_path / ".memory"
    lapsed_record(folder, "a lapsed claim", ago)
    lt = None if lapsed is None else table(lapsed=lapsed)
    got = decide.collect([tmp_path], None, TODAY, lt)
    assert bool(got) is readable


@pytest.mark.parametrize(
    ("lapsed", "ago", "listed"),
    [(None, 60, True), (None, 61, False), (10, 11, False), (90, 80, True)],
)
def test_capture_lists_a_lapsed_record_for_the_lapsed_lifetime(tmp_path, lapsed, ago, listed):
    m = lapsed_record(tmp_path / ".memory", "a lapsed claim", ago)
    lt = lifetimes.Lifetimes.builtin() if lapsed is None else table(lapsed=lapsed)
    assert capture._lapsed(m, TODAY, lt) is listed
