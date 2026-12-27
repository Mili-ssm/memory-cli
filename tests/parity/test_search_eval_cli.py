"""Differential test of the native `mem search-eval` against the Python launcher (Task 12se of the Rust port plan).

Each case mutates a copy of the valid fixture hub, then runs `mem --root HUB search-eval [ARGS]` with the Rust binary
and with `mem-py` and compares exit code, stdout, stderr and the usage log. A native case runs the binary with no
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
EVAL = "docs/search-eval.md"
HEAD = "| Query | Expected notes |\n| --- | --- |\n"
LIT = "[a](../literature/computing/2017-vaswani-attention.md)"
KNOW = "[k](../knowledge/computing/attention-replaces-recurrence.md)"
HIT = f"| vaswani attention | {LIT} |\n"
MISS = f"| zzzunknown | {KNOW} |\n"


def write(root: Path, rel: str, text: str | bytes) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))


def table(*rows: str, head: str = HEAD) -> Callable[[Path], None]:
    return lambda root: write(root, EVAL, head + "".join(rows))


def note(root: Path, name: str, claim: str, body: str) -> str:
    rel = f"knowledge/computing/{name}.md"
    write(
        root,
        rel,
        f"---\nclaim: {claim}\ntopics: [computing]\nconfidence: low\norigin: experience\n"
        f"updated: 2026-11-07\n---\n\n## Claim\n\n{body}\n",
    )
    return rel


def weak_ranking(root: Path) -> None:
    """Every query is found, but low: recall 1.00 and a mean reciprocal rank under the trigger."""
    for i in range(3):
        note(root, f"zzz-mrr-{i}", f"Zzzmrrword zzzmrrword zzzmrrword {i}", "zzzmrrword " * 3)
    weak = note(root, "zzz-mrr-weak", "Weak note", "zzzmrrword " + "filler " * 40)
    write(root, EVAL, HEAD + f"| zzzmrrword | [w](../{weak}) |\n")


def many_rows(root: Path) -> None:
    """Eight expected notes of which one is found at the top: recall 0.125 and a tie at two decimals."""
    rows = "".join(f"| zzzunknown{i} | {KNOW} |\n" for i in range(7))
    write(root, EVAL, HEAD + HIT + rows)


def two_ranks(root: Path) -> None:
    """One query that expects the note found at rank 1 and the one found lower, for a sum of two reciprocals."""
    for i in range(2):
        note(root, f"zzz-rank-{i}", f"Zzzrank zzzrank {i}", "zzzrank " * (3 - i))
    second = f"[b](../{note(root, 'zzz-rank-b', 'Other', 'zzzrank')})"
    write(root, EVAL, HEAD + f"| zzzrank | {second}, [c](../knowledge/computing/zzz-rank-1.md) |\n")


def with_both(root: Path) -> None:
    table(HIT, MISS)(root)


# name -> (mutation of a fresh copy of the valid hub, arguments); every one of these runs natively.
NATIVE: dict[str, tuple[Callable[[Path], object], list[str]]] = {
    "hit": (table(HIT), []),
    "hit-and-miss": (with_both, []),
    "no-file": (lambda r: None, []),
    "empty-table": (table(), []),
    "no-table": (lambda r: write(r, EVAL, "# Nothing here\n"), []),
    "breach-recall": (table(MISS), []),
    "breach-mrr-alone": (weak_ranking, []),
    "recall-tie": (many_rows, []),
    "min-abbreviated": (with_both, ["--mi", "0.5"]),
    "min-equals-form": (with_both, ["--min=0.5"]),
    "min-negative": (with_both, ["--min", "-1"]),
    "min-negative-equals-form": (with_both, ["--min=-1"]),
    "two-ranks": (two_ranks, []),
    "min-met": (with_both, ["--min", "0.5"]),
    "min-missed": (with_both, ["--min", "0.9"]),
    "min-zero": (table(MISS), ["--min", "0"]),
    "min-above-one": (table(HIT), ["--min", "1.5"]),
    "min-point-form": (with_both, ["--min", ".5"]),
    "min-trailing-point": (with_both, ["--min", "1."]),
    "min-long-zeros": (with_both, ["--min", "0.50000"]),
    "min-over-mrr-breach": (weak_ranking, ["--min", "0.5"]),
    "min-without-file": (lambda r: None, ["--min", "0.5"]),
    "only-the-query-table": (
        lambda r: write(
            r,
            EVAL,
            "| Cause | Meaning |\n| --- | --- |\n| zzzother | "
            + KNOW
            + " |\n\n"
            + HEAD
            + HIT
            + MISS,
        ),
        [],
    ),
    "indented-rows": (
        lambda r: write(r, EVAL, "  " + HEAD.replace("\n| ", "\n  | ") + "  " + HIT),
        [],
    ),
    "query-in-backticks": (table(f"| `vaswani attention` | {LIT} |\n"), []),
    "query-without-words": (table(f"| !!! | {LIT} |\n"), []),
    "non-ascii-query": (table(f"| Vaswáni attention | {LIT} |\n"), []),
    "anchor-and-dots": (
        table(
            "| vaswani | [a](.././../docs/../literature/computing/2017-vaswani-attention.md#top) |\n"
        ),
        [],
    ),
    "row-with-no-link": (table("| vaswani | none |\n"), []),
    "row-with-two-links": (table(f"| vaswani attention | {LIT}, {KNOW} |\n"), []),
    "same-note-twice": (table(HIT, HIT), []),
    "three-cell-row": (table("| vaswani | a | b |\n", HIT), []),
    "separator-row-only-in-first-cell": (table("| :-- | " + LIT + " |\n", HIT), []),
    "crlf-table": (lambda r: write(r, EVAL, (HEAD + HIT + MISS).replace("\n", "\r\n")), []),
    "lone-cr-table": (lambda r: write(r, EVAL, (HEAD + HIT + MISS).replace("\n", "\r")), []),
    "form-feed-line": (lambda r: write(r, EVAL, HEAD + "\x0c" + HIT + MISS), []),
    "no-final-newline": (lambda r: write(r, EVAL, (HEAD + HIT).rstrip("\n")), []),
    "eval-is-a-folder": (lambda r: (r / EVAL).mkdir(parents=True), []),
    "broken-frontmatter": (
        lambda r: (table(HIT)(r), write(r, "knowledge/computing/broken.md", "no frontmatter\n")),
        [],
    ),
    "frontmatter-not-a-mapping": (
        lambda r: (table(HIT)(r), write(r, "knowledge/computing/list.md", "---\n- a\n---\n")),
        [],
    ),
    "topics-without-llm": (
        lambda r: (table(HIT)(r), write(r, "topics.yaml", "computing: {}\n")),
        [],
    ),
    "topics-list": (lambda r: (table(HIT)(r), write(r, "topics.yaml", "- a\n- b\n")), []),
    "topics-missing": (lambda r: (table(HIT)(r), (r / "topics.yaml").unlink()), []),
    "yaml-error-in-note": (
        lambda r: (table(HIT)(r), write(r, "knowledge/computing/torn.md", "---\nclaim: [\n---\n")),
        [],
    ),
    "yaml-error-in-topics": (
        lambda r: (table(HIT)(r), write(r, "topics.yaml", "a: [\n")),
        [],
    ),
    "note-not-utf8": (
        lambda r: (
            table(HIT)(r),
            write(r, "knowledge/computing/latin.md", b"---\nclaim: \xff\n---\n"),
        ),
        [],
    ),
    "topics-yaml-error-without-file": (
        lambda r: write(r, "topics.yaml", "a: [\n"),
        [],
    ),
}

if sys.platform.startswith("linux"):  # other file systems refuse a name that is not UTF-8
    NATIVE["non-utf8-note-name"] = (
        lambda r: (
            table(HIT)(r),
            (r / "knowledge/computing" / os.fsdecode(b"bad\xff.md")).write_text(
                (r / "knowledge/computing/attention-replaces-recurrence.md").read_text("utf-8"),
                encoding="utf-8",
            ),
        ),
        [],
    )

# name -> (mutation, arguments, environment); each one holds something the binary leaves to Python.
DEFERRED: dict[str, tuple[Callable[[Path], object], list[str], dict[str, str]]] = {
    "help": (with_both, ["--help"], {}),
    "short-help": (with_both, ["-h"], {}),
    "unknown-option": (with_both, ["--bogus"], {}),
    "positional": (with_both, ["extra"], {}),
    "bare-double-dash": (with_both, ["--"], {}),
    "min-missing-value": (with_both, ["--min"], {}),
    "min-not-a-number": (with_both, ["--min", "high"], {}),
    "min-two-points": (with_both, ["--min", "0.5.1"], {}),
    "min-only-a-point": (with_both, ["--min", "."], {}),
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
        [*command, "--root", str(root), "search-eval", *args],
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
    assert_same_outcome(["search-eval", *args], results[via], results["python"])
    return results["python"]


@pytest.mark.parametrize("name", list(NATIVE))
def test_native_search_eval_prints_what_python_prints(name, commands, tmp_path):
    mutate, args = NATIVE[name]
    same(commands, (tmp_path, mutate), args, "lone")


@pytest.mark.parametrize(
    "value",
    ["nan", "inf", "5e-1", "0_5", " 0.5 "],
    ids=["nan", "inf", "exponent", "underscore", "spaces"],
)
def test_every_number_float_reads_is_a_minimum(value, commands, tmp_path):
    same(commands, (tmp_path, with_both), ["--min", value], "lone")


def test_a_hit_and_a_miss_are_measured(commands, tmp_path):
    code, out, err, log = same(commands, (tmp_path, with_both), [], "lone")
    assert code == 1
    assert out.splitlines()[-2:] == ["recall@10: 0.50 (1/2)", "MRR@10: 0.500"]
    assert out.splitlines()[0].startswith(f"{EVAL}:4: missed knowledge/computing/")
    assert "below the revisit trigger" in err
    assert log == []


def test_an_mrr_breach_alone_exits_1(commands, tmp_path):
    code, out, err, _ = same(commands, (tmp_path, weak_ranking), [], "lone")
    assert code == 1
    assert "recall@10: 1.00 (1/1)" in out
    assert "below the revisit trigger" in err


def test_without_the_file_it_is_a_note_and_exit_0(commands, tmp_path):
    code, out, err = same(commands, (tmp_path, lambda r: None), [], "lone")[:3]
    assert (code, out, err.replace("\r\n", "\n")) == (0, "", f"mem: {EVAL} not found\n")


@pytest.mark.parametrize(
    "env", [{"MEM_SANDBOX": "1"}, {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2020-01-01"}]
)
def test_the_sandbox_and_the_clock_change_nothing(env, commands, tmp_path):
    same(commands, (tmp_path, with_both), [], "lone", env=env)


REPEATED_OR_ODD = {
    "min-twice": (with_both, ["--min", "0.5", "--min", "0.6"], {}),
    "min-non-ascii-digits": (with_both, ["--min", "\u0660.5"], {}),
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
    assert_same_outcome(["search-eval", *args], handed, python)
    lone_root = hub(tmp_path / "lone", mutate)
    lone_data = tmp_path / "lone" / "data"
    lone_data.mkdir(parents=True)
    before = snapshot(lone_root, lone_data)
    code, _, err, _ = run(commands["lone"], lone_root, lone_data, args, env)
    assert handed_over(["search-eval", *args], code, err)
    assert snapshot(lone_root, lone_data) == before


def test_a_table_that_is_not_utf8_is_handed_over_and_writes_nothing(commands, tmp_path):
    """Python dies with a traceback (its paths differ per launcher), so only the outcome is compared."""

    def mutate(root: Path) -> None:
        write(root, EVAL, HEAD.encode() + b"| \xff | x |\n")

    root = hub(tmp_path / "both", mutate)
    data = tmp_path / "both" / "data-rust"
    data.mkdir(parents=True)
    before = snapshot(root, data)
    handed = run(commands["rust"], root, data, [], {})
    assert snapshot(root, data) == before
    python = run(
        commands["python"], hub(tmp_path / "python", mutate), tmp_path / "python" / "d", [], {}
    )
    assert (handed[0], handed[1]) == (python[0], python[1]) == (1, "")
    assert "UnicodeDecodeError" in handed[2]
    lone = run(commands["lone"], root, data, [], {})
    assert lone[0] != 0
    assert "mem-py" in lone[2]
    assert snapshot(root, data) == before


@pytest.mark.skipif(sys.platform == "win32", reason="argv and environment are text on Windows")
def test_an_argument_that_is_not_text_is_refused_and_such_a_variable_is_ignored(commands, tmp_path):
    root = hub(tmp_path, with_both)
    for extra_args, extra_env in (
        (["--min", os.fsdecode(b"0.5\xff")], {}),
        ([], {"MEM_ODD": os.fsdecode(b"\xff")}),
    ):
        outcomes = []
        for name in ("python", "rust", "lone"):
            env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
            env |= {"MEM_DATA": str(tmp_path / f"data-{name}"), "PYTHONUTF8": "1"}
            env |= extra_env
            done = subprocess.run(
                [*commands[name], "--root", str(root), "search-eval", *extra_args],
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
            [*commands[name], "--root", str(tmp_path / "none"), "search-eval"],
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
    same(
        commands, (tmp_path, lambda r: (table(HIT)(r), (r / "mem-store.yaml").unlink())), [], "lone"
    )
