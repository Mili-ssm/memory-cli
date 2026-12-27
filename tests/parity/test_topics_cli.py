"""Differential test of the native `mem topics` against the Python launcher (Task 12 of the Rust port plan).

Each case builds a small store, then runs `mem --root STORE topics [ID]` with the Rust binary and with `mem-py` and
compares exit code, stdout, stderr and the usage log. A native case runs the binary with no `mem-py` beside it, so a
deferral fails it; a deferred case runs with `mem-py` beside it (same output as Python), and on the lone binary must
fail with the hand-over message, with no file or folder created or changed. Skipped when the Rust binary or the
`mem-py` launcher is missing.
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

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
TOPICS = (
    "zeta: {}\n"
    "alpha: {description: Domain}\n"
    "beta: {parent: alpha}\n"
    "gamma: {parent: beta}\n"
    "delta: {parent: alpha}\n"
    "loose: {parent: nowhere}\n"
    "ring-a: {parent: ring-b}\n"
    "ring-b: {parent: ring-a}\n"
    "self: {parent: self}\n"
    "text-parent: {parent: 3}\n"
)


def note(claim: str, topics: str) -> str:
    return (
        f"---\nclaim: {claim}\ntopics: {topics}\nconfidence: low\nlevel: basic\norigin: experience\n"
        "updated: 2026-11-07\n---\n\n## Claim\n\nx\n"
    )


def write(root: Path, rel: str, text: str | bytes) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))


def notes(root: Path) -> None:
    write(root, "knowledge/alpha/one.md", note("One", "[gamma, beta, alpha]"))
    write(root, "knowledge/alpha/two.md", note("Two", "[delta, gamma, gamma, nonesuch, 3]"))
    write(root, "knowledge/zeta/three.md", note("Three", "[zeta, ring-a]"))
    write(
        root,
        "knowledge/zeta/superseded.md",
        note("Old", "[zeta]").replace("---\n\n", "superseded_by: three\n---\n\n", 1),
    )
    write(
        root,
        "literature/alpha/2020-x-paper.md",
        "---\ntitle: Paper\ntopics: [beta]\nyear: 2020\nkind: paper\n---\n## TL;DR\n\nx\n",
    )
    write(root, "knowledge/alpha/not-a-list.md", note("Plain", "alpha"))


def store(root: Path, topics: str | bytes | None = TOPICS, *, populated: bool = True) -> None:
    write(root, "mem-store.yaml", "format: 1\n")
    if topics is not None:
        write(root, "topics.yaml", topics)
    if populated:
        notes(root)


def broken_note(root: Path) -> None:
    store(root)
    write(root, "knowledge/alpha/broken.md", "no frontmatter\n")


# name -> (builds the store, arguments after `topics`); every one of these runs natively.
NATIVE: dict[str, tuple[Callable[[Path], object], list[str]]] = {
    "end-of-options": (store, ["--", "alpha"]),
    "nested-counts": (store, []),
    "empty-id-is-no-id": (store, [""]),
    "domain": (store, ["alpha"]),
    "inner-topic": (store, ["beta"]),
    "leaf": (store, ["gamma"]),
    "domain-without-children": (store, ["zeta"]),
    "orphan-parent": (store, ["loose"]),
    "cycle-member": (store, ["ring-a"]),
    "self-parent": (store, ["self"]),
    "unknown-id": (store, ["alpha-x"]),
    "unknown-id-with-close-ids": (store, ["gamma-ray"]),
    "unknown-id-no-close-ids": (store, ["qqq"]),
    "empty-topics-file": (lambda r: store(r, "{}\n"), []),
    "empty-topics-file-with-id": (lambda r: store(r, "{}\n"), ["a"]),
    "empty-store": (lambda r: store(r, "{}\n", populated=False), []),
    "no-notes": (lambda r: store(r, populated=False), []),
    "no-topics-file": (lambda r: store(r, None), []),
    "topics-not-a-mapping": (lambda r: store(r, "- a\n- b\n"), []),
    "topics-file-not-utf8": (lambda r: store(r, b"a: \xff\n"), []),
    "broken-frontmatter": (
        broken_note,
        [],
    ),
    "broken-frontmatter-with-id": (
        lambda r: (store(r), write(r, "knowledge/alpha/broken.md", "---\nclaim: x\n")),
        ["alpha"],
    ),
    "note-not-utf8": (
        lambda r: (store(r), write(r, "knowledge/alpha/binary.md", b"---\nclaim: \xff\n---\n")),
        [],
    ),
    "yaml-error-in-topics": (lambda r: store(r, "a: [\n"), []),
    "yaml-error-in-topics-mid-file": (lambda r: store(r, "a: {}\nb: [x\nc: {}\n"), []),
    "yaml-error-in-topics-with-id": (lambda r: store(r, "a: [\n"), ["a"]),
    "duplicate-topic": (lambda r: store(r, "a: {}\na: {}\n"), []),
    "yaml-error-in-note": (
        lambda r: (store(r), write(r, "knowledge/alpha/torn.md", "---\nclaim: [\n---\nbody\n")),
        [],
    ),
    "yaml-error-in-note-second-line": (
        lambda r: (
            store(r),
            write(r, "knowledge/alpha/torn.md", "---\nclaim: x\nkind: {a: [b\n---\nbody\n"),
        ),
        ["alpha"],
    ),
    "duplicate-key-in-note": (
        lambda r: (
            store(r),
            write(r, "knowledge/alpha/twice.md", "---\nclaim: a\nclaim: b\n---\n"),
        ),
        [],
    ),
    "non-ascii-unknown-id": (store, ["é"]),
    "non-ascii-unknown-id-with-close-ids": (
        lambda r: store(r, TOPICS + "bêta-x: {}\nÿ-gamma: {}\n"),
        ["BÊTA"],
    ),
    "non-ascii-unknown-id-contained": (lambda r: store(r, TOPICS + "xéy: {}\n"), ["É"]),
    "topic-ids-by-code-point": (
        lambda r: store(r, "b: {}\nB: {}\n_x: {}\na1: {parent: b}\nA1: {parent: b}\n"),
        [],
    ),
}

# name -> (builds the store, arguments, environment); each one holds something the binary leaves to Python.
DEFERRED: dict[str, tuple[Callable[[Path], object], list[str], dict[str, str]]] = {
    "non-text-topic-id": (lambda r: store(r, "computing: {}\n3: {}\n"), [], {}),
    "unknown-option": (store, ["--bogus"], {}),
    "two-ids": (store, ["alpha", "beta"], {}),
    "abbreviated-help": (store, ["--he"], {}),
    "negative-number-id": (store, ["-1"], {}),
}


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("topics-bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("topics-lone")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


def snapshot(root: Path) -> dict[str, bytes | None]:
    """Every file (its bytes) and folder (`None`) below `root`."""
    return {
        path.relative_to(root).as_posix(): path.read_bytes() if path.is_file() else None
        for path in sorted(root.rglob("*"))
    }


def run(command: list[str], root: Path, data: Path, args: list[str], env: dict[str, str]):
    done = subprocess.run(
        [*command, "--root", str(root), "topics", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="surrogateescape",
        env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
        | {"MEM_DATA": str(data), "PYTHONUTF8": "1"}
        | env,
        cwd=root,
        check=False,
        timeout=120,
    )
    log = data / "usage" / "log.jsonl"
    entries = [json.loads(x) for x in log.read_text("utf-8").splitlines()] if log.is_file() else []
    for entry in entries:
        entry.pop("t", None)
    return done.returncode, done.stdout, done.stderr, entries


def build(tmp_path: Path, make: Callable[[Path], object]) -> Path:
    root = tmp_path / "hub"
    root.mkdir(parents=True)
    make(root)
    return root


def same(commands, where, args, via, env=None):
    tmp_path, make = where
    root = build(tmp_path, make)
    results = {
        name: run(commands[name], root, tmp_path / f"data-{name}", args, env or {})
        for name in ("python", via)
    }
    assert_same_outcome(["topics", *args], results[via], results["python"])
    return results["python"]


@pytest.mark.parametrize("name", list(NATIVE))
def test_native_topics_prints_what_python_prints(name, commands, tmp_path):
    make, args = NATIVE[name]
    same(commands, (tmp_path, make), args, "lone")


def test_the_tree_nests_counts_and_filters_as_documented(commands, tmp_path):
    _, out, err, _ = same(commands, (tmp_path / "all", store), [], "lone")
    assert out.splitlines() == [
        "alpha\t3",
        "  beta\t3",
        "    gamma\t2",
        "  delta\t1",
        "zeta\t1",
    ]
    assert not err
    sub = same(commands, (tmp_path / "sub", store), ["beta"], "lone")
    assert sub[1].splitlines() == ["beta\t3", "  gamma\t2"]


def test_an_unknown_id_and_a_broken_note_are_reported_as_python_does(commands, tmp_path):
    code, out, err, _ = same(commands, (tmp_path / "unknown", store), ["qqq"], "lone")
    assert (code, out) == (1, "")
    assert err.startswith("mem: cannot find: unknown topic qqq: ")
    code, _, err, _ = same(commands, (tmp_path / "broken", broken_note), [], "lone")
    assert code == 0
    assert (
        err
        == "mem: skipping knowledge/alpha/broken.md: missing frontmatter block (file must start with '---')\n"
    )


def test_a_sandboxed_session_is_answered_as_python_answers(commands, tmp_path):
    same(commands, (tmp_path, store), [], "lone", {"MEM_SANDBOX": "1"})


@pytest.mark.parametrize("name", list(DEFERRED))
def test_a_call_python_must_answer_is_handed_over_before_any_write(name, commands, tmp_path):
    make, args, env = DEFERRED[name]
    same(commands, (tmp_path / "both", make), args, "rust", env)
    root = build(tmp_path / "lone", make)
    before = snapshot(root)
    code, _, err, _ = run(commands["lone"], root, tmp_path / "lone-data", args, env)
    assert handed_over(["topics", *args], code, err)
    assert snapshot(root) == before
    assert not (tmp_path / "lone-data").exists()


@pytest.mark.skipif(
    sys.platform == "win32" or (hasattr(os, "geteuid") and os.geteuid() == 0),
    reason="a folder cannot be made unsearchable here (Windows, or root)",
)
def test_a_note_folder_that_cannot_be_searched_is_handed_over(commands, tmp_path):
    # Python 3.12 raises on the failed stat of a note (`mem: cannot find: [Errno ...]`); the binary leaves it to Python.
    def unsearchable(root: Path) -> None:
        store(root)
        (root / "knowledge" / "alpha").chmod(0o444)

    folder = tmp_path / "lone" / "hub" / "knowledge" / "alpha"
    try:
        same(commands, (tmp_path / "both", unsearchable), [], "rust")
        root = build(tmp_path / "lone", unsearchable)
        folder.chmod(0o755)
        before = snapshot(root)
        folder.chmod(0o444)
        code, _, err, _ = run(commands["lone"], root, tmp_path / "lone-data", [], {})
        assert code != 0
        assert "mem-py" in err
        folder.chmod(0o755)
        assert snapshot(root) == before
    finally:
        for hidden in tmp_path.glob("*/hub/knowledge/alpha"):
            hidden.chmod(0o755)


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="other systems refuse the bytes")
def test_a_non_text_argument_is_refused_and_such_a_variable_is_ignored(commands, tmp_path):
    root = build(tmp_path, store)
    before = snapshot(root)
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    for extra_env, args in (({os.fsdecode(b"X\xff"): "1"}, []), ({}, [os.fsdecode(b"a\xff")])):
        done = subprocess.run(
            [*commands["lone"], "--root", str(root), "topics", *args],
            capture_output=True,
            env=environment | extra_env | {"MEM_DATA": str(tmp_path / "d")},
            cwd=root,
            check=False,
            timeout=120,
        )
        if extra_env:  # a variable no command needs is ignored
            assert done.returncode == 0, done.stderr
        else:
            assert done.returncode == 2
            assert b"cannot be read" in done.stderr
    assert snapshot(root) == before


def test_help_is_printed_natively_and_the_same_with_mem_py_beside(commands, tmp_path):
    root = build(tmp_path, store)
    lone = run(commands["lone"], root, tmp_path / "d1", ["--help"], {})
    assert lone[0] == 0
    assert "print only this topic's subtree" in lone[1]
    assert not lone[2]
    assert run(commands["rust"], root, tmp_path / "d2", ["--help"], {}) == lone


def test_a_missing_store_is_handed_over(commands, tmp_path):
    results = {
        name: subprocess.run(
            [*commands[name], "--root", str(tmp_path / "none"), "topics"],
            capture_output=True,
            text=True,
            env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")},
            check=False,
            timeout=120,
        )
        for name in ("python", "rust")
    }
    assert results["rust"].returncode == results["python"].returncode != 0
    assert results["rust"].stdout == results["python"].stdout
    assert results["rust"].stderr == results["python"].stderr
    assert not (tmp_path / "none").exists()
