"""`mem observe`/`confirm` renew the end date by the settings; a manual mark protects it and the command says so."""

import datetime
import subprocess

import pytest
from memory_cli import mem
from memory_cli.memories import records

TODAY = datetime.date.today()


def days(n):
    return TODAY + datetime.timedelta(days=n)


@pytest.fixture
def world(tmp_path, monkeypatch):
    project = tmp_path / "proj"
    project.mkdir()
    subprocess.run(["git", "-C", str(project), "init", "-q"], check=True)
    store = tmp_path / "store"
    store.mkdir()
    (store / "mem-store.yaml").write_text("format: 1\n")
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    monkeypatch.setenv("MEM_STORE", str(store))
    monkeypatch.chdir(project)
    return project / ".memory", store


def seed(folder, written=-80, kind="finding", **extra):
    extra.setdefault("sources", ["session a"] if kind in {"finding", "document"} else [])
    return records.write_memory(
        folder, "project", kind=kind, claim="A claim.", body="", today=days(written), **extra
    )


def load(folder):
    (m,) = records.load_memories(folder, "project")
    return m


@pytest.mark.parametrize("command", ["observe", "confirm"])
def test_observing_a_finding_written_80_days_ago_renews_it(world, command):
    folder, _ = world
    seed(folder)
    assert load(folder).valid_until == days(10)
    assert mem.main([command, "m:a-claim"]) == 0
    assert load(folder).valid_until == days(90)


def test_the_store_lifetime_gives_a_lesson_without_a_date_one(world):
    folder, store = world
    seed(folder, kind="lesson")
    assert mem.main(["observe", "m:a-claim"]) == 0
    assert load(folder).valid_until is None
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {lesson: 365}\n")
    assert mem.main(["observe", "m:a-claim"]) == 0
    assert load(folder).valid_until == days(365)


def test_until_given_on_the_same_command_wins_over_renewal(world):
    folder, _ = world
    seed(folder)
    assert mem.main(["confirm", "m:a-claim", "--until", "2027-01-01"]) == 0
    m = load(folder)
    assert m.valid_until == datetime.date(2027, 1, 1) and m.valid_until_set == "manual"


@pytest.mark.parametrize("command", ["observe", "confirm"])
def test_a_manual_expired_record_stays_and_the_command_says_why(world, command, capsys):
    folder, _ = world
    seed(folder, valid_until=days(-5), valid_until_set="manual")
    capsys.readouterr()
    assert mem.main([command, "m:a-claim"]) == 0
    out = capsys.readouterr().out
    assert load(folder).valid_until == days(-5)
    assert "manual" in out and "--for" in out and "--until" in out


def test_a_manual_record_still_live_gets_no_such_line(world, capsys):
    folder, _ = world
    seed(folder, valid_until=days(5), valid_until_set="manual")
    capsys.readouterr()
    assert mem.main(["observe", "m:a-claim"]) == 0
    assert "--until" not in capsys.readouterr().out


def test_for_default_on_an_established_transcript_record_gives_no_date(world):
    folder, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {lesson: 365}\n")
    seed(
        folder,
        kind="lesson",
        origin="transcript",
        weight="medium",
        sources=["session a", "session b"],
    )
    records.update(load(folder), TODAY, owner_confirmed=TODAY.isoformat())
    assert mem.main(["confirm", "m:a-claim", "--for", "default"]) == 0
    m = load(folder)
    assert m.valid_until is None and m.valid_until_set is None


def _transcript(*extra):
    return mem.main([
        "remember", "--kind", "lesson", "--claim", "From a session.", "--origin", "transcript",
        "--weight", "strong", *extra,
    ])  # fmt: skip


def test_a_second_session_uses_the_configured_unconfirmed_lifetime(world):
    folder, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {unconfirmed: 12}\n")
    assert _transcript("--source", "session a") == 0
    assert _transcript("--source", "session b") == 3
    assert load(folder).valid_until == days(12)


def test_confirm_with_a_new_session_uses_the_configured_unconfirmed_lifetime(world):
    folder, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {unconfirmed: 12}\n")
    assert _transcript("--source", "session a") == 0
    assert mem.main(["confirm", "m:from-a-session", "--source", "session b"]) == 0
    assert load(folder).valid_until == days(12)


def test_a_merge_that_brings_a_new_session_uses_the_configured_unconfirmed_lifetime(world):
    folder, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {unconfirmed: 12}\n")
    for claim, session in (("Keep this one.", "session a"), ("Drop this one.", "session b")):
        assert mem.main([
            "remember", "--kind", "lesson", "--claim", claim, "--origin", "transcript",
            "--weight", "strong", "--source", session,
        ]) == 0  # fmt: skip
    assert mem.main(["merge", "m:keep-this-one", "m:drop-this-one", "--force"]) == 0
    kept = next(m for m in records.load_memories(folder, "project") if m.handle == "keep-this-one")
    assert kept.valid_until == days(12)


@pytest.mark.parametrize("command", ["observe", "confirm"])
@pytest.mark.parametrize("ended", [-5, -200], ids=["cold", "forgotten-by-date"])
def test_observing_an_ended_unmarked_record_renews_it_and_prints_the_new_end(
    world, command, ended, capsys
):
    folder, _ = world
    seed(folder, valid_until=days(ended))
    capsys.readouterr()
    assert mem.main([command, "m:a-claim"]) == 0
    out = capsys.readouterr().out
    assert load(folder).valid_until == days(90)
    assert f"valid until {days(90).isoformat()}" in out


def test_confirm_by_owner_on_a_manual_expired_record_says_the_date_is_manual(world, capsys):
    folder, _ = world
    seed(
        folder,
        kind="lesson",
        origin="transcript",
        weight="medium",
        sources=["session a", "session b"],
        valid_until=days(-5),
        valid_until_set="manual",
    )
    capsys.readouterr()
    assert mem.main(["confirm", "m:a-claim", "--by-owner"]) == 0
    out = capsys.readouterr().out
    assert "confirmed by the owner" in out
    assert "manual" in out and "--for" in out and "--until" in out
