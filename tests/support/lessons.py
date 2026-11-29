import datetime
import os
import subprocess
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.memories import records, rules

K1, K2 = "0123456789ab", "ba9876543210"
# Lessons are limited by characters only. A short form of LONG characters makes a line of 132 characters
# when the owner vouched for the lesson (25 for the standing words, 2 for "- ", 1 for the newline plus the space),
# and 127 when it is held in 2 projects or sessions; FIT is how many of the first fit in RULES_LIMIT.
LONG = 103
FIT = rules.RULES_LIMIT // (LONG + 29)


def pad(text, size=LONG):
    return (text + " " + "y" * size)[:size]


def _remember_args(claim, short, weight, scope):
    args = [
        "remember",
        "--kind",
        "lesson",
        "--claim",
        claim,
        "--origin",
        "transcript",
        "--weight",
        weight,
        "--reach",
        "general",
        "--source",
        f"session a project {K1}",
        "--source",
        f"session b project {K2}",
    ]
    if weight == "strong":  # a strong lesson needs three sessions
        args += ["--source", f"session c project {K1}"]
    if scope == "global":
        args.append("--global")
    if short:
        args += ["--short", short]
    return args


def _confirm_and_accept(claim):
    folder = Path(os.environ["MEM_MEMORIES"])
    for m in records.load_memories(folder, "global"):
        if m.claim == claim:
            assert mem.main(["confirm", f"m:{m.handle}", "--global", "--by-owner"]) == 0
    for m in records.load_memories(folder, "global"):
        if m.triage == "pending":
            assert mem.main(["triage", "accept", m.handle]) == 0


def write(claim, *, short=None, weight="light", scope="global", confirm=True):
    """A transcript lesson; a global one is confirmed by the owner and accepted, so it loads when it has a short form."""
    assert mem.main(_remember_args(claim, short, weight, scope)) == 0
    if scope == "global" and confirm:
        _confirm_and_accept(claim)


def reload(m):
    [loaded] = records.load_memories(m.path.parent, m.scope)
    return loaded


@pytest.fixture
def project(tmp_path, monkeypatch):
    subprocess.run(["git", "-C", str(tmp_path), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(tmp_path))
    return tmp_path


TODAY = datetime.date.today()  # read once: the helpers below derive every date from it


def ago(n):
    return TODAY - datetime.timedelta(days=n)


def shown(capsys, *argv):
    capsys.readouterr()
    assert mem.main(list(argv)) == 0
    return capsys.readouterr().out


def global_lesson(claim, versions=(), log=(), short="First text."):
    """A loaded global lesson whose versions and log are set by hand: versions (days ago, text), log (days ago, outcome)."""
    write(claim, short=short)
    [m] = [
        x
        for x in records.load_memories(Path(os.environ["MEM_MEMORIES"]), "global")
        if x.claim == claim
    ]
    changes = {
        "versions": [records.version_entry(ago(n), t) for n, t in versions] or None,
        "log": [records.case_entry(ago(n), f"session z{i}", o) for i, (n, o) in enumerate(log)]
        or None,
    }
    return records.update(m, TODAY, **changes)


CATEGORY = "balance got worse after loading"
FAILS = [(5, "failed"), (4, "failed")]


def worse_lesson(claim, log=FAILS, versions=((10, "First text."),)):
    return global_lesson(claim, versions=list(versions), log=list(log))


def curated(capsys, *argv):
    return shown(capsys, "curate", *argv)


def queue(out):
    """The lines of the category: its heading and what follows until the next heading (an unindented line)."""
    lines = out.splitlines()
    start = next((i for i, x in enumerate(lines) if x.startswith(CATEGORY)), None)
    if start is None:
        return None
    end = next(
        (i for i in range(start + 1, len(lines)) if not lines[i].startswith(" ")), len(lines)
    )
    return lines[start:end]
