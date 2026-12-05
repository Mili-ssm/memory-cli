"""Differential test of the Rust record loaders against the engine's own (Task 7 of the Rust port plan).

The hidden `mem __load-memories [--scope S] DIR...` and `mem __load-notes ROOT` entries print the canonical JSON of
what `mem-core` loads; the same shape comes from `memories.parse.load_memories` and `notes.note.discover_notes`.
Both must agree on the parity corpus and on targeted broken records. Skipped when the Rust binary cannot be built or
found (`MEM_RUST_BIN`).

Two error texts cannot be shared: a YAML failure names PyYAML's exception and wording (the Rust side says
`YAMLError`, and a note's error line is not tracked), so both sides are cut there; `yaml_stage_failed` decides
from the engine's own steps which Python errors those are.
"""

from __future__ import annotations

import dataclasses
import datetime
import json
import os
import random
import re
import subprocess
import sys
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import frontmatter
from memory_cli.core.yaml_load import safe_load
from memory_cli.memories import parse as memory_parse
from memory_cli.notes import note as note_module
from parity import corpus, yaml_canon

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

YAML_ERROR = "YAMLError"
# Python words a bad ISO date differently from version to version (3.12 to 3.15): both sides are cut to the status.
DATE_ERROR = re.compile(r"^ValueError: (Invalid isoformat string.*|(year|month|day)\b.*)$")
DATE_ERROR_TEXT = "ValueError: not an ISO date"
NOTE_YAML_ERROR = "invalid YAML in frontmatter"
WINDOWS = sys.platform == "win32"


@pytest.fixture(scope="module")
def run_rust(mem_binary):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}

    def run(*args: object) -> Any:
        done = subprocess.run(
            [str(mem_binary), *map(str, args)],
            capture_output=True,
            env=environment,
            check=False,
            timeout=120,
        )
        assert done.returncode == 0, done.stderr.decode()
        return json.loads(done.stdout)

    return run


# --- the Python side ---------------------------------------------------------------------------------------


def yaml_stage_failed(path: Path) -> bool:
    """The engine's own steps up to the YAML load fail with something other than the checks after it."""
    try:
        parts = frontmatter.split(path.read_bytes().decode("utf-8"))
        if parts is not None:
            safe_load(parts.head)
    except (UnicodeDecodeError, OSError):
        return False
    except Exception:  # ruff: ignore[blind-except] - any PyYAML failure, as `_parse` treats them
        return True
    return False


def memory_dict(memory: Any) -> dict[str, Any]:
    record = dataclasses.asdict(memory)
    for name in ("path", "from_repository"):
        del record[name]
    for key, value in record.items():
        if isinstance(value, datetime.date):
            record[key] = value.isoformat()
    record["observed"] = str(record["observed"])
    if memory.error and yaml_stage_failed(memory.path):
        record["error"] = YAML_ERROR
    return cut_date_error(record)


def cut_date_error(record: dict[str, Any]) -> dict[str, Any]:
    if record["error"] and DATE_ERROR.match(record["error"]):
        record["error"] = DATE_ERROR_TEXT
    return record


def python_memories(folders: list[Path], scope: str) -> list[dict[str, Any]]:
    return [memory_dict(m) for f in folders for m in memory_parse.load_memories(f, scope)]


def rust_memories(run_rust, folders: list[Path], scope: str) -> list[dict[str, Any]]:
    records = run_rust("__load-memories", "--scope", scope, *folders)
    for record in records:
        if record["error"] and record["error"].startswith(f"{YAML_ERROR}:"):
            record["error"] = YAML_ERROR
    return [cut_date_error(r) for r in records]


def note_dict(note: Any) -> dict[str, Any]:
    record = {
        "type": note.type,
        "rel": note.rel,
        "meta": yaml_canon.canonical(note.meta),
        "body": note.body,
        "body_line": note.body_line,
        "text": note.text,
        "error": note.error,
        "error_line": note.error_line,
    }
    return cut_yaml_error(record)


def cut_yaml_error(record: dict[str, Any]) -> dict[str, Any]:
    if record["error"] and record["error"].startswith(NOTE_YAML_ERROR):
        record["error"] = NOTE_YAML_ERROR
    return record


def python_notes(root: Path) -> list[dict[str, Any]]:
    return [note_dict(n) for n in note_module.discover_notes(root)]


def same(rust: list[dict[str, Any]], python: list[dict[str, Any]], key: str) -> None:
    assert [r[key] for r in rust] == [p[key] for p in python], "different records or order"
    for ours, theirs in zip(rust, python, strict=True):
        assert ours == theirs, f"{ours[key]}\nrust:   {ours}\npython: {theirs}"


# --- the corpus --------------------------------------------------------------------------------------------


@pytest.fixture(scope="module")
def store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("load-corpus") / "store"
    corpus.build(root)
    return root


@pytest.mark.parametrize("scope", ["global", "project"])
def test_corpus_memories_load_the_same(run_rust, store, scope):
    python = python_memories([store / "memories"], scope)
    assert len(python) > 40
    assert any(m["error"] for m in python)
    same(rust_memories(run_rust, [store / "memories"], scope), python, "handle")


def test_corpus_notes_load_the_same(run_rust, store):
    python = python_notes(store)
    assert len(python) > 20
    assert {n["type"] for n in python} == {"literature", "knowledge", "research"}
    assert any(n["error"] for n in python)
    same([cut_yaml_error(n) for n in run_rust("__load-notes", store)], python, "rel")


# --- targeted broken memories ------------------------------------------------------------------------------

OK = "kind: lesson\nclaim: A claim\n"
HEAD = {
    "bad-kind": "kind: nonsense\nclaim: x\n",
    "kind-missing": "claim: x\n",
    "kind-null": "kind:\nclaim: x\n",
    "kind-list": "kind: [a, 'b']\nclaim: x\n",
    "kind-dict": "kind: {a: 1}\nclaim: x\n",
    "kind-float": "kind: 1.5e-5\nclaim: x\n",
    "kind-date": "kind: 2026-01-01\nclaim: x\n",
    "kind-datetime": "kind: 2026-01-01 10:00:00\nclaim: x\n",
    "kind-datetime-utc": "kind: 2026-01-01T10:00:00.5Z\nclaim: x\n",
    "kind-datetime-offset": "kind: 2026-01-01 10:00:00 -05:30\nclaim: x\n",
    "kind-apostrophe": 'kind: "it\'s"\nclaim: x\n',
    "kind-both-quotes": 'kind: "it\'s \\"x\\""\nclaim: x\n',
    "kind-control": 'kind: "a\\tb\\u2028c\\x01"\nclaim: x\n',
    "kind-bool": "kind: yes\nclaim: x\n",
    "missing-claim": "kind: lesson\n",
    "blank-claim": "kind: lesson\nclaim: '  '\n",
    "int-claim": "kind: lesson\nclaim: 5\n",
    "claim-unicode-space": 'kind: lesson\nclaim: "\\x1c a claim \\u2003"\n',
    "observed-zero": OK + "observed: 0\n",
    "observed-bool": OK + "observed: true\n",
    "observed-text": OK + "observed: '2'\n",
    "observed-float": OK + "observed: 2.0\n",
    "observed-negative": OK + "observed: -3\n",
    "observed-null": OK + "observed:\n",
    "observed-big": OK + "observed: 123456789012345678901234567890\n",
    "observed-hex": OK + "observed: 0x10\n",
    "bad-status": OK + "status: gone\n",
    "status-null": OK + "status:\n",
    "status-ok": OK + "status: refuted\n",
    "bad-mark": OK + "valid_until_set: auto\n",
    "mark-manual": OK + "valid_until_set: manual\n",
    "context-list": OK + "context: [a]\n",
    "context-null": OK + "context:\n",
    "sources-text": OK + "sources: one\n",
    "sources-int": OK + "sources: [a, 2]\n",
    "sources-falsy": OK + "sources: 0\n",
    "sources-empty-text": OK + "sources: ''\n",
    "sources-false": OK + "sources: no\n",
    "sources-ok": OK + "sources: [a, b]\n",
    "created-datetime": OK + "created: 2026-01-01 10:00:00\n",
    "created-int": OK + "created: 5\n",
    "created-bad": OK + "created: 2026-02-30\n",
    "created-text": OK + "created: soon\n",
    "created-week": OK + "created: '2026-W50-5'\n",
    "created-bad-week": OK + "created: '2025-W53-1'\n",
    "created-compact": OK + "created: '20261205'\n",
    "created-digits": OK + "created: '\u0662\u0660\u0662\u0666-\u0661\u0662-\u0660\u0665'\n",
    "created-week-limit": OK + "created: '9999-W52-5'\nvalid_until: '9999-W52-6'\n",
    "created-max": OK + "created: '9999-12-31'\n",
    "created-null": OK + "created:\n",
    "valid-until-bad": OK + "valid_until: [1]\n",
    "valid-until-ok": OK + "valid_until: 2027-01-01\n",
    "enums-bad": OK + "origin: print\nreach: far\nweight: 3\ntriage: done\n",
    "enums-ok": OK + "origin: web\nreach: general\nweight: strong\ntriage: pending\n",
    "short-bad": OK + "short: ' padded'\n",
    "short-lines": OK + "short: 'a\\nb'\n",
    "short-sep": OK + 'short: "a\\u2028b"\n',
    "short-long": OK + "short: " + "x" * 121 + "\n",
    "short-edge": OK + "short: " + "é" * 120 + "\nshort_by: model\n",
    "short-by": OK + "short_by: human\n",
    "topic-bad": OK + "topic: Other\n",
    "topic-ok": OK + "topic: build tools\n",
    "topic-three": OK + "topic: a b c\n",
    "topic-long": OK + "topic: " + "a" * 25 + "\n",
    "topic-other": OK + "topic: other\n",
    "reason-pending": OK + "triage: pending\ntriage_reason: why\n",
    "reason-not-pending": OK + "triage_reason: why\n",
    "reason-long": OK + "triage: pending\ntriage_reason: " + "r" * 201 + "\n",
    "load-values": OK + "load: no\n",
    "load-index": OK + "load: index\n",
    "load-yes": OK + "load: yes\n",
    "load-zero": OK + "load: 0\n",
    "load-quoted": OK + "load: 'no'\n",
    "promote-no": OK + "promote: no\n",
    "promote-zero": OK + "promote: 0\n",
    "promote-zero-float": OK + "promote: 0.0\n",
    "promote-done": OK + "promote: done\n",
    "promote-bad": OK + "promote: yes\n",
    "superseded-int": OK + "superseded_by: 5\n",
    "superseded-float": OK + "superseded_by: 1.5\n",
    "superseded-date": OK + "superseded_by: 2026-01-01\n",
    "superseded-datetime": OK + "superseded_by: 2026-01-01 10:00:00 +01:00\n",
    "superseded-list": OK + "superseded_by: [a, 1, {b: c}]\n",
    "superseded-falsy": OK + "superseded_by: 0\n",
    "general-blank": OK + "general: ' '\n",
    "moved": OK + "moved_to: p/m:a\nmoved_from: 5\nmoved_on: 2026-01-01\n",
    "distinct-mixed": OK + "distinct_from: [a, 2, null, 1.5, yes, 2026-01-01, [x]]\n",
    "distinct-scalar": OK + "distinct_from: a\n",
    "log-mixed": OK
    + "log:\n  - 2026-12-05 session s1 worked\n  - bad\n  - 5\n  - 2026-12-05 session S1 failed\n"
    + "  - 2026-12-05 session s1 project k seen\n  - 2026-13-05 session s1 seen\n  - 2026-12-04 session a-b c seen\n",
    "versions-mixed": OK
    + "versions:\n  - 2026-12-05 Newer one\n  - 2026-11-01 Older one\n  - 2026-12-05\n  - 7\n"
    + "  - 2026-W50-5 Weekly\n  - 2026-11-01  padded\n",
    "lenient-dates": OK
    + "last_observed: nonsense\nrefuted: 2026-01-01 10:00:00\nreviewed: 5\nreworded: 2026-01-02\n"
    + "reword_failed: [1]\nowner_confirmed: '2026-13-01'\nreleased: 2026-01-03\n",
    "duplicate-keys": "kind: lesson\nclaim: first\nclaim: second\n",
    "yaml-error": "kind: [lesson\n",
    "yaml-tab": "kind:\tlesson\nclaim: x\n",
    "empty-frontmatter": "",
    "list-frontmatter": "- a\n- b\n",
    "scalar-frontmatter": "just text\n",
    "unknown-keys": OK + "extra:\n  nested: [1, 2]\n",
}


def memory_text(head: str) -> str:
    return f"---\n{head}---\nBody of the memory.\n"


@pytest.fixture(scope="module")
def broken(tmp_path_factory) -> Path:
    folder = tmp_path_factory.mktemp("load-broken") / "memories"
    folder.mkdir()
    for name, head in HEAD.items():
        (folder / f"{name}.md").write_text(memory_text(head), encoding="utf-8", newline="")
    (folder / "no-frontmatter.md").write_text("Just a body.\n", encoding="utf-8")
    (folder / "unclosed.md").write_text("---\nkind: lesson\nclaim: x\n", encoding="utf-8")
    (folder / "bom-crlf.md").write_bytes(
        "\ufeff---\r\nkind: lesson\r\nclaim: x\r\n---\r\nB\r\n".encode()
    )
    (folder / "empty.md").write_bytes(b"")
    (folder / "limit.md").write_bytes(
        memory_text(OK).encode() + b"x" * (1024 * 1024 - len(memory_text(OK).encode()))
    )
    (folder / "over-limit.md").write_bytes(
        memory_text(OK).encode() + b"x" * (1024 * 1024 + 1 - len(memory_text(OK).encode()))
    )
    for name, raw in {
        "utf8-start": b"---\nkind: lesson\nclaim: \xff\n---\n",
        "utf8-continuation": b"---\nkind: lesson\nclaim: \xe2\x82x\n---\n",
        "utf8-truncated": b"---\nkind: lesson\nclaim: x\n---\n\xe2\x82",
        "utf8-truncated-one": b"---\nkind: lesson\nclaim: x\n---\n\xf0",
        "utf8-overlong": b"\xc0\x80",
        "utf8-surrogate": b"---\n\xed\xa0\x80\n---\n",
        "utf8-continuation-first": b"\x80",
    }.items():
        (folder / f"{name}.md").write_bytes(raw)
    (folder / "directory.md").mkdir()
    (folder / ".hidden.md").write_text(memory_text(OK), encoding="utf-8")
    (folder / ".md").write_text(memory_text(OK), encoding="utf-8")
    (folder / "a.b.md").write_text(memory_text(OK), encoding="utf-8")
    (folder / "not-markdown.txt").write_text(memory_text(OK), encoding="utf-8")
    (folder / "Upper.MD").write_text(memory_text(OK), encoding="utf-8")
    (folder / "ünï-çødé.md").write_text(memory_text(OK), encoding="utf-8")
    return folder


@pytest.mark.parametrize("scope", ["global", "project"])
def test_broken_memories_load_the_same(run_rust, broken, scope):
    python = python_memories([broken], scope)
    assert len(python) > len(HEAD)
    same(rust_memories(run_rust, [broken], scope), python, "handle")


def test_every_listed_error_is_one_the_engine_gives(broken):
    errors = {m["handle"]: m["error"] for m in python_memories([broken], "global")}
    assert errors["bad-kind"] == "ValueError: unknown kind 'nonsense'"
    assert errors["over-limit"] == "FileTooLargeError: larger than 1024 KiB, not read"
    assert errors["limit"] is None
    assert errors["yaml-error"] == YAML_ERROR
    assert errors["kind-float"] == "ValueError: unknown kind 1.5e-05"
    assert errors["utf8-surrogate"].startswith(
        "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xed in position 4"
    )


def test_several_folders_load_in_the_order_given(run_rust, broken, store):
    folders = [store / "memories", broken, store / "memories", broken / "missing"]
    same(
        rust_memories(run_rust, folders, "global"),
        python_memories(folders, "global"),
        "handle",
    )


def date_texts() -> list[str]:
    rng = random.Random(7)
    shapes = [
        "{y:04}-{m:02}-{d:02}",
        "{y:04}{m:02}{d:02}",
        "{y:04}-W{m:02}-{w}",
        "{y:04}W{m:02}{w}",
        "{y:04}-W{m:02}",
        "{y:04}W{m:02}",
        "{y}-{m}-{d}",
        "{y:04}-{m:02}-{d:02}T00:00",
        " {y:04}-{m:02}-{d:02}",
        "{y:04}/{m:02}/{d:02}",
    ]
    return [
        rng.choice(shapes).format(
            y=rng.choice([0, 1, 1900, 2000, 2020, 2024, 2025, 2026, 9999]),
            m=rng.randint(0, 14) if rng.random() < 0.5 else rng.randint(1, 53),
            d=rng.randint(0, 33),
            w=rng.randint(0, 8),
        )
        for _ in range(300)
    ]


def test_date_strings_are_read_like_fromisoformat(run_rust, tmp_path):
    folder = tmp_path / "memories"
    folder.mkdir()
    for index, text in enumerate(date_texts()):
        body = memory_text(OK + f"created: {json.dumps(text)}\nvalid_until: {json.dumps(text)}\n")
        (folder / f"d{index:03}.md").write_text(body, encoding="utf-8")
    python = python_memories([folder], "global")
    assert any(m["created"] for m in python)
    assert any(m["error"] for m in python)
    same(rust_memories(run_rust, [folder], "global"), python, "handle")


@pytest.mark.skipif(WINDOWS, reason="symlinks need a privilege on Windows")
@pytest.mark.parametrize("scope", ["global", "project"])
def test_symlinks_are_followed_only_in_the_global_scope(run_rust, tmp_path, scope):
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "target.md").write_text(memory_text(OK), encoding="utf-8")
    folder = tmp_path / "memories"
    folder.mkdir()
    (folder / "real.md").write_text(memory_text(OK), encoding="utf-8")
    (folder / "link.md").symlink_to(outside / "target.md")
    (folder / "broken.md").symlink_to(outside / "missing.md")
    (folder / "dir-link.md").symlink_to(outside, target_is_directory=True)
    linked_folder = tmp_path / "linked"
    linked_folder.symlink_to(outside, target_is_directory=True)
    python = python_memories([folder, linked_folder], scope)
    assert {m["handle"] for m in python} >= {"real"}
    assert ("link" in {m["handle"] for m in python}) == (scope == "global")
    same(rust_memories(run_rust, [folder, linked_folder], scope), python, "handle")


def make_or_skip(path: Path, data: bytes) -> None:
    try:
        path.write_bytes(data)
    except OSError as exc:
        pytest.skip(f"the file system refuses the name: {exc}")


@pytest.mark.skipif(WINDOWS, reason="Windows file names are UTF-16")
def test_names_that_are_not_utf8_read_as_surrogate_escapes(run_rust, tmp_path):
    folder = tmp_path / "memories"
    folder.mkdir()
    for name in (b"bad\xff.md", b"bad\xe2\x82x.md", b"z-ok.md", b"\xc3\xa9.md"):
        make_or_skip(folder / os.fsdecode(name), memory_text(OK).encode())
    python = python_memories([folder], "global")
    assert any("\udcff" in m["handle"] for m in python)
    same(rust_memories(run_rust, [folder], "global"), python, "handle")


@pytest.mark.skipif(WINDOWS, reason="Windows file names are UTF-16")
def test_note_paths_that_are_not_utf8_read_as_surrogate_escapes(run_rust, tmp_path):
    for rel in (b"knowledge/d/bad\xff.md", b"knowledge/d\xfe/a.md", b"knowledge/d/b.md"):
        path = tmp_path / os.fsdecode(rel)
        path.parent.mkdir(parents=True, exist_ok=True)
        make_or_skip(path, b"---\nclaim: x\n---\n")
    python = python_notes(tmp_path)
    assert any("\udcff" in n["rel"] for n in python)
    same([cut_yaml_error(n) for n in run_rust("__load-notes", tmp_path)], python, "rel")


@pytest.mark.skipif(WINDOWS or os.geteuid() == 0, reason="needs file modes honored")
def test_an_unreadable_memory_is_an_error_record(run_rust, tmp_path):
    folder = tmp_path / "memories"
    folder.mkdir()
    (folder / "locked.md").write_text(memory_text(OK), encoding="utf-8")
    (folder / "locked.md").chmod(0)
    python = python_memories([folder], "global")
    assert python[0]["error"].startswith("PermissionError")
    same(rust_memories(run_rust, [folder], "global"), python, "handle")


# --- targeted broken notes ---------------------------------------------------------------------------------

NOTE_OK = "title: A note\ntopics: [a]\n"
NOTES = {
    "knowledge/d/ok.md": b"---\nclaim: x\ntopics: [a]\n---\nBody\n",
    "knowledge/d/crlf.md": b"---\r\nclaim: x\r\nupdated: 2026-12-05\r\n---\r\nLine\r\nTwo\r\n",
    "knowledge/d/lone-cr.md": b"---\rclaim: x\r---\rBody\rmore\r",
    "knowledge/d/bom.md": "\ufeff---\nclaim: yes\nupdated: 2026-12-05\n---\nB\n".encode(),
    "knowledge/d/empty-block.md": b"---\n---\nBody\n",
    "knowledge/d/no-block.md": b"Body only\n",
    "knowledge/d/unclosed.md": b"---\nclaim: x\n",
    "knowledge/d/duplicate.md": b"---\nclaim: a\nclaim: b\n---\nBody\n",
    "knowledge/d/yaml-error.md": b"---\nclaim: [a\n---\nBody\n",
    "knowledge/d/yaml-error-late.md": b"---\nclaim: x\ntopics: [a, b]\nbad: [c\nmore: d\n---\nBody\n",
    "knowledge/d/duplicate-late.md": b"---\nclaim: a\ntopics: [x]\n\nlevel: b\nclaim: b\n---\n",
    "knowledge/d/tab.md": b"---\nclaim: x\n\tbad: y\n---\n",
    "knowledge/d/bad-indent.md": b"---\nclaim: x\n  topics: y\n---\n",
    "knowledge/d/quote.md": b"---\nclaim: 'x\ntopics: y\n---\n",
    "knowledge/d/control.md": b"---\nclaim: x\x01\n---\n",
    "knowledge/d/two-docs.md": b"---\nclaim: x\n---\nBody\n",
    "knowledge/d/not-a-mapping.md": b"---\n- a\n- b\n---\nBody\n",
    "knowledge/d/scalar.md": b"---\njust text\n---\nBody\n",
    "knowledge/d/utf8.md": b"---\nclaim: \xff\n---\nBody\n",
    "knowledge/d/dates.md": b"---\nupdated: 2026-12-05\nadded: 2026-12-05 10:00:00\nflag: no\nlist: [yes, on]\n---\n",
    "knowledge/d/body-fences.md": b"---\nclaim: x\n---\nbody\n---\nmore\n---\n",
    "knowledge/d/closing-no-newline.md": b"---\nclaim: x\n---",
    "knowledge/d/README.md": b"---\nclaim: index\n---\n",
    "knowledge/d/.hidden.md": b"---\nclaim: hidden\n---\n",
    "knowledge/.hidden/in-hidden.md": b"---\nclaim: hidden\n---\n",
    "knowledge/d/deep/too-deep.md": b"---\nclaim: deep\n---\n",
    "knowledge/top-level.md": b"---\nclaim: top\n---\n",
    "knowledge/d/not-markdown.txt": b"---\nclaim: x\n---\n",
    "literature/d/2026-a-paper.md": b"---\ntitle: P\nauthors: [A]\nyear: 2026\n---\nB\n",
    "literature/d/README.md": b"---\ntitle: index\n---\n",
    "research/2026-12-q/README.md": b"---\ntitle: R\nstarted: 2026-12\n---\nB\n",
    "research/2026-12-q/notes/untyped.md": b"---\ntitle: untyped\n---\n",
    "research/2026-12-q/other.md": b"---\ntitle: other\n---\n",
    "research/.hidden/README.md": b"---\ntitle: hidden\n---\n",
    "other/d/x.md": b"---\nclaim: other kind\n---\n",
    "knowledge/d/ünï.md": "---\nclaim: ✓\n---\nCuerpo ✓\n".encode(),
}


@pytest.fixture(scope="module")
def notes_root(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("load-notes")
    for rel, raw in NOTES.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(raw)
    return root


def test_broken_notes_load_the_same(run_rust, notes_root):
    python = python_notes(notes_root)
    rels = {n["rel"] for n in python}
    assert "knowledge/d/ok.md" in rels
    assert not rels & {"knowledge/d/README.md", "knowledge/d/.hidden.md", "knowledge/top-level.md"}
    assert "research/2026-12-q/README.md" in rels
    same([cut_yaml_error(n) for n in run_rust("__load-notes", notes_root)], python, "rel")


def test_a_missing_notes_root_has_no_notes(run_rust, tmp_path):
    assert run_rust("__load-notes", tmp_path / "missing") == []


@pytest.mark.skipif(WINDOWS, reason="symlinks need a privilege on Windows")
def test_note_symlinks_are_followed(run_rust, tmp_path):
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "t.md").write_bytes(b"---\nclaim: x\n---\n")
    root = tmp_path / "root"
    (root / "knowledge").mkdir(parents=True)
    (root / "knowledge" / "linked-folder").symlink_to(outside, target_is_directory=True)
    (root / "knowledge" / "d").mkdir()
    (root / "knowledge" / "d" / "linked-file.md").symlink_to(outside / "t.md")
    (root / "knowledge" / "d" / "broken.md").symlink_to(outside / "none.md")
    python = python_notes(root)
    assert {n["rel"] for n in python} == {
        "knowledge/linked-folder/t.md",
        "knowledge/d/linked-file.md",
    }
    same([cut_yaml_error(n) for n in run_rust("__load-notes", root)], python, "rel")
