"""Differential test of the native `mem check` against the Python launcher (Task 12e of the Rust port plan).

Each case mutates a copy of the valid fixture hub, then runs `mem --root HUB check [PATH...]` with the Rust binary and
with `mem-py` and compares exit code, stdout, stderr and the usage log. A native case runs the binary with no
`mem-py` beside it, so a deferral fails it; a deferred case runs with `mem-py` beside it and, on the lone binary,
must fail with the hand-over message, which shows the store, not the arguments, is the cause. Skipped when the Rust
binary or the `mem-py` launcher is missing.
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
from parity import matching_store
from parity.usage_parity import assert_same_outcome
from parity.write_cli_world import place_launcher
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
LIT = "literature/computing/2017-vaswani-attention.md"
KNOW = "knowledge/computing/attention-replaces-recurrence.md"
RES = "research/2026-11-llm-eval-methods/README.md"


def edit(root: Path, rel: str, old: str, new: str) -> None:
    path = root / rel
    text = path.read_text(encoding="utf-8")
    assert old in text, (rel, old)
    path.write_text(text.replace(old, new), encoding="utf-8")


def write(root: Path, rel: str, text: str | bytes) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))


def rename(root: Path, old: str, new: str) -> None:
    (root / new).parent.mkdir(parents=True, exist_ok=True)
    (root / old).rename(root / new)


def knowledge_note(claim: str = "A claim", topics: str = "[computing]", extra: str = "") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: {topics}\nconfidence: low\nlevel: basic\norigin: experience\n"
        f"updated: 2026-11-07\n{extra}---\n\n## Claim\n\nx\n\n## Evidence\n\nx\n\n"
        "## Applies when\n\nx\n\n## Does not apply when\n\nx\n"
    )


def reindex(root: Path) -> None:
    """Bring the generated blocks up to date, as `mem index` would, so a case sees only its own problem."""
    subprocess.run(
        [str(LAUNCHER), "--root", str(root), "index"], check=True, capture_output=True, timeout=60
    )


def break_memory(root: Path) -> None:
    write(root, "memories/broken.md", "no frontmatter here\n")


def good_memory(root: Path) -> None:
    (root / "memories").mkdir()
    matching_store.write_memory(root / "memories", "good-one", {"claim": "A fine claim"})


def conflicted_memory(root: Path) -> None:
    write(root, "memories/clash.md", "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n")


def large_file(root: Path) -> None:
    with (root / "big.bin").open("wb") as handle:
        handle.truncate(5 * 1024 * 1024 + 1)


def project_memory(root: Path) -> None:
    (root / "projects" / "kid").mkdir(parents=True)
    matching_store.write_memory(root / "projects" / "kid", "p-one", {"claim": "A project claim"})
    write(root, "projects/kid/torn.md", "no frontmatter\n")


def knowledge_pair(root: Path) -> None:
    write(root, "knowledge/computing/second-note.md", knowledge_note())
    reindex(root)


def two_domains(root: Path) -> None:
    write(root, "knowledge/computing/same-name.md", knowledge_note())
    write(root, "knowledge/biology/same-name.md", knowledge_note(topics="[biology]"))


SYNTHESIS_HEAD = (
    "---\ntitle: One\ntopics: [{topics}]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n"
)
SOURCE_LINK = "[Attention](../knowledge/computing/attention-replaces-recurrence.md)"


def synthesis(root: Path, summary: str = "Short.", parts: str | None = None, topics="computing"):
    """A synthesis `one` whose parts default to one that cites the knowledge note."""
    if parts is None:
        parts = f"## Part A\n\nIt replaces recurrence. {SOURCE_LINK}\n\nSources: {SOURCE_LINK}\n"
    write(
        root,
        "syntheses/one.md",
        SYNTHESIS_HEAD.format(topics=topics) + f"## Summary\n\n{summary}\n\n{parts}",
    )


def part_of(root: Path, value: str) -> None:
    edit(root, KNOW, "origin: literature\n", f"origin: literature\npart_of: {value}\n")


def superseded(root: Path) -> None:
    edit(root, KNOW, "origin: literature\n", "origin: literature\nsuperseded_by: nonesuch\n")


# Rows: a valid one, a duplicate id, one with five cells, a bad date, unknown intents (one, then two), an empty
# `Serves`, a code span holding a pipe, an indented row, and an intent row that repeats an id.
REQUIREMENTS_TABLE = (
    "# Requirements\n\n"
    "| I-1 | An intent | | | | |\n"
    "| I-2 | Another | | | | |\n"
    "| I-1 | Repeated intent | | | | |\n"
    "| C-1 | Fine | I-1, I-2 | x | y | 2026-01-01 |\n"
    "| C-1 | Repeated | I-1 | x | y | 2026-01-01 |\n"
    "| C-2 | Five cells | I-1 | x | 2026-01-01 |\n"
    "| C-3 | Bad date | I-1 | x | y | 2026-02-30 |\n"
    "| C-4 | Unknown | I-9 | x | y | 2026-01-01 |\n"
    "| C-5 | Two unknown | I-8,  I-9 | x | y | 2026-01-01 |\n"
    "| C-6 | Empty serves | | x | y | nope |\n"
    "| C-7 | A `a|b` span | I-1 | x | y | 2026-01-01 | extra |\n"
    "  | C-8 | Indented | I-1 | x | y | 2026-01-01 |\n"
    "| C-9 | Quote's | I-1's | x | y | 2026-01-01 |\n"
)


# name -> mutation of a fresh copy of the valid hub; every one of these runs natively.
NATIVE: dict[str, Callable[[Path], object]] = {
    "synthesis-accented-heading": lambda r: synthesis(
        r, parts="## Parte \u00c1\n\nA sentence.\n\nSources: https://a.b/c\n"
    ),
    "valid": lambda r: None,
    "a-synthesis-with-no-title": lambda r: write(
        r, "syntheses/one.md", "---\ntopics: [computing]\n---\n## Summary\nx\n"
    ),
    "a-synthesis-with-broken-yaml": lambda r: write(
        r, "syntheses/one.md", "---\ntitle: [oops\n---\n"
    ),
    "a-synthesis-with-no-frontmatter": lambda r: write(r, "syntheses/one.md", "just text\n"),
    "a-synthesis-with-no-summary": lambda r: write(
        r,
        "syntheses/one.md",
        "---\ntitle: T\ntopics: [computing]\ncreated: '2026-12-01'\nupdated: '2026-12-01'\n---\n\n## Details\n\nx\n",
    ),
    "a-synthesis-with-crlf-and-no-summary": lambda r: write(
        r,
        "syntheses/one.md",
        "---\r\ntitle: T\r\ntopics: [computing]\r\ncreated: '2026-12-01'\r\nupdated: '2026-12-01'\r\n---\r\n\r\n## Details\r\n\r\nx\r\n",
    ),
    "bad-literature-name": lambda r: rename(
        r, LIT, "literature/computing/2017-Vaswani-attention.md"
    ),
    "date-prefixed-knowledge": lambda r: rename(r, KNOW, "knowledge/computing/2017-attention.md"),
    "instruction-name": lambda r: rename(r, KNOW, "knowledge/computing/use-attention-for-text.md"),
    "so-instruction-name": lambda r: rename(r, KNOW, "knowledge/computing/x-so-keep-it-simple.md"),
    "long-name": lambda r: rename(r, KNOW, f"knowledge/computing/{'a-' * 41}b.md"),
    "research-month": lambda r: rename(
        r, "research/2026-11-llm-eval-methods", "research/2026-13-llm-eval-methods"
    ),
    "research-missing-readme": lambda r: (
        r / "research/2026-11-llm-eval-methods/README.md"
    ).unlink(),
    "research-only-data": lambda r: (
        write(r, "research/2026-12-onlydata/data/x.csv", "a,b\n"),
        write(r, "research/2026-12-onlydata/.sources/y.txt", "y\n"),
    ),
    "research-stray-file": lambda r: write(r, "research/notes.md", "x\n"),
    "stray-file-in-knowledge": lambda r: write(r, "knowledge/loose.md", "x\n"),
    "stray-folder-name": lambda r: write(r, "knowledge/cooking/x.md", "x\n"),
    "folder-in-domain": lambda r: write(r, "knowledge/computing/sub/x.md", "x\n"),
    "non-markdown-in-domain": lambda r: write(r, "knowledge/computing/data.txt", "x\n"),
    "hidden-file": lambda r: write(r, "knowledge/computing/.hidden.txt", "x\n"),
    "wrong-domain": lambda r: rename(r, KNOW, "knowledge/biology/attention-replaces-recurrence.md"),
    "frontmatter-not-mapping": lambda r: write(r, LIT, "---\n- a\n---\n## TL;DR\n"),
    "frontmatter-missing": lambda r: write(r, KNOW, "# just text\n"),
    "frontmatter-unclosed": lambda r: write(r, KNOW, "---\nclaim: x\n"),
    "frontmatter-empty": lambda r: write(r, KNOW, "---\n---\nbody\n"),
    "note-not-utf8": lambda r: write(r, KNOW, b"---\nclaim: \xff\n---\n"),
    "missing-and-unknown-field": lambda r: edit(r, LIT, "kind: paper\n", "doi: x\n"),
    "bad-values": lambda r: (
        edit(r, LIT, "year: 2017", "year: nineteen"),
        edit(r, LIT, "level: ", "level: wizard #"),
    ),
    "bad-date-and-url": lambda r: (
        edit(r, LIT, "added: 2026-11-07", "added: 2026-02-30"),
        edit(r, LIT, "url: https://", "url: ftp://"),
    ),
    "accented-author": lambda r: edit(r, LIT, "authors:", "authors: [Vâswâni]\nold:"),
    "accented-author-of-another-name": lambda r: edit(r, LIT, "authors:", "authors: [Ünal]\nold:"),
    "author-with-no-ascii-letter": lambda r: edit(r, LIT, "authors:", "authors: [中文]\nold:"),
    "empty-authors": lambda r: edit(r, LIT, "authors:", "authors: []\nold:"),
    "missing-heading": lambda r: edit(r, KNOW, "## Evidence\n", "## Proof\n"),
    "headings-out-of-order": lambda r: write(
        r,
        KNOW,
        knowledge_note()
        .replace("## Claim\n\nx\n\n", "")
        .replace("## Applies", "## Claim\n\nx\n\n## Applies"),
    ),
    "baseline-required": lambda r: write(
        r, "research/2026-11-llm-eval-methods/code/run.py", "print(1)\n"
    ),
    "baseline-present": lambda r: (
        write(r, "research/2026-11-llm-eval-methods/results/r.txt", "1\n"),
        edit(r, RES, "## Contents", "## Baseline and contribution\n\nx\n\n## Contents"),
    ),
    "year-mismatch": lambda r: edit(r, LIT, "year: 2017", "year: 2018"),
    "author-mismatch": lambda r: edit(r, LIT, "Vaswani", "Smith"),
    "author-repeated": lambda r: rename(
        r, LIT, "literature/computing/2017-vaswani-vaswani-attention.md"
    ),
    "year-repeated": lambda r: rename(
        r, LIT, "literature/computing/2017-vaswani-2017-attention.md"
    ),
    "started-mismatch": lambda r: edit(r, RES, 'started: "2026-11"', 'started: "2026-10"'),
    "topics-unknown-and-missing-ancestor": lambda r: edit(
        r, KNOW, "[llm, deep-learning, ml, computing]", "[llm, nonesuch]"
    ),
    "topics-empty": lambda r: edit(r, KNOW, "[llm, deep-learning, ml, computing]", "[]"),
    "topics-file-bad-entries": lambda r: write(
        r,
        "topics.yaml",
        "computing: {}\nBad_Id: {}\ngeneral: {}\nflat: x\nodd: {parent: nope, extra: 1, description: 3}\n"
        "num: {parent: 3}\na: {parent: b}\nb: {parent: a}\n",
    ),
    "topics-missing": lambda r: (r / "topics.yaml").unlink(),
    "topics-list": lambda r: write(r, "topics.yaml", "- a\n- b\n"),
    "topics-empty-file": lambda r: write(r, "topics.yaml", ""),
    "topics-not-utf8": lambda r: write(r, "topics.yaml", b"a: \xff\n"),
    "yaml-error-in-note": lambda r: write(r, KNOW, "---\nclaim: [\n---\nbody\n"),
    "yaml-error-in-note-later-line": lambda r: write(
        r, KNOW, "---\nclaim: x\ntopics: [a\nlevel: basic\n---\nbody\n"
    ),
    "yaml-error-in-topics": lambda r: write(r, "topics.yaml", "a: [\n"),
    "yaml-error-in-topics-later-line": lambda r: write(r, "topics.yaml", "a: {}\nb: [x\nc: {}\n"),
    "duplicate-topic": lambda r: write(r, "topics.yaml", "a: {}\na: {}\n"),
    "broken-link": lambda r: edit(
        r, KNOW, "../../literature/computing/2017-vaswani-attention.md", "../x.md"
    ),
    "links-in-code": lambda r: edit(
        r,
        KNOW,
        "See [",
        "```\n[a](nope.md)\n```\nUse `[b](nope2.md)` and [c](nope3.md#a) and [d](<with space.md>) See [",
    ),
    "link-anchor-url-mailto": lambda r: edit(
        r, KNOW, "See [", "[a](#x) [b](https://a.b/c) [c](mailto:a@b.c) [d](%41.md) See ["
    ),
    "reference-definition-is-no-link": lambda r: edit(
        r, KNOW, "See [", "[a][r]\n\n[r]: nope.md\n\nSee ["
    ),
    "stale-index": lambda r: edit(r, "knowledge/computing/README.md", "medium", "high"),
    "missing-domain-readme": lambda r: (r / "literature/computing/README.md").unlink(),
    "bad-index-markers": lambda r: edit(r, "knowledge/README.md", "<!-- hub:index:end -->", ""),
    "index-readme-not-utf8": lambda r: write(r, "research/README.md", b"\xff\n"),
    "placeholder": lambda r: edit(r, KNOW, "## Claim\n", "TODO(hub): fill in\n## Claim\n"),
    "duplicate-handle": two_domains,
    "supersession": lambda r: (
        edit(r, KNOW, "origin: literature\n", "origin: literature\nsuperseded_by: nonesuch\n"),
        edit(r, LIT, "kind: paper\n", "kind: paper\ndistinct_from: [ghost, 3]\n"),
    ),
    "part-of-missing-synthesis": lambda r: edit(
        r, KNOW, "origin: literature\n", "origin: literature\npart_of: s-one#sec\n"
    ),
    "bad-part-of": lambda r: edit(
        r, KNOW, "origin: literature\n", "origin: literature\npart_of: x\n"
    ),
    "disputed-bad": lambda r: edit(
        r, KNOW, "origin: literature\n", "origin: literature\ndisputed: [a]\n"
    ),
    "empty-syntheses-folder": lambda r: (r / "syntheses").mkdir(),
    "clean-synthesis": synthesis,
    "synthesis-empty-summary": lambda r: synthesis(r, summary=""),
    "synthesis-no-parts": lambda r: synthesis(r, parts=""),
    "synthesis-part-of-found": lambda r: (synthesis(r), part_of(r, "one#part-a")),
    "synthesis-part-of-no-synthesis": lambda r: (synthesis(r), part_of(r, "two#part-a")),
    "synthesis-part-of-no-section": lambda r: (synthesis(r), part_of(r, "one#nope")),
    "synthesis-unknown-topic": lambda r: synthesis(r, topics="computing, nonesuch"),
    "synthesis-repeated-handle": lambda r: synthesis(
        r,
        parts=f"## Part A\n\nx. {SOURCE_LINK}\n\nSources: {SOURCE_LINK}\n\n## part a\n\nSources: https://a.b/c\n",
    ),
    "synthesis-experience-source": lambda r: synthesis(
        r, parts="## Part A\n\nA sentence.\n\nSources: experience 2026-11-07\n"
    ),
    "synthesis-non-md-file": lambda r: (synthesis(r), write(r, "syntheses/notes.txt", "x\n")),
    "broken-memory": break_memory,
    # libyaml words this error and the binary copies it (`yaml::pyyaml_error`), so check answers natively.
    "yaml-error-libyaml-words": lambda r: write(r, "memories/torn.md", "---\nkind: [\n---\n"),
    "good-memory": good_memory,
    "conflicted-memory": conflicted_memory,
    "conflicted-note": lambda r: edit(
        r, KNOW, "## Claim\n", "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n## Claim\n"
    ),
    "markers-in-binary": lambda r: write(r, "blob.bin", b"\xff<<<<<<< a\n>>>>>>> b\n"),
    "closing-before-opening": lambda r: write(r, "notes.txt", ">>>>>>> b\n<<<<<<< a\n"),
    "large-file": large_file,
    "project-memories": project_memory,
    "second-note-in-domain": knowledge_pair,
    "crlf-note": lambda r: write(r, KNOW, knowledge_note().replace("\n", "\r\n").encode()),
    "bom-note": lambda r: write(r, KNOW, b"\xef\xbb\xbf" + knowledge_note().encode()),
    "synthesis-part-without-sources": lambda r: synthesis(r, parts="## Part A\n\nA sentence.\n"),
    "synthesis-summary-with-code-and-accents": lambda r: synthesis(
        r, summary=f"Así `es [x](y.md)`, más.\n\n```\n{SOURCE_LINK}\n```\n\nLa caché ayuda — 3 €."
    ),
    "synthesis-reference-in-summary-with-accents": lambda r: synthesis(
        r, summary=f"La `caché` ayuda. {SOURCE_LINK} [n](../knowledge/a/caf%C3%A9%23x.md)"
    ),
    "synthesis-summary-of-a-lone-reference": lambda r: synthesis(r, summary=SOURCE_LINK),
    "synthesis-summary-opening-with-a-reference": lambda r: synthesis(
        r, summary=f"{SOURCE_LINK} opens it. Then more. [n](../knowledge/a/b.md)"
    ),
    "synthesis-summary-with-crlf": lambda r: write(
        r,
        "syntheses/one.md",
        (SYNTHESIS_HEAD.format(topics="computing") + f"## Summary\n\nIt `does`. {SOURCE_LINK}\n")
        .replace("\n", "\r\n")
        .encode(),
    ),
    "synthesis-reference-in-summary": lambda r: synthesis(r, summary=f"It does. {SOURCE_LINK}"),
    "synthesis-reference-not-listed": lambda r: synthesis(
        r,
        parts=f"## Part A\n\nIt does. {SOURCE_LINK}\n\nSources: https://a.b/c\n",
    ),
    "synthesis-source-not-a-note": lambda r: synthesis(
        r, parts="## Part A\n\nA sentence.\n\nSources: [x](../knowledge/nope.md)\n"
    ),
    "synthesis-source-outside-the-store": lambda r: synthesis(
        r, parts="## Part A\n\nA sentence.\n\nSources: [x](../../elsewhere.md)\n"
    ),
    "synthesis-with-successor": lambda r: (synthesis(r), superseded(r)),
    "synthesis-successor-of-a-source-only": lambda r: (
        synthesis(r, parts=f"## Part A\n\nA sentence.\n\nSources: {SOURCE_LINK}\n"),
        superseded(r),
    ),
    "synthesis-successor-in-the-summary": lambda r: (
        synthesis(r, summary=f"It does. {SOURCE_LINK}"),
        superseded(r),
    ),
    "synthesis-shown-number": lambda r: synthesis(
        r, parts="## Part A\n\nIt replaces recurrence [3].\n\nSources: https://a.b/c\n"
    ),
    "synthesis-reference-without-a-sentence": lambda r: synthesis(
        r, parts=f"## Part A\n\n{SOURCE_LINK}\n\nSources: {SOURCE_LINK}\n"
    ),
    "synthesis-part-with-no-text": lambda r: synthesis(r, parts="## Part A\n\n"),
    "synthesis-sources-without-a-citation": lambda r: synthesis(
        r, parts="## Part A\n\nA sentence.\n\nSources: none\n"
    ),
    "requirements-file": lambda r: write(r, "docs/requirements.md", "| I-1 | x |\n"),
    "requirements-rows": lambda r: write(r, "docs/requirements.md", REQUIREMENTS_TABLE),
    "requirements-without-rows": lambda r: write(r, "docs/requirements.md", "# Requirements\n"),
    "requirements-not-utf8": lambda r: write(r, "docs/requirements.md", b"| C-1 | \xff |\n"),
    "synthesis-part-with-code": lambda r: synthesis(
        r, parts="## Part A\n\nA `code` sentence.\n\nSources: https://a.b/c\n"
    ),
}

# name -> mutation; the binary reports the same finding (file, line, exit status) as Python but words the reason
# of a YAML error itself, so only the part before it is compared.
LOOSE_REASON: dict[str, Callable[[Path], object]] = {
    "yaml-error-in-memory": lambda r: write(r, "memories/torn.md", "---\nkind: *nothing\n---\n"),
    "yaml-alias-before-a-parse-error-in-memory": lambda r: write(
        r, "memories/torn.md", "---\nkind: *nothing\nclaim: [\n---\n"
    ),
    "yaml-duplicate-anchor-in-memory": lambda r: write(
        r, "memories/torn.md", "---\nkind: lesson\nclaim: &a one\ncontext: &a two\n---\nbody\n"
    ),
}

# name -> mutation; each one holds something the binary leaves to Python.
# name -> (builds the store, the file the finding names)
ODD: dict[str, tuple[Callable[[Path], object], str]] = {
    "duplicate-key-in-note": (
        lambda r: write(r, KNOW, "---\nclaim: a\nclaim: b\n---\nbody\n"),
        KNOW,
    ),
    "non-text-topic-id": (
        lambda r: write(r, "topics.yaml", "computing: {}\n3: {}\n"),
        "topics.yaml",
    ),
}

if sys.platform.startswith("linux"):  # other file systems refuse a name that is not UTF-8
    ODD["non-utf8-name"] = (
        lambda r: (r / "knowledge/computing" / os.fsdecode(b"bad\xff.md")).write_text(
            knowledge_note(), encoding="utf-8"
        ),
        "bad\ufffd.md",
    )

ARGUMENTS = {
    "none": [],
    "a-note": [LIT],
    "a-folder": ["knowledge"],
    "the-hub": ["."],
    "absolute": ["<root>/knowledge/computing"],
    "two": ["research", "literature/computing"],
    "missing": ["nope/x.md"],
    "outside": ["../"],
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
    (root / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    mutate(root)
    return root


def run(command: list[str], root: Path, data: Path, args: list[str], env: dict[str, str]):
    done = subprocess.run(
        [*command, "--root", str(root), "check", *args],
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
    return done.returncode, done.stdout, done.stderr, entries


def same(commands, where, args, via, *, env=None):
    tmp_path, mutate = where
    root = hub(tmp_path, mutate)
    args = [a.replace("<root>", str(root)) for a in args]
    results = {
        name: run(commands[name], root, tmp_path / f"data-{name}", args, env or {})
        for name in ("python", via)
    }
    assert_same_outcome(["check", *args], results[via][:3], results["python"][:3])
    assert results[via][3] == results["python"][3]
    return results["python"]


@pytest.mark.parametrize("name", list(NATIVE))
def test_native_check_prints_what_python_prints(name, commands, tmp_path):
    same(commands, (tmp_path, NATIVE[name]), [], "lone")


def finding_of(out: str) -> list[str]:
    """Each finding without the wording of its reason: `path:line: memory does not parse`."""
    return [
        line.partition("memory does not parse:")[0] + "memory does not parse"
        for line in out.splitlines()
    ]


@pytest.mark.parametrize("name", list(LOOSE_REASON))
def test_a_yaml_error_in_a_memory_is_the_same_finding_in_other_words(name, commands, tmp_path):
    root = hub(tmp_path, LOOSE_REASON[name])
    results = {
        via: run(commands[via], root, tmp_path / f"data-{via}", [], {})
        for via in ("python", "lone")
    }
    (code, out, err, log), (want_code, want_out, want_err, want_log) = (
        results["lone"],
        results["python"],
    )
    assert (code, err, log) == (want_code, want_err, want_log)
    assert code == 1
    assert finding_of(out) == finding_of(want_out) == ["memories/torn.md:1: memory does not parse"]


@pytest.mark.parametrize("name", list(ARGUMENTS))
@pytest.mark.parametrize("case", ["valid", "bad-literature-name", "stale-index", "broken-memory"])
def test_paths_limit_the_problems_as_python_does(name, case, commands, tmp_path):
    code, out, err, _ = same(commands, (tmp_path, NATIVE[case]), ARGUMENTS[name], "lone")
    if name in {"missing", "outside"}:
        assert (code, out) == (2, "")
        assert "no such file or folder in the hub" in err


def test_the_valid_hub_has_no_problems(commands, tmp_path):
    assert same(commands, (tmp_path, NATIVE["valid"]), [], "lone")[:3] == (0, "", "")


def test_problems_are_printed_and_make_the_exit_status_1(commands, tmp_path):
    code, out, _, _ = same(commands, (tmp_path, NATIVE["bad-literature-name"]), [], "lone")
    assert code == 1
    assert "2017-Vaswani-attention.md:1: invalid name" in out


@pytest.mark.parametrize("name", list(ODD))
def test_an_odd_store_is_judged_natively(name, commands, tmp_path):
    mutate, named = ODD[name]
    root = hub(tmp_path, mutate)
    code, out, err, _ = run(commands["lone"], root, tmp_path / "lone-data", [], {})
    assert code == 1, (out, err)
    assert named in out, (out, err)


def test_a_sandboxed_session_is_answered_as_python_answers(commands, tmp_path):
    same(commands, (tmp_path, NATIVE["valid"]), [], "lone", env={"MEM_SANDBOX": "1"})


@pytest.mark.parametrize("args", [["--help"], ["--bogus"], ["--", "a"], ["-x"]], ids=str)
def test_options_print_pythons_output(args, commands, tmp_path):
    same(commands, (tmp_path, NATIVE["valid"]), args, "rust")


def test_a_missing_store_is_handed_over(commands, tmp_path):
    results = {
        name: subprocess.run(
            [*commands[name], "--root", str(tmp_path / "none"), "check"],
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
