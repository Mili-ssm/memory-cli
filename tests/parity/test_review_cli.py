"""Differential test of the native `mem review` against the Python launcher (Task 12rv of the Rust port plan).

Each case mutates a copy of the valid fixture hub, then runs `mem --root HUB review [ARGS]` with the Rust binary and
with `mem-py` and compares exit code, stdout, stderr and the usage log. A native case runs the binary with no
`mem-py` beside it, so a deferral fails it. A deferred case runs with `mem-py` beside it, must match Python, must
leave the hub and the data folder exactly as they were (files and folders), and on the lone binary must fail with the
hand-over message, which shows the call, not the store, is the cause. Skipped when the Rust binary or the `mem-py`
launcher is missing.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import assert_same_outcome, handed_over
from parity.write_cli_world import place_launcher
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
LIT = "literature/computing/2017-vaswani-attention.md"
KNOW = "knowledge/computing/attention-replaces-recurrence.md"
REQUIREMENTS = "docs/requirements.md"
LONG_AGO = "2020-01-01"
# Rows: one concrete requirement due on 2020-03-04, one not before 2999, one with five cells, one with a bad date,
# one whose text holds a code span with a pipe, one indented, one with a non-ASCII digit, and the intent rows.
TABLE = (
    "# Requirements\n\n"
    "| ID | Requirement | Serves | Rests on | Revisit when | Review by |\n"
    "| -- | -- | -- | -- | -- | -- |\n"
    "| I-1 | An intent | | | | |\n"
    "| C-1 | Due early | I-1 | x | y | 2020-03-04 |\n"
    "| C-2 | Never due | I-1 | x | y | 2999-01-01 |\n"
    "| C-3 | Five cells | I-1 | x | 2020-03-04 |\n"
    "| C-4 | Bad date | I-1 | x | y | 2020-02-30 |\n"
    "| C-5 | A `a|b` span | I-1 | x | y | 2020-03-05 |\n"
    "  | C-6 | Indented | I-1 | x | y | 2020-03-06 |\n"
    "| C-7 | Eastern digit | I-1 | x | y | 2020-03-0٤ |\n"
    "| C-8 | | I-1 | x | y | 0001-01-01 |\n"
    "| C-9 | No unknown intent check | I-99 | x | y | 2020-03-07 |\n"
    "| C-1 | Repeated id | I-1 | x | y | 2020-03-08 |\n"
)


def edit(root: Path, rel: str, old: str, new: str) -> None:
    path = root / rel
    text = path.read_text(encoding="utf-8")
    assert old in text, (rel, old)
    path.write_text(text.replace(old, new), encoding="utf-8", newline="\n")


def write(root: Path, rel: str, text: str | bytes) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))


def requirements(root: Path) -> None:
    write(root, REQUIREMENTS, TABLE)


def old_knowledge(root: Path) -> None:
    edit(root, KNOW, "updated: 2026-11-07", f"updated: {LONG_AGO}")


def old_web_literature(root: Path) -> None:
    edit(root, LIT, "kind: paper", "kind: web")
    edit(root, LIT, "added: 2026-11-07", f"added: {LONG_AGO}")


def all_three(root: Path) -> None:
    requirements(root)
    old_knowledge(root)
    old_web_literature(root)


def with_child_topic(root: Path) -> None:
    """A note on a child of `llm` is in scope, a note outside the domain folder is not."""
    with (root / "topics.yaml").open("a", encoding="utf-8", newline="\n") as topics:
        topics.write("llm-evals: {parent: llm}\n")
    old_knowledge(root)
    edit(root, KNOW, "[llm, deep-learning, ml, computing]", "[llm-evals]")
    other = root / "knowledge" / "biology" / "other-note.md"
    other.parent.mkdir(parents=True, exist_ok=True)
    other.write_text((root / KNOW).read_text(encoding="utf-8"), encoding="utf-8", newline="\n")


def second_literature(root: Path) -> None:
    """Web literature outside the scope, one with a quoted date, one with a date text that is no date."""
    old_web_literature(root)
    text = (root / LIT).read_text(encoding="utf-8")
    write(root, "literature/computing/2018-a-quoted.md", text.replace(LONG_AGO, f'"{LONG_AGO}"'))
    write(root, "literature/computing/2018-b-nodate.md", text.replace(LONG_AGO, "2020-02-30"))
    write(root, "literature/computing/2018-c-notopic.md", text.replace("llm, ", ""))
    write(root, "literature/computing/2018-d-paper.md", text.replace("kind: web", "kind: paper"))


def old_knowledge_without(field: str) -> Callable[[Path], None]:
    def mutate(root: Path) -> None:
        old_knowledge(root)
        edit(root, KNOW, "topics: [llm, deep-learning, ml, computing]\n", field)

    return mutate


# name -> (mutation of a fresh copy of the valid hub, arguments); every one of these runs natively.
NATIVE: dict[str, tuple[Callable[[Path], object], list[str]]] = {
    "nothing-due": (lambda r: None, ["--today", "2026-11-08"]),
    "nothing-due-no-option": (lambda r: None, []),
    "requirements": (requirements, ["--today", "2020-03-05"]),
    "retest": (old_knowledge, ["--today", "2021-06-01"]),
    "reread": (old_web_literature, ["--today", "2021-06-01"]),
    "all-three": (all_three, ["--today", "2021-06-01"]),
    "abbreviated-option": (all_three, ["--tod", "2021-06-01"]),
    "equals-form": (all_three, ["--today=2021-06-01"]),
    "before-everything": (all_three, ["--today", "2019-12-31"]),
    "requirement-on-its-day": (all_three, ["--today", "2020-03-04"]),
    "retest-on-the-limit": (all_three, ["--today", "2020-12-31"]),
    "retest-past-the-limit": (all_three, ["--today", "2021-01-01"]),
    "reread-on-the-limit": (all_three, ["--today", "2020-07-01"]),
    "reread-past-the-limit": (all_three, ["--today", "2020-07-02"]),
    "year-one": (all_three, ["--today", "0001-01-01"]),
    "year-9999": (all_three, ["--today", "9999-12-31"]),
    "child-topic": (with_child_topic, ["--today", "2021-06-01"]),
    "literature-variants": (second_literature, ["--today", "2021-06-01"]),
    "no-topics-field": (old_knowledge_without("\n"), ["--today", "2021-06-01"]),
    "topics-not-a-list": (old_knowledge_without("topics: llm\n"), ["--today", "2021-06-01"]),
    "broken-frontmatter": (
        lambda r: (all_three(r), write(r, "knowledge/computing/broken.md", "no frontmatter\n")),
        ["--today", "2021-06-01"],
    ),
    "yaml-error-in-note": (
        lambda r: (all_three(r), write(r, "knowledge/computing/torn.md", "---\nclaim: [\n---\n")),
        ["--today", "2021-06-01"],
    ),
    "note-not-utf8": (
        lambda r: (
            all_three(r),
            write(r, "knowledge/computing/latin.md", b"---\nclaim: \xff\n---\n"),
        ),
        ["--today", "2021-06-01"],
    ),
    "crlf-requirements": (
        lambda r: write(r, REQUIREMENTS, TABLE.replace("\n", "\r\n")),
        ["--today", "2020-03-05"],
    ),
    "bom-requirements": (
        lambda r: write(r, REQUIREMENTS, b"\xef\xbb\xbf" + TABLE.encode()),
        ["--today", "2020-03-05"],
    ),
    "requirements-not-utf8": (
        lambda r: (
            all_three(r),
            write(r, REQUIREMENTS, b"| C-1 | \xff | I-1 | x | y | 2020-03-04 |\n"),
        ),
        ["--today", "2021-06-01"],
    ),
    "requirements-is-a-folder": (
        lambda r: (all_three(r), (r / REQUIREMENTS).unlink(), (r / REQUIREMENTS).mkdir()),
        ["--today", "2021-06-01"],
    ),
    "requirements-without-trailing-newline": (
        lambda r: write(r, REQUIREMENTS, TABLE.rstrip("\n")),
        ["--today", "2020-03-05"],
    ),
    "requirements-under-a-file": (
        lambda r: (
            all_three(r),
            (r / "docs").rename(r / "docs-gone"),
            write(r, "docs", "a file, not a folder\n"),
        ),
        ["--today", "2021-06-01"],
    ),
    "topics-missing": (
        lambda r: (all_three(r), (r / "topics.yaml").unlink()),
        ["--today", "2021-06-01"],
    ),
    "topics-list": (
        lambda r: (all_three(r), write(r, "topics.yaml", "- a\n- b\n")),
        ["--today", "2021-06-01"],
    ),
    "topics-without-llm": (
        lambda r: (all_three(r), write(r, "topics.yaml", "computing: {}\n")),
        ["--today", "2021-06-01"],
    ),
    "topics-not-utf8": (
        lambda r: (all_three(r), write(r, "topics.yaml", b"a: \xff\n")),
        ["--today", "2021-06-01"],
    ),
    "topics-empty-file": (
        lambda r: (all_three(r), write(r, "topics.yaml", "")),
        ["--today", "2021-06-01"],
    ),
    "non-text-topic-id": (
        lambda r: (all_three(r), write(r, "topics.yaml", "llm: {}\n3: {}\n")),
        ["--today", "2021-06-01"],
    ),
}

# name -> (mutation, arguments, environment); each one holds something the binary leaves to Python.
DEFERRED: dict[str, tuple[Callable[[Path], object], list[str], dict[str, str]]] = {
    "help": (all_three, ["--help"], {}),
    "short-help": (all_three, ["-h"], {}),
    "unknown-option": (all_three, ["--bogus"], {}),
    "positional": (all_three, ["extra"], {}),
    "bare-double-dash": (all_three, ["--"], {}),
    "missing-value": (all_three, ["--today"], {}),
    "not-a-date": (all_three, ["--today", "tomorrow"], {}),
    "impossible-date": (all_three, ["--today", "2021-02-30"], {}),
    "year-zero": (all_three, ["--today", "0000-01-01"], {}),
    "short-form-date": (all_three, ["--today", "2021-6-1"], {}),
    "compact-date": (all_three, ["--today", "20210601"], {}),
    "week-date": (all_three, ["--today", "2021-W01-1"], {}),
    "empty-date": (all_three, ["--today", ""], {}),
    "non-ascii-digits": (all_three, ["--today", "٢021-06-01"], {}),
}


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


def hub(tmp_path: Path, mutate: Callable[[Path], object]) -> Path:
    root = tmp_path / "hub"
    shutil.copytree(FIXTURE, root)
    shutil.copytree(PACKAGE / "templates", root / "templates")
    (root / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8", newline="\n")
    mutate(root)
    return root


def snapshot(*folders: Path) -> list[tuple[str, str, bytes | None]]:
    """Every file and folder below `folders`, with the bytes of the files."""
    found = []
    for folder in folders:
        for path in sorted(folder.rglob("*")):
            data = path.read_bytes() if path.is_file() else None
            found.append((str(path), "file" if path.is_file() else "folder", data))
    return found


def run(command, root, data, args, env):
    done = subprocess.run(
        [*command, "--root", str(root), "review", *args],
        capture_output=True,
        env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
        | {"MEM_DATA": str(data), "PYTHONUTF8": "1"}
        | env,
        cwd=root,
        check=False,
        timeout=120,
    )
    log = data / "usage" / "log.jsonl"
    entries = [json.loads(x) for x in log.read_text("utf-8").splitlines()] if log.is_file() else []
    return (
        done.returncode,
        done.stdout.decode("utf-8", "surrogateescape"),
        done.stderr.decode("utf-8", "surrogateescape"),
        entries,
    )


def same(commands, where, args, via, *, env=None):
    tmp_path, mutate = where
    root = hub(tmp_path, mutate)
    results = {
        name: run(commands[name], root, tmp_path / f"data-{name}", args, env or {})
        for name in ("python", via)
    }
    assert_same_outcome(["review", *args], results[via], results["python"])
    return results["python"]


@pytest.mark.parametrize("name", list(NATIVE))
def test_native_review_prints_what_python_prints(name, commands, tmp_path):
    mutate, args = NATIVE[name]
    same(commands, (tmp_path, mutate), args, "lone")


def test_the_three_kinds_come_in_a_fixed_order(commands, tmp_path):
    code, out, err, _ = same(commands, (tmp_path, all_three), ["--today", "2021-06-01"], "lone")
    assert (code, err) == (0, "")
    kinds = [line.split(": ")[1].split(":")[0] for line in out.splitlines()]
    assert kinds[-2:] == ["re-test", "re-read"]
    assert out.splitlines()[0].startswith(f"{REQUIREMENTS}:")
    assert "C-1 due for review since 2020-03-04: Due early" in out
    assert "C-5 due" in out
    assert "C-2" not in out


def test_nothing_due_prints_nothing(commands, tmp_path):
    assert same(commands, (tmp_path, lambda r: None), ["--today", "2026-11-08"], "lone")[:3] == (
        0,
        "",
        "",
    )


@pytest.mark.parametrize(
    "env",
    [
        {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2021-06-01"},
        {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2019-01-01"},
        {"MEM_TEST_CLOCK": "1", "MEM_TODAY": ""},
        {"MEM_TODAY": "2019-01-01"},
    ],
    ids=["pinned-late", "pinned-early", "pin-empty", "pin-without-the-gate"],
)
@pytest.mark.parametrize("args", [[], ["--today", "2020-03-05"]], ids=["pin", "option-over-pin"])
def test_a_pinned_clock_is_the_day_unless_the_option_names_one(env, args, commands, tmp_path):
    same(commands, (tmp_path, all_three), args, "lone", env=env)


def test_a_sandboxed_session_is_answered_as_python_answers(commands, tmp_path):
    same(
        commands, (tmp_path, all_three), ["--today", "2021-06-01"], "lone", env={"MEM_SANDBOX": "1"}
    )


REPEATED_OR_ODD = {
    "twice": (all_three, ["--today", "2021-06-01", "--today", "2021-06-02"], {}),
}


@pytest.mark.parametrize("name", list(REPEATED_OR_ODD))
def test_a_repeated_or_odd_value_is_answered_without_writing(name, commands, tmp_path):
    mutate, args, env = REPEATED_OR_ODD[name]
    root = hub(tmp_path / "lone", mutate)
    data = tmp_path / "lone" / "data"
    data.mkdir(parents=True)
    before = snapshot(root, data)
    code, out, err, _ = run(commands["lone"], root, data, args, env)
    assert snapshot(root, data) == before
    if name == "min-non-ascii-digits":  # nobody types it: refused, where Python reads it
        assert (code, out) == (2, "") and "--min" in err
        return
    python_root = hub(tmp_path / "python", mutate)
    python = run(commands["python"], python_root, tmp_path / "python" / "data", args, env)
    assert (code, out) == (python[0], python[1])


@pytest.mark.parametrize("name", list(DEFERRED))
def test_a_call_python_judges_is_handed_over_and_writes_nothing(name, commands, tmp_path):
    mutate, args, env = DEFERRED[name]
    root = hub(tmp_path / "both", mutate)
    data = tmp_path / "both" / "data-rust"
    data.mkdir(parents=True)
    before = snapshot(root, data)
    handed = run(commands["rust"], root, data, args, env)
    assert snapshot(root, data) == before
    python_root = hub(tmp_path / "python", mutate)
    python = run(commands["python"], python_root, tmp_path / "python" / "data", args, env)
    assert_same_outcome(["review", *args], handed, python)
    lone_root = hub(tmp_path / "lone", mutate)
    lone_data = tmp_path / "lone" / "data"
    lone_data.mkdir(parents=True)
    before = snapshot(lone_root, lone_data)
    code, _, err, _ = run(commands["lone"], lone_root, lone_data, args, env)
    assert handed_over(["review", *args], code, err)
    assert snapshot(lone_root, lone_data) == before


@pytest.mark.parametrize("topics", ["a: [\n", "llm: {}\nllm: {}\n"], ids=["yaml-error", "twice"])
def test_unusable_topics_do_not_stop_the_review(topics, commands, tmp_path):
    root = hub(tmp_path, lambda r: (all_three(r), write(r, "topics.yaml", topics)))
    code, _, err, _ = run(commands["lone"], root, tmp_path / "data", ["--today", "2021-06-01"], {})
    assert code == 0, err


@pytest.mark.skipif(os.name == "nt" or not hasattr(os, "geteuid"), reason="POSIX permissions")
def test_a_requirements_file_that_cannot_be_examined_is_named_and_left_out(commands, tmp_path):
    if os.geteuid() == 0:
        pytest.skip("root reads every folder")
    root = hub(tmp_path, all_three)
    (root / "docs").chmod(0)
    try:
        code, out, err, _ = run(
            commands["lone"], root, tmp_path / "data", ["--today", "2021-06-01"], {}
        )
    finally:
        (root / "docs").chmod(0o755)
    assert code == 0 and "docs/requirements.md cannot be read" in err, (code, err)
    _, whole, _, _ = run(commands["lone"], root, tmp_path / "data", ["--today", "2021-06-01"], {})
    left = [line for line in whole.splitlines() if not line.startswith("docs/requirements.md")]
    assert left and out.splitlines() == left


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="a name that is not UTF-8")
def test_a_note_name_that_is_not_utf8_is_listed(commands, tmp_path):
    root = hub(tmp_path, all_three)
    odd = root / "knowledge/computing" / os.fsdecode(b"bad\xff.md")
    odd.write_text((root / KNOW).read_text(encoding="utf-8"), encoding="utf-8")
    code, out, _, _ = run(commands["lone"], root, tmp_path / "data", ["--today", "2021-06-01"], {})
    assert code == 0 and "bad\ufffd.md" in out


@pytest.mark.skipif(sys.platform == "win32", reason="argv and environment are text on Windows")
def test_an_argument_that_is_not_text_is_refused_and_such_a_variable_is_ignored(commands, tmp_path):
    root = hub(tmp_path, all_three)
    for extra_args, extra_env in (
        (["--today", os.fsdecode(b"2021-06-01\xff")], {}),
        ([], {"MEM_ODD": os.fsdecode(b"\xff")}),
    ):
        outcomes = []
        for name in ("python", "rust", "lone"):
            env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
            env |= {"MEM_DATA": str(tmp_path / f"data-{name}"), "PYTHONUTF8": "1"}
            env |= extra_env
            done = subprocess.run(
                [*commands[name], "--root", str(root), "review", *extra_args],
                capture_output=True,
                env=env,
                check=False,
                timeout=120,
            )
            outcomes.append((done.returncode, done.stdout, done.stderr))
        assert len({outcome[:2] for outcome in outcomes}) == 1, outcomes
        if extra_env:  # a variable no command needs is ignored
            assert outcomes[2][:2] == outcomes[0][:2]
        else:
            assert outcomes[2][0] != 0
            assert b"usage: mem" in outcomes[2][2]


def test_a_missing_store_is_handed_over(commands, tmp_path):
    results = {
        name: subprocess.run(
            [*commands[name], "--root", str(tmp_path / "none"), "review"],
            capture_output=True,
            text=True,
            env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")},
            check=False,
            timeout=120,
        )
        for name in ("python", "rust")
    }
    assert results["rust"].returncode == results["python"].returncode == 2
    assert results["rust"].stderr == results["python"].stderr


def test_a_store_without_a_marker_is_read_natively(commands, tmp_path):
    def unmark(root: Path) -> None:
        (root / "mem-store.yaml").unlink()

    same(commands, (tmp_path, unmark), [], "lone")
