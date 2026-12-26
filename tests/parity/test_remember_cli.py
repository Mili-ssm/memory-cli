"""Differential test of the native `mem remember` against the Python launcher (Task 12c of the Rust port plan).

One machine (a git project with no `.memory/` yet, a store, a data folder) is built once. Each case resets a copy,
runs the command through `mem-py`, resets it again and runs the Rust binary: exit code, stdout, stderr, every file
under the machine (new records in the canonical tagged form, with the byte-equality rate reported; `projects.json`,
the usage log, `.git/info/exclude` byte for byte) must match. The native cases run a binary with no `mem-py`
beside it, so a deferral fails; the deferral cases show that the binary writes nothing and hands the call over.
Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import concurrent.futures
import hashlib
import json
import os
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    BYTE_RATE,
    LAUNCHER,
    Call,
    Machine,
    compare,
    environment,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

LESSON = ["remember", "--kind", "lesson", "--claim"]


def record(claim: str, *, kind: str = "lesson", body: str = "Body.", **extra: str) -> str:
    lines = ["---", f"kind: {kind}", f"claim: {claim}", "created: 2026-11-20", "observed: 3"]
    lines += ["status: active", *(f"{key}: {value}" for key, value in extra.items())]
    return "\n".join([*lines, "---", f"{body}\n"])


EXISTING = {
    "cache-invalidation-is-hard": record("Cache invalidation is hard", body="Naming things too."),
    "resume-x": record("resume x"),
    "retries-with-backoff": record(
        "Retries with backoff beat fixed sleeps", body="Jitter matters for retries.\n"
    ),
    "ended-state": record("An ended state", kind="state", valid_until="2026-11-30"),
}


def build(root: Path) -> Machine:
    home = root / "home"
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir()
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    (home / "body.md").write_bytes(b"Why it matters.\r\nSecond line without end")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("remember-cli"))


def seeded(*names: str) -> Callable[[Path], None]:
    """Existing records in the project's `.memory/` (all of `EXISTING` without names)."""

    def setup(work: Path) -> None:
        folder = work / "home" / "proj" / ".memory"
        folder.mkdir(exist_ok=True)
        for name in names or tuple(EXISTING):
            (folder / f"{name}.md").write_text(EXISTING[name], encoding="utf-8")

    return setup


def deferred(engines, machine, tmp_path, calls, setup=None) -> str:
    """Python answers through `beside`; `lone` writes nothing and names the missing launcher."""
    lone, beside = engines
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    results = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    err = results[-1][2]
    assert handed_over(calls[-1].args, results[-1][0], err)
    return err


CLAIMS = {
    "plain": "A plain claim about caching",
    "colon": "Rule: always colon: separated, key: value",
    "numeric": "12345",
    "float-like": "3.14",
    "bool-like": "yes",
    "null-like": "null",
    "date-like": "2026-12-06",
    "quotes": "He said \"hi\" and it's 'fine'",
    "hash": "# not a comment # either",
    "leading-dash": "x - y",
    "brackets": "[a, b] {c: d}",
    "ampersand": "&anchor *alias !tag @at `tick` % pct",
    "unicode": "Café ñandú — 日本語 ✓ über",
    "emoji": "Ship it 🚀 now 😀",
    "accents": "Résumé naïve façade Zoë",
    "ligature": "œuvre ß Straße ÆØ",
    "whitespace": "  many   spaces\tand\ttabs  ",
    "only-symbols": "?! ...",
    "long": "word " * 60,
    "long-slug": "alpha-beta gamma-delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron",
    "tilde": "~ tilde first",
    "percent": "100% sure",
    "question": "? question first",
    "same-slug-as-existing": "Resume x!",
    "cased-duplicate-words": "retries WITH backoff beat fixed sleeps",
}


@pytest.mark.parametrize("name", list(CLAIMS))
def test_a_claim_is_written_as_python_writes_it(name, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call([*LESSON, CLAIMS[name]])], seeded())
    assert code in {0, 3}
    assert out.startswith("m:") or code == 3


NATIVE_OPTIONS = {
    "context": ["--context", "where it  applies\n here"],
    "topic": ["--topic", "api design"],
    "empty-topic": ["--topic", ""],
    "weight": ["--weight", "strong"],
    "reach": ["--reach", "general"],
    "body-file": ["--body-file", "WORK/home/body.md"],
    "empty-body-file": ["--body-file", ""],
    "force": ["--force"],
    "owner-approved": ["--owner-approved"],
    "source": ["--source", "https://a.b/c"],
    "sources-repeated": [
        "--source",
        "notes/a.md",
        "--source",
        "notes/b.md",
        "--source",
        "notes/a.md",
    ],
    "source-session": ["--source", "Session  ABC  project 0123456789ab", "--source", "session abc"],
    "source-session-twice": [
        "--source",
        "session s1",
        "--source",
        "SESSION s1 project 0123456789ab",
    ],
    "outcome": ["--source", "session s1", "--outcome", "worked"],
    "outcome-no-session": ["--source", "a.md", "--outcome", "failed"],
    "seen-on": ["--source", "session s1", "--seen-on", "2026-12-01"],
    "seen-on-today": ["--source", "session s1", "--seen-on", "2026-12-06", "--outcome", "seen"],
    "origin-web": ["--origin", "web"],
    "origin-pipeline": ["--origin", "pipeline", "--source", "a.md"],
    "short": ["--short", "A short form"],
    "short-spaced": ["--short", "  A   short\tform "],
    "short-user-read": ["--short", "It always works", "--user-read"],
    "empty-short": ["--short", ""],
    "until": ["--until", "2027-01-01"],
    "valid-until": ["--valid-until", "2026-01-01"],
    "for-days": ["--for", "3d"],
    "for-the-longest-span": ["--for", "36500d"],
    "for-none": ["--for", "none"],
    "for-default": ["--for", "default"],
    "for-equals": ["--for=12d"],
    "for-with-context": ["--for", "7d", "--context", "c", "--weight", "strong"],
    "valid-until-equals": ["--valid-until=2027-03-04"],
    "until-with-context": ["--until", "2027-02-28", "--context", "c", "--weight", "strong"],
    "everything-new": [
        "--source",
        "https://a.b/c",
        "--origin",
        "web",
        "--short",
        "A short",
        "--until",
        "2027-01-01",
        "--topic",
        "t",
        "--reach",
        "general",
        "--weight",
        "light",
        "--context",
        "c",
    ],
    "everything": [
        "--context",
        "c",
        "--topic",
        "t",
        "--weight",
        "light",
        "--reach",
        "project",
        "--force",
    ],
}


@pytest.mark.parametrize("name", list(NATIVE_OPTIONS))
@pytest.mark.parametrize(
    "scope_kind",
    [
        (scope, kind)
        for scope in ("project", "global")
        for kind in ("lesson", "decision", "state", "pitfall", "constraint")
    ],
)
def test_each_native_option_and_kind_is_written_as_python_writes_it(
    scope_kind, name, lone, machine, tmp_path
):
    scope, kind = scope_kind
    work = tmp_path / "m"
    args = [a.replace("WORK", str(work)) for a in NATIVE_OPTIONS[name]]
    args += ["--global"] * (scope == "global")
    [(code, out, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["remember", "--kind", kind, "--claim", "Option claim", *args])],
    )
    shown = ".memory/option-claim.md" if scope == "project" else "option-claim.md"
    assert code == 0 and out == f"m:option-claim\t{shown}\n"


@pytest.mark.parametrize("scope", [[], ["--global"]], ids=["project", "global"])
@pytest.mark.parametrize("kind", ["finding", "document"])
def test_a_kind_that_needs_a_source_is_written_with_one(scope, kind, lone, machine, tmp_path):
    call = Call(["remember", "--kind", kind, "--claim", f"A {kind}", "--source", "a.b/c", *scope])
    assert [code for code, _, _ in compare(lone, machine, tmp_path, [call])] == [0]


def test_the_first_write_excludes_the_memory_folder_and_a_second_does_not_repeat_it(
    lone, machine, tmp_path
):
    outcomes = compare(lone, machine, tmp_path, [Call([*LESSON, "one"]), Call([*LESSON, "two"])])
    assert [code for code, _, _ in outcomes] == [0, 0]
    exclude = (tmp_path / "m" / "home" / "proj" / ".git" / "info" / "exclude").read_text("utf-8")
    assert exclude.count(".memory/") == 1


EXCLUDES = {
    "no-file": None,
    "plain": "# header\n*.log\n",
    "no-newline": "*.log",
    "crlf": "*.log\r\n*.tmp\r\n",
    "already": "*.log\n.memory\n",
    "already-slash": "/.memory/\n",
    "empty": "",
}


@pytest.mark.parametrize("name", list(EXCLUDES))
def test_the_git_exclude_file_is_written_byte_for_byte(name, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".git" / "info" / "exclude"
        path.unlink(missing_ok=True)
        if EXCLUDES[name] is not None:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(EXCLUDES[name].encode())

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_an_existing_memory_folder_leaves_the_exclude_alone(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], seeded("resume-x"))


def test_an_exclude_that_cannot_be_read_is_warned_about(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".git" / "info" / "exclude"
        path.unlink(missing_ok=True)
        path.mkdir(parents=True)

    [(code, _, err)] = compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)
    assert code == 0 and "could not add .memory/" in err


def test_the_same_claim_twice_is_refused_then_forced_with_a_suffix(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call([*LESSON, "Twice"]),
            Call([*LESSON, "TWICE!"]),
            Call([*LESSON, "Twice", "--force"]),
            Call([*LESSON, "Twice", "--force"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 3, 0, 0]
    assert [out.split("\t")[0] for _, out, _ in outcomes] == [
        "m:twice",
        "",
        "m:twice-2",
        "m:twice-3",
    ]


def test_claims_with_one_slug_get_numbered_files(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, claim]) for claim in ("Résumé a", "resume a", "Resume-A!", "resume   a")],
    )
    assert [out.split("\t")[0] for _, out, _ in outcomes][:2] == ["m:resume-a", "m:resume-a-2"]


def test_a_live_duplicate_in_the_folder_is_refused_with_its_handle(lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "cache invalidation: IS hard"])], seeded()
    )
    assert (code, out) == (3, "") and "m:cache-invalidation-is-hard\t" in err


def test_an_ended_memory_is_not_a_duplicate(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["remember", "--kind", "state", "--claim", "An ended state"])],
        seeded(),
    )
    assert code == 0


def test_related_memories_are_named_on_stderr(lone, machine, tmp_path):
    [(code, _, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Retries and jitter beat fixed backoff sleeps"])],
        seeded(),
    )
    assert code == 0 and "related memories" in err and "m:retries-with-backoff" in err


def test_a_lifetime_setting_gives_the_end_date(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory"
        path.mkdir(parents=True)
        (path / "settings.yaml").write_text(
            "lifetimes:\n  lesson: 15\n  state: 7\n", encoding="utf-8"
        )

    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Ends soon"]), Call(["remember", "--kind", "state", "--claim", "A state"])],
        setup,
    )
    assert [code for code, _, _ in outcomes] == [0, 0]
    text = (tmp_path / "m" / "home" / "proj" / ".memory" / "ends-soon.md").read_text("utf-8")
    assert "valid_until: '2026-12-21'" in text


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "other-project": '{\n  "proj": {\n    "path": "/elsewhere/proj",\n    "seen": "2026-12-01"\n  }\n}\n',
    "empty": "{}\n",
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_written_byte_for_byte(registry, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.unlink(missing_ok=True)
        if REGISTRIES[registry] is not None:
            path.write_text(
                # as JSON holds it: a Windows path doubles its backslashes
                REGISTRIES[registry].replace(
                    "PROJECT", json.dumps(str(work / "home" / "proj"))[1:-1]
                ),
                encoding="utf-8",
            )

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)
    assert (tmp_path / "m" / "home" / "data" / "projects.json").is_file()


def test_the_usage_line_is_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "x y", "--owner-approved"], env={"MEM_USAGE_LOG": ""})],
    )
    log = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "remember"' in log and '"owner_approved": true' in log


def test_a_project_linked_to_a_folder_the_store_lacks_is_refused_as_python_refuses(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        registry = work / "home" / "data" / "projects.json"
        registry.parent.mkdir(parents=True, exist_ok=True)
        project = work / "home" / "proj"
        registry.write_text(
            f'{{"proj": {{"path": {json.dumps(str(project))}, "link": "proj", "seen": "2026-12-01"}}}}\n',
            encoding="utf-8",
        )

    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "In the store"])], setup=setup
    )
    assert code == 1 and not out and err.count("\n") == 1 and err.startswith("mem: ")


REFUSED = {
    "empty-claim": ["remember", "--kind", "lesson", "--claim", "  \t "],
    "bad-topic": [*LESSON, "x", "--topic", "Two Words Here"],
    "other-topic": [*LESSON, "x", "--topic", "other"],
    "finding-without-source": ["remember", "--kind", "finding", "--claim", "A finding"],
    "document-without-source": ["remember", "--kind", "document", "--claim", "A document"],
    "outcome-without-source": [*LESSON, "x", "--outcome", "worked"],
    "seen-on-without-source": [*LESSON, "x", "--seen-on", "2026-12-01"],
    "seen-on-later-than-today": [*LESSON, "x", "--source", "a.md", "--seen-on", "2026-12-07"],
    "short-with-a-line-break": [*LESSON, "x", "--short", "a\nb"],
    "short-too-long": [*LESSON, "x", "--short", "w" * 121],
    "user-read-without-short": [*LESSON, "x", "--user-read"],
    "until-and-valid-until": [*LESSON, "x", "--until", "2027-01-01", "--valid-until", "2027-01-02"],
    "until-and-for": [*LESSON, "x", "--until", "2027-01-01", "--for", "3d"],
    "valid-until-and-for": [*LESSON, "x", "--valid-until", "2027-01-01", "--for", "none"],
    "all-three-end-flags": [
        *LESSON,
        "x",
        "--for",
        "default",
        "--valid-until",
        "2027-01-01",
        "--until",
        "2027-01-02",
    ],
    "two-end-flags-after-an-option-refusal": [
        *LESSON,
        "x",
        "--outcome",
        "worked",
        "--until",
        "2027-01-01",
        "--for",
        "3d",
    ],
    "transcript-with-two-end-flags": [
        *LESSON,
        "x y",
        "--origin",
        "transcript",
        "--source",
        "session s1",
        "--until",
        "2027-01-01",
        "--for",
        "3d",
    ],
    "global-finding-without-source": ["remember", "--kind", "finding", "--claim", "f", "--global"],
    # Python's term check makes the global forbidden-terms list before the end flags are refused
    "global-two-end-flags": [*LESSON, "x", "--global", "--until", "2027-01-01", "--for", "3d"],
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(REFUSED[case])])
    assert code == 2 and not out and err.startswith("mem: ")


SECRET = "ghp_abcdefghijklmnopqrstuvwxyz"
SECRET_REFUSED = {
    "secret": [*LESSON, "password = hunter2hunter2"],
    "secret-url": [*LESSON, "see https://user:pw@host/x"],
    "secret-in-source": [*LESSON, "x y", "--source", SECRET],
    "secret-in-short": [*LESSON, "x y", "--short", "password = hunter2hunter2"],
    "secret-with-two-end-flags": [
        *LESSON,
        "password = hunter2hunter2",
        "--until",
        "2027-01-01",
        "--for",
        "3d",
    ],
    "global-secret": [*LESSON, "password = hunter2hunter2", "--global"],
    "global-secret-in-source": [*LESSON, "x y", "--source", SECRET, "--global"],
}


@pytest.mark.parametrize("case", list(SECRET_REFUSED))
def test_a_secret_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(SECRET_REFUSED[case])])
    assert code != 0 and not out and err.startswith("mem: ")


DEFERRED = {
    "transcript-source-python-quotes": (
        [*LESSON, "x y", "--origin", "transcript", "--source", "session it's project zz"],
        {},
        "project",
    ),
    "until-not-a-date": ([*LESSON, "x y", "--until", "2027-02-30"], {}, "project"),
    "until-short-form": ([*LESSON, "x y", "--until", "2027-1-1"], {}, "project"),
    "until-fullwidth": ([*LESSON, "x y", "--until", "\uff12027-01-01"], {}, "project"),
    "for-zero-days": ([*LESSON, "x y", "--for", "0d"], {}, "project"),
    "for-past-the-longest-span": ([*LESSON, "x y", "--for", "36501d"], {}, "project"),
    "for-a-word": ([*LESSON, "x y", "--for", "week"], {}, "project"),
    "for-with-a-leading-zero": ([*LESSON, "x y", "--for", "03d"], {}, "project"),
    "for-abbreviated": ([*LESSON, "x y", "--fo", "3d"], {}, "project"),
    "for-without-a-value": ([*LESSON, "x y", "--for"], {}, "project"),
    "bad-outcome": ([*LESSON, "x y", "--source", "a", "--outcome", "nope"], {}, "project"),
    "bad-origin": ([*LESSON, "x y", "--origin", "nope"], {}, "project"),
    "body-missing": ([*LESSON, "x y", "--body-file", "nowhere.md"], {}, "project"),
    "bad-kind": (["remember", "--kind", "nope", "--claim", "x"], {}, "project"),
    "missing-claim": (["remember", "--kind", "lesson"], {}, "project"),
    "equals-on-a-flag": ([*LESSON, "x y", "--global=1"], {}, "project"),
    "bad-weight": ([*LESSON, "x y", "--weight", "heavy"], {}, "project"),
    "help": (["remember", "--help"], {}, "project"),
    "abbreviated-command": (["rem", "--kind", "lesson", "--claim", "x y"], {}, "project"),
}


# a value the binary refuses itself, and what its message names
REFUSED_VALUES = {
    "for-zero-days": "'0d'",
    "for-past-the-longest-span": "'36501d'",
    "for-a-word": "'week'",
    "for-with-a-leading-zero": "'03d'",
    "until-not-a-date": "'2027-02-30'",
    "until-short-form": "'2027-1-1'",
    "until-fullwidth": "'\uff12027-01-01'",
    "bad-outcome": "'nope'",
    "bad-origin": "'nope'",
    "bad-kind": "'nope'",
    "bad-weight": "'heavy'",
    "body-missing": "'nowhere.md'",
    "transcript-source-python-quotes": "it's project zz",
}


# what the tables of the two Unicode versions, or a missing repository, once left to Python
NATIVE = {
    "global-uncertain-context": (
        [*LESSON, "x y", "--context", "a \ua7dc b", "--global"],
        "project",
    ),
    "session-source-with-non-ascii": ([*LESSON, "x y", "--source", "session \u00e91"], "project"),
    "short-with-non-ascii": ([*LESSON, "x y", "--short", "Caf\u00e9 short"], "project"),
    "unicode-table": ([*LESSON, "Armenian \u0561\u0562\u0563 letters"], "project"),
    "no-repository": ([*LESSON, "x y"], "elsewhere"),
}


@pytest.mark.parametrize("case", list(NATIVE))
def test_text_in_any_alphabet_and_a_call_outside_a_repository_answer_as_python(
    case, lone, machine, tmp_path
):
    args, where = NATIVE[case]
    compare(lone, machine, tmp_path, [Call(args, where=where)])


@pytest.mark.parametrize(
    "args",
    [["remember", "--kind", "lesson", "--cl", "x y"], ["remember", "--kind", "lesson", "--cl=x y"]],
    ids=["abbreviation", "equals-abbreviation"],
)
def test_an_abbreviated_claim_is_written_as_python_writes_it(args, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0
    assert out.startswith("m:")


@pytest.mark.parametrize(
    "args",
    [
        ["remember", "--kind", "lesson", "--claim=-x y"],
        ["remember", "--kind", "lesson", "--claim=-x"],
        [*LESSON, "-5 degrees"],
        [*LESSON, "-5"],
        [*LESSON, "-.5"],
        [*LESSON, "x y", "--context=-a", "--source", "-b c"],
        [*LESSON, "--claim x"],
        [*LESSON, "--kind x"],
        [*LESSON, "--cl x"],
        [*LESSON, "-- x"],
        [*LESSON, "-m x"],
        [*LESSON, " -x"],
    ],
    ids=[
        "equals-spaced",
        "equals-bare",
        "spaced",
        "number",
        "fraction",
        "other-options",
        "own-option-spaced",
        "other-option-spaced",
        "abbreviation-spaced",
        "double-dash-spaced",
        "short-spaced",
        "leading-space",
    ],
)
def test_a_value_that_starts_with_a_dash_is_written_as_python_writes_it(
    args, lone, machine, tmp_path
):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0
    assert out.startswith("m:")


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env, where = DEFERRED[case]
    call = Call(args, env=env, where=where)
    if case not in REFUSED_VALUES:
        deferred((lone, beside), machine, tmp_path, [call])
        return
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert (code, out) == (2, "") and "mem-py" not in err and REFUSED_VALUES[case] in err, err


STDIN_BODY = "Body from a pipe.\nSecond line.\n"


def link_remotes(work: Path) -> None:
    path = work / "home" / "config" / "agent-memory"
    path.mkdir(parents=True)
    (path / "link-remotes").write_text("github.com/nobody/*\n", encoding="utf-8")


@pytest.mark.skipif(os.name == "nt", reason="no /dev/stdin on Windows")
@pytest.mark.parametrize("setup", [None, link_remotes], ids=["plain", "with-link-remotes"])
def test_a_body_piped_through_the_device_path_is_written_whole(setup, lone, machine, tmp_path):
    call = Call([*LESSON, "piped body", "--body-file", "/dev/stdin"], stdin=STDIN_BODY)
    compare(lone, machine, tmp_path, [call], setup)
    written = (tmp_path / "m" / "home" / "proj" / ".memory" / "piped-body.md").read_text(
        encoding="utf-8"
    )
    assert written.endswith(f"---\n{STDIN_BODY}")


@pytest.mark.parametrize(
    "text", [STDIN_BODY, "Crlf\r\nlines\r\n", "\ufeffWith a bom\n", "", "No newline"], ids=repr
)
def test_a_body_on_standard_input_is_read_as_python_reads_it(text, lone, machine, tmp_path):
    call = Call([*LESSON, "piped body", "--body-file", "-"], stdin=text)
    [(code, _, err)] = compare(lone, machine, tmp_path, [call])
    assert code == 0, err


def test_a_refusal_after_the_body_is_read_is_python_s(lone, machine, tmp_path):
    first = Call([*LESSON, "same claim"])
    again = Call([*LESSON, "same claim", "--body-file", "-"], stdin=STDIN_BODY)
    compare(lone, machine, tmp_path, [first, again])


def test_a_memory_in_another_alphabet_does_not_stop_a_write(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        seeded("resume-x")(work)
        (work / "home" / "proj" / ".memory" / "armenian.md").write_text(
            record("աբգ same"), encoding="utf-8"
        )

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)


SETTINGS_PROBLEMS: dict[str, tuple[str, bytes, list[str]]] = {
    "a-bad-entry": ("home/proj/.memory/mem-project.yaml", b"lifetimes:\n  lesson: 0\n", []),
    "forget-after-below-lapsed": (
        "home/store/mem-store.yaml",
        b"lifetimes:\n  forget_after: 10\n",
        [],
    ),
    "invalid-yaml": ("home/proj/.memory/mem-project.yaml", b"lifetimes: [\n", []),
    "a-key-that-is-not-text": (
        "home/config/agent-memory/settings.yaml",
        b"lifetimes:\n  1: 3\n  null: 2\n",
        [],
    ),
    "crlf-with-a-problem": (
        "home/proj/.memory/mem-project.yaml",
        b"lifetimes:\r\n  lesson: 0\r\n",
        [],
    ),
    "two-end-flags": (
        "home/proj/.memory/mem-project.yaml",
        b"lifetimes:\n  lesson: 0\n",
        ["--for", "3d", "--until", "2026-12-20"],
    ),
    "a-duplicate-claim": (
        "home/proj/.memory/mem-project.yaml",
        b"lifetimes:\n  lesson: 0\n",
        [],
    ),
}


@pytest.mark.parametrize("case", list(SETTINGS_PROBLEMS))
def test_the_problems_in_the_settings_are_printed_before_the_answer(case, lone, machine, tmp_path):
    relative, text, extra = SETTINGS_PROBLEMS[case]

    claim = "resume x" if case == "a-duplicate-claim" else "x y"

    def setup(work: Path) -> None:
        seeded("resume-x")(work)
        path = work / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text)

    [(_, _, err)] = compare(lone, machine, tmp_path, [Call([*LESSON, claim, *extra])], setup)
    assert err.startswith("mem: ")


def test_a_lone_carriage_return_in_the_settings_is_read_as_a_line_break(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        folder = work / "home" / "proj" / ".memory"
        folder.mkdir()
        (folder / "mem-project.yaml").write_bytes(b"lifetimes:\r  lesson: 0\r")

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_a_project_inside_a_read_only_store_is_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()
        (work / "home" / "store" / "proj").mkdir()

    project = {"MEM_PROJECT": str(machine.root / "home" / "store" / "proj")}
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "x y"], env=project)], setup
    )
    assert code == 2 and not out and "this project is the store" in err


def test_the_write_lock_held_by_another_process_gives_the_busy_answer(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})
    hold = subprocess.Popen(
        [*lone, "__hold-write-lock"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    )
    assert hold.stdout is not None and hold.stdin is not None
    assert hold.stdout.readline().strip() == "held"
    try:
        done = subprocess.run(
            [*lone, *LESSON, "x y"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 6 and done.stderr.startswith(
        "mem: another mem command is writing memories"
    )
    assert not (work / "home" / "proj" / ".memory").exists()


def test_python_and_rust_writers_on_one_store_lose_no_memory(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})
    rounds = 8

    def loop(command_and_name: tuple[list[str], str]) -> list[int]:
        command, name = command_and_name
        return [
            subprocess.run(
                [*command, *LESSON, f"{name} writer claim number {n}"],
                capture_output=True,
                text=True,
                env=env,
                cwd=work / "home" / "proj",
                check=False,
                timeout=120,
            ).returncode
            for n in range(rounds)
        ]

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        both = list(pool.map(loop, [([str(LAUNCHER)], "python"), (lone, "rust")]))
    assert both == [[0] * rounds, [0] * rounds]
    files = sorted((work / "home" / "proj" / ".memory").glob("*.md"))
    assert len(files) == 2 * rounds
    claims = {f.read_text("utf-8").split("claim: ")[1].splitlines()[0] for f in files}
    assert len(claims) == 2 * rounds


def test_the_same_claim_raced_by_both_implementations_is_written_once_each_with_force(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})

    def once(command: list[str]) -> int:
        return subprocess.run(
            [*command, *LESSON, "Raced", "--force"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=120,
        ).returncode

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        codes = list(pool.map(once, [[str(LAUNCHER)], lone]))
    assert codes == [0, 0]
    assert sorted(p.name for p in (work / "home" / "proj" / ".memory").glob("*.md")) == [
        "raced-2.md",
        "raced.md",
    ]


GLOBAL = [*LESSON]


def seeded_global(work: Path) -> None:
    folder = work / "home" / "store" / "memories"
    folder.mkdir(parents=True, exist_ok=True)
    for name in ("cache-invalidation-is-hard", "retries-with-backoff"):
        (folder / f"{name}.md").write_text(EXISTING[name], encoding="utf-8")


def terms(text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode() if isinstance(text, str) else text)

    return setup


def test_a_global_write_makes_the_terms_list_once_and_logs_the_global_scope(
    lone, machine, tmp_path
):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "First", "--global"]), Call([*LESSON, "Second", "--global"])],
    )
    assert [out for _, out, _ in outcomes] == ["m:first\tfirst.md\n", "m:second\tsecond.md\n"]
    work = tmp_path / "m" / "home"
    assert (
        (work / "config" / "agent-memory" / "forbidden-terms")
        .read_text("utf-8")
        .startswith("# Terms")
    )
    assert '"scope": "global"' in (work / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert not (work / "data" / "projects.json").exists()
    assert not (work / "proj" / ".memory").exists()


def test_the_global_duplicate_check_and_related_memories_read_the_global_folder(
    lone, machine, tmp_path
):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call([*LESSON, "cache invalidation: IS hard", "--global"]),
            Call([*LESSON, "Retries and jitter beat fixed backoff sleeps", "--global"]),
            Call([*LESSON, "cache invalidation: IS hard", "--global", "--force"]),
        ],
        seeded_global,
    )
    assert [code for code, _, _ in outcomes] == [3, 0, 0]
    assert "m:retries-with-backoff" in outcomes[1][2]


TERM_LISTS = {
    "unrelated-hard": "# header\nnothing-like-this\n",
    "soft-other-kind": "soft[state]: option\n",
    "bom-and-crlf": b"\xef\xbb\xbfnope\r\nsoft: zilch\r\n",
    "blank": "\n\n  \n",
}


@pytest.mark.parametrize("name", list(TERM_LISTS))
def test_a_global_write_passes_a_list_that_matches_nothing(name, lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Option claim", "--global"])],
        terms(TERM_LISTS[name]),
    )
    assert code == 0


def test_an_approved_soft_term_lets_a_global_write_through(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Option claim", "--global", "--owner-approved"])],
        terms("soft: OPTION\n"),
    )
    assert code == 0


@pytest.mark.parametrize(
    "case, code",
    [
        ("hard", 4),
        ("hard-in-source", 4),
        ("hard-in-slug", 4),
        ("soft-unapproved", 5),
        ("accent-and-case", 4),
    ],
)
def test_a_forbidden_term_is_refused_on_a_global_write_as_python_refuses_it(
    case, code, lone, machine, tmp_path
):
    claim, extra, text = {
        "hard": ("Option claim", [], "claim\n"),
        "hard-in-source": ("Plain", ["--source", "see Acme"], "acme\n"),
        "hard-in-slug": ("Option claim", [], "option-claim\n"),
        "soft-unapproved": ("Option claim", [], "soft: option\n"),
        "accent-and-case": ("Caf\u00e9 claim", [], "CAFE\n"),
    }[case]
    [(got, out, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, claim, "--global", *extra])],
        terms(text),
    )
    assert got == code and not out and err.startswith("mem: ")


def test_a_list_that_cannot_be_read_refuses_the_global_write_as_python_refuses_it(
    lone, machine, tmp_path
):
    calls = [Call([*LESSON, "x y", "--global"])]
    [(got, out, err)] = compare(lone, machine, tmp_path, calls, terms(b"\xff\xfe not utf-8\n"))
    assert got == 2 and not out and err.startswith("mem: the forbidden-terms list cannot be read (")
    assert err.endswith("); nothing was written.\n")


SETTLE = {"MEM_SETTLE_AUTO": "1"}


@pytest.mark.parametrize(
    ("name", "args"),
    [
        ("empty-claim", [*LESSON, " ", "--global"]),
        ("unbacked-short", [*LESSON, "x y", "--global", "--short", "It always works"]),
        ("pipeline-write", [*LESSON, "x y", "--global", "--origin", "pipeline"]),
    ],
)
def test_a_global_call_that_starts_no_settle_run_is_native_while_the_flag_is_on(
    name, args, lone, machine, tmp_path
):
    [(code, _, err)] = compare(lone, machine, tmp_path, [Call(args, env=SETTLE)], seeded_global)
    assert code == (0 if name == "pipeline-write" else 2), err


SHORTS = {
    "absolute": "It always works",
    "link": "See www.example.org",
    "owner": "The owner says so",
    "three": "Never see HTTP://example.org, owner",
}


@pytest.mark.parametrize("name", list(SHORTS))
def test_a_short_form_stronger_than_its_claim_is_refused_as_python_refuses_it(
    name, lone, machine, tmp_path
):
    args = [*LESSON, "A claim that helps", "--short", SHORTS[name]]
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 2 and not out and err.startswith("mem: the short form is refused: ")


def test_a_term_does_not_stop_a_project_write(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "Option claim"])], terms("option\n")
    )
    assert code == 0


def test_a_global_write_without_a_memories_folder_is_refused_as_python_refuses(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "x y", "--global"])], setup
    )
    assert code == 2 and not out and "no folder for global memories" in err


def test_a_global_folder_inside_a_read_only_store_is_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    env = {"MEM_MEMORIES": str(machine.root / "home" / "store" / "m")}
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "x y", "--global"], env=env)], setup
    )
    assert code == 2 and not out and "read-only" in err


@pytest.mark.parametrize("named", ["elsewhere-folder", "empty"])
def test_the_global_folder_can_be_named(named, lone, machine, tmp_path):
    value = str(machine.root / "home" / "elsewhere" / "mems") if named != "empty" else ""
    [(code, out, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "x y", "--global"], env={"MEM_MEMORIES": value})],
    )
    assert code == 0 and out == "m:x-y\tx-y.md\n"


def test_a_session_source_and_an_outcome_make_a_case_of_the_log(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [
            Call([
                *LESSON,
                "A claim",
                "--source",
                "Session  S1 project 0123456789ab",
                "--source",
                "session s1",
                "--source",
                "session s2",
                "--outcome",
                "failed",
                "--seen-on",
                "2026-12-02",
            ]),
        ],
    )
    text = (tmp_path / "m" / "home" / "proj" / ".memory" / "a-claim.md").read_text("utf-8")
    assert "2026-12-02 session s1 failed" in text and "2026-12-02 session s2 failed" in text


EQUALS = {
    "kind-and-claim": ["remember", "--kind=lesson", "--claim=x  y: z=1"],
    "mixed": ["remember", "--kind", "lesson", "--claim=x y", "--context=c=d", "--weight=light"],
    "sources": [*LESSON, "x y", "--source=a.md", "--source", "b.md", "--source=session s1"],
    "everything": [
        *("remember", "--kind=lesson", "--claim=x y", "--origin=transcript", "--reach=general"),
        *("--weight=light", "--source=session s1", "--short=A short", "--topic=api", "--user-read"),
        *("--body-file=WORK/home/body.md", "--force", "--global"),
    ],
}


@pytest.mark.parametrize("name", list(EQUALS))
def test_an_option_given_as_name_equals_value_is_written_as_python_writes_it(
    name, lone, machine, tmp_path
):
    args = [arg.replace("WORK", str(tmp_path / "m")) for arg in EQUALS[name]]
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0 and out.startswith("m:")


REPEATED = {
    "text-option": [*LESSON, "x y", "--context", "a", "--context", "b"],
    "claim-equals": [*LESSON, "x y", "--claim=z"],
    "flag": [*LESSON, "x y", "--global", "--global"],
}


@pytest.mark.parametrize("name", list(REPEATED))
def test_a_repeated_option_keeps_its_last_value_as_python_does(name, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(REPEATED[name])])
    assert code == 0 and out.startswith("m:")


KEY_A, KEY_B = "0123456789ab", "ba9876543210"
FROM_SESSION = [*LESSON, "A session claim", "--origin", "transcript", "--reach", "general"]


def sessions(*entries: str) -> list[str]:
    return [word for entry in entries for word in ("--source", entry)]


TRANSCRIPTS = {
    "one-session": [*FROM_SESSION, *sessions("session s1")],
    "light-is-established": [*FROM_SESSION, "--weight", "light", *sessions("session s1")],
    "strong-one-session": [*FROM_SESSION, "--weight", "strong", *sessions("session s1")],
    "two-sessions": [*FROM_SESSION, *sessions("session s1", "Session  S2")],
    "three-sessions": [*FROM_SESSION, *sessions("session s1", "session s2", "session s3")],
    "plain-source-too": [*FROM_SESSION, *sessions("session s1", "notes/a.md")],
    "outcome": [*FROM_SESSION, *sessions("session s1"), "--outcome", "worked"],
    "no-session-source": [*FROM_SESSION, *sessions("notes/a.md")],
    "no-source": [*FROM_SESSION],
    "two-keys-one-project": [
        *FROM_SESSION,
        *sessions(f"session s1 project {KEY_A}", f"session s2 project {KEY_B}"),
    ],
    "with-a-short": [
        *FROM_SESSION,
        "--short",
        "A session short",
        *sessions("session s1"),
    ],
}


@pytest.mark.parametrize("scope", [[], ["--global"]], ids=["project", "global"])
@pytest.mark.parametrize("name", list(TRANSCRIPTS))
def test_a_record_from_a_transcript_is_written_as_python_writes_it(
    name, scope, lone, machine, tmp_path
):
    weights = ["--weight", "medium"] if "--weight" not in TRANSCRIPTS[name] else []
    args = [*TRANSCRIPTS[name], *weights, *scope]
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0 and out.startswith("m:")


TRANSCRIPT_ENDS = {
    "established-until": ["--weight", "light", *sessions("session s1"), "--until", "2027-01-01"],
    "established-valid-until": [
        "--weight",
        "medium",
        *sessions("session s1", "session s2"),
        "--valid-until",
        "2027-01-01",
    ],
    "established-for-days": ["--weight", "light", *sessions("session s1"), "--for", "5d"],
    "established-for-none": ["--weight", "light", *sessions("session s1"), "--for", "none"],
    "established-for-default": ["--weight", "light", *sessions("session s1"), "--for", "default"],
    "established-with-an-outcome": [
        "--weight",
        "light",
        *sessions("session s1"),
        "--outcome",
        "worked",
        "--until",
        "2027-01-01",
    ],
    "unconfirmed-until": ["--weight", "medium", *sessions("session s1"), "--until", "2027-01-01"],
    "unconfirmed-for": ["--weight", "strong", *sessions("session s1", "session s2"), "--for", "3d"],
    "no-session-for": ["--weight", "medium", "--for", "default"],
    "plain-source-valid-until": [
        "--weight",
        "medium",
        *sessions("notes/a.md"),
        "--valid-until",
        "2027-01-01",
    ],
}


@pytest.mark.parametrize("scope", [[], ["--global"]], ids=["project", "global"])
@pytest.mark.parametrize("name", list(TRANSCRIPT_ENDS))
def test_an_end_date_on_a_record_from_a_transcript_is_taken_or_refused_as_python_does(
    name, scope, lone, machine, tmp_path
):
    args = [*FROM_SESSION, *TRANSCRIPT_ENDS[name], *scope]
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)])
    assert (code == 2 and "is refused" in err) or (code == 0 and out.startswith("m:"))


@pytest.mark.parametrize("weight", ["light", "medium", "strong"])
def test_a_global_record_from_two_projects_with_an_end_date_is_released_as_python_releases_it(
    weight, lone, machine, tmp_path
):
    args = [
        *FROM_SESSION,
        "--weight",
        weight,
        "--global",
        "--until",
        "2027-01-01",
        *sessions(f"session s1 project {KEY_A}", f"session s2 project {KEY_B}", "session s3"),
    ]
    compare(lone, machine, tmp_path, [Call(args)])


@pytest.mark.parametrize("weight", ["light", "medium", "strong"])
def test_a_global_record_from_two_projects_is_released_with_the_triage_its_weight_gives(
    weight, lone, machine, tmp_path
):
    args = [
        *FROM_SESSION,
        "--weight",
        weight,
        "--global",
        *sessions(f"session s1 project {KEY_A}", f"session s2 project {KEY_B}", "session s3"),
    ]
    compare(lone, machine, tmp_path, [Call(args)])


TRANSCRIPT_REFUSALS = {
    "a-keyed-entry-gone-wrong": sessions("session s1 project zz"),
    "an-entry-with-a-word-after-the-key": sessions(f"session s1 project {KEY_A} extra"),
}


@pytest.mark.parametrize("name", list(TRANSCRIPT_REFUSALS))
def test_a_source_that_starts_like_a_session_but_is_not_one_is_refused(
    name, lone, machine, tmp_path
):
    args = [*FROM_SESSION, *TRANSCRIPT_REFUSALS[name]]
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 2 and not out and "is not a session entry" in err


def test_a_source_of_a_plain_origin_that_starts_like_a_session_is_not_refused(
    lone, machine, tmp_path
):
    args = [*LESSON, "x y", "--origin", "web", *sessions("session s1 project zz")]
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0


def test_a_transcript_record_takes_a_forced_duplicate_and_a_new_claim_beside_an_old_one(
    lone, machine, tmp_path
):
    calls = [
        Call([*FROM_SESSION, *sessions("session s1")]),
        Call([*FROM_SESSION, "--force", *sessions("session s2")]),
        Call([*LESSON, "Retries use backoff", "--origin", "transcript", *sessions("session s9")]),
    ]
    compare(lone, machine, tmp_path, calls, seeded())


def _key(path: Path) -> str:
    return hashlib.sha1(str(path.resolve()).encode()).hexdigest()[:12]


def _workspace(work: Path) -> None:
    """A registered project under a folder with its own memories: the sessions of both make an edge entry."""
    home = work / "home"
    (home / "ws" / ".memory").mkdir(parents=True)
    (home / "ws" / "sub").mkdir()
    (home / "data").mkdir(exist_ok=True)
    registry = {"sub": {"path": str(home / "ws" / "sub"), "seen": "2026-12-01"}}
    (home / "data" / "projects.json").write_text(json.dumps(registry) + "\n", encoding="utf-8")


@pytest.mark.parametrize("scope", [[], ["--global"]], ids=["project", "global"])
def test_the_edge_between_two_projects_of_the_sessions_is_written(scope, lone, machine, tmp_path):
    home = (
        tmp_path / "m" / "home"
    )  # `compare` runs both implementations in this copy of the machine
    sources = sessions(
        f"session s1 project {_key(home / 'ws' / 'sub')}",
        f"session s2 project {_key(home / 'ws')}",
    )
    args = [*FROM_SESSION, "--weight", "light", *scope, *sources]
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(args)], _workspace)
    assert code == 0 and out.startswith("m:")
    text = next(home.rglob("a-session-claim.md")).read_text("utf-8")
    assert " under " in text


def _holds_a_transcript_claim(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    folder.mkdir(exist_ok=True)
    (folder / "a-session-claim.md").write_text(
        record(
            "A session claim",
            origin="transcript",
            sources="\n- session s0",
            valid_until="2099-01-01",
        ),
        encoding="utf-8",
    )


def _holds_global(work: Path) -> None:
    folder = work / "home" / "store" / "memories"
    folder.mkdir(parents=True, exist_ok=True)
    text = record(
        "A session claim", origin="transcript", sources="\n- session s0", valid_until="2099-01-01"
    )
    (folder / "a-session-claim.md").write_text(text, encoding="utf-8")


def _holds_two_transcript_claims(work: Path) -> None:
    """The claim a session shows again, a lapsed copy of another one, and a count of sessions already held."""
    _holds_a_transcript_claim(work)
    folder = work / "home" / "proj" / ".memory"
    (folder / "lapsed-claim.md").write_text(
        record(
            "Lapsed claim",
            origin="transcript",
            sources=f"\n- session s0 project {KEY_A}\n- session s5",
            valid_until="2020-01-01",
        ),
        encoding="utf-8",
    )


SHOWN_AGAIN = {
    "new-session": sessions("session s1"),
    "new-session-with-a-project": sessions(f"session s1 project {KEY_A}"),
    "counted-session": sessions("session s0"),
    "counted-session-gains-a-project": sessions(f"Session  S0 project {KEY_B}"),
    "new-session-with-a-case": [*sessions("session s1"), "--outcome", "worked"],
    "new-session-seen-on-a-day": [
        *sessions("session s1"),
        "--outcome",
        "failed",
        "--seen-on",
        "2026-12-01",
    ],
    "counted-session-with-a-new-case": [*sessions("session s0"), "--outcome", "failed"],
    "counted-session-with-a-case-it-has": [*sessions("session s0"), "--outcome", "seen"],
    "forced": [*sessions("session s1"), "--force"],
    "no-source": [],
    "plain-source": sessions("notes/a.md"),
}


@pytest.mark.parametrize("scope", [[], ["--global"]], ids=["project", "global"])
@pytest.mark.parametrize("name", list(SHOWN_AGAIN))
def test_a_claim_a_transcript_record_holds_is_answered_as_python_answers_it(
    name, scope, lone, machine, tmp_path
):
    args = [*FROM_SESSION, "--weight", "medium", *scope, *SHOWN_AGAIN[name]]
    setup = _holds_global if scope else _holds_a_transcript_claim
    compare(lone, machine, tmp_path, [Call(args)], setup)


def test_a_lapsed_record_from_a_transcript_takes_the_session_back(lone, machine, tmp_path):
    args = [*LESSON, "Lapsed claim", "--origin", "transcript", *sessions("session s9")]
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args)], _holds_two_transcript_claims
    )
    assert code == 3 and "added to" in err and out.endswith("sighting\n")


def test_two_sessions_shown_again_in_one_call_are_written_as_python_writes_them(
    lone, machine, tmp_path
):
    args = [*FROM_SESSION, *sessions("session s1", "session s2")]
    compare(lone, machine, tmp_path, [Call(args)], _holds_a_transcript_claim)


def test_an_identical_claim_held_from_a_transcript_is_not_a_duplicate_without_a_transcript_call(
    lone, machine, tmp_path
):
    [(code, _, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "A session claim"])], _holds_a_transcript_claim
    )
    assert code == 3 and "a memory with the same claim exists" in err


def test_the_byte_rate_of_the_written_records_is_reported(capsys):
    with capsys.disabled():
        print(f"\nrecords written by both implementations: {BYTE_RATE}")
