"""`--for` and `--until` on remember, observe and confirm: a date chosen by hand carries the manual mark."""

import datetime
import subprocess

import pytest
from memory_cli import mem
from memory_cli.memories import records

EXIT_USAGE = 2
TODAY = datetime.date.today()


def days(n):
    return TODAY + datetime.timedelta(days=n)


@pytest.fixture
def project(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    monkeypatch.setenv("MEM_STORE", str(tmp_path / "no-store"))
    return root / ".memory"


def remember(*extra, claim="A finding to date.", kind="finding"):
    sources = ["--source", "session a"] if kind in {"finding", "document"} else []
    return mem.main(["remember", "--kind", kind, "--claim", claim, *sources, *extra])


def load(project, handle="a-finding-to-date"):
    return next(m for m in records.load_memories(project, "project") if m.handle == handle)


def written(project, handle="a-finding-to-date"):
    return (project / f"{handle}.md").read_text(encoding="utf-8")


def seed(project, **extra):
    return records.write_memory(
        project,
        "project",
        kind="finding",
        claim="A finding to date.",
        body="",
        today=TODAY,
        sources=["session a"],
        **extra,
    )


REMEMBER, OBSERVE, CONFIRM = "remember", "observe", "confirm"


def run(command, project, *flags):
    if command == REMEMBER:
        return remember(*flags)
    seed(project)
    return mem.main([command, "m:a-finding-to-date", *flags])


ALL_COMMANDS = pytest.mark.parametrize("command", [REMEMBER, OBSERVE, CONFIRM])


@ALL_COMMANDS
def test_for_days_writes_the_date_and_the_mark(project, command):
    assert run(command, project, "--for", "45d") == 0
    m = load(project)
    assert m.valid_until == days(45) and m.valid_until_set == "manual"


@ALL_COMMANDS
def test_for_none_writes_no_date_and_the_mark(project, command):
    assert run(command, project, "--for", "none") == 0
    m = load(project)
    assert m.valid_until is None and m.valid_until_set == "manual"
    assert "valid_until_set: manual" in written(project)


@ALL_COMMANDS
def test_for_default_writes_the_settings_date_without_the_mark(project, command):
    assert run(command, project, "--for", "default") == 0
    m = load(project)
    assert m.valid_until == days(90) and m.valid_until_set is None


@ALL_COMMANDS
def test_until_writes_the_date_and_the_mark(project, command):
    assert run(command, project, "--until", "2027-01-01") == 0
    m = load(project)
    assert m.valid_until == datetime.date(2027, 1, 1) and m.valid_until_set == "manual"


@ALL_COMMANDS
def test_until_with_for_is_refused(project, command, capsys):
    assert run(command, project, "--until", "2027-01-01", "--for", "5d") == EXIT_USAGE
    assert "--until" in capsys.readouterr().err


@pytest.mark.parametrize("bad", ["0d", "3w", "-1d", "", "d", "45", "99999999d"])
@ALL_COMMANDS
def test_a_bad_for_exits_2_naming_the_forms(project, command, bad, capsys):
    with pytest.raises(SystemExit) as exit_info:
        run(
            command, project, f"--for={bad}"
        )  # one word: Python 3.12 reads a separate "-1d" as an option
    assert exit_info.value.code == EXIT_USAGE
    assert "<N>d, none or default" in capsys.readouterr().err


def test_for_default_removes_a_mark_already_there(project):
    seed(project, valid_until=days(5), valid_until_set="manual")
    assert mem.main(["observe", "m:a-finding-to-date", "--for", "default"]) == 0
    m = load(project)
    assert m.valid_until == days(90) and m.valid_until_set is None
    assert "valid_until_set" not in written(project)


def test_the_mark_is_written_right_after_valid_until(project):
    assert remember("--for", "45d") == 0
    keys = [ln.split(":")[0] for ln in written(project).splitlines() if ":" in ln]
    assert keys.index("valid_until_set") == keys.index("valid_until") + 1


def test_valid_until_is_still_an_accepted_spelling_on_remember(project):
    assert remember("--valid-until", "2027-01-01") == 0
    m = load(project)
    assert m.valid_until == datetime.date(2027, 1, 1) and m.valid_until_set == "manual"


@pytest.mark.parametrize("flags", [["--for", "5d"], ["--until", "2099-01-01"], ["--for", "none"]])
def test_an_unconfirmed_transcript_record_refuses_every_manual_end(project, flags, capsys):
    capsys.readouterr()
    code = mem.main([
        "remember",
        "--kind",
        "lesson",
        "--claim",
        "From a session.",
        "--origin",
        "transcript",
        "--source",
        "session a",
        "--weight",
        "medium",
        *flags,
    ])
    assert code == EXIT_USAGE and not list(project.glob("*.md"))
    assert "30 days" in capsys.readouterr().err


@pytest.mark.parametrize(
    "flags", [["--for", "5d"], ["--for", "default"], ["--until", "2099-01-01"]]
)
def test_confirm_refuses_a_manual_end_on_an_unconfirmed_transcript_record(project, flags, capsys):
    assert (
        mem.main([
            "remember",
            "--kind",
            "lesson",
            "--claim",
            "From a session.",
            "--origin",
            "transcript",
            "--source",
            "session a",
            "--weight",
            "medium",
        ])
        == 0
    )
    capsys.readouterr()
    assert mem.main(["confirm", "m:from-a-session", *flags]) == EXIT_USAGE
    assert "another session" in capsys.readouterr().err
