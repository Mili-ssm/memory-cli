"""Differential test of the native `mem index` against `notes.index.apply_index` (Task 10c4 of the Rust port plan).

Each case copies one store twice, runs `cmd_index` on one copy and the Rust binary on the other, and compares the
bytes of every file, stdout, stderr and the exit code. A second Rust run must print nothing (fixpoint). Skipped when
the Rust binary cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sysconfig
from pathlib import Path

import pytest
from memory_cli.commands import read
from parity import corpus
from parity.usage_parity import assert_same_outcome
from parity.write_cli_world import place_launcher

pytestmark = pytest.mark.slow

EDGE_TOPICS = (
    "computing: {}\nml: {parent: computing}\nllm: {parent: ml}\nbio: {}\nempty: {}\n"
    "orphan: {parent: nowhere}\nloop-a: {parent: loop-b}\nloop-b: {parent: loop-a}\n"
    "nulled: {parent: null}\nplain: x\nñandú: {}\n"
)
OLD_BLOCK = "# Notes\n\nintro\n\n<!-- hub:index:start -->\nstale\n<!-- hub:index:end -->\n\ntail\n"
STORE_FILES = {
    "topics.yaml": EDGE_TOPICS,
    "literature/computing/2020-a.md": (
        "---\ntitle: 'A | B'\nyear: 2020\nkind: paper\nlevel: basic\ntopics: [llm, ml, computing]\n---\nx\n"
    ),
    "literature/computing/2021-b.md": (
        '---\ntitle: "two\\nlines"\nyear: 2021\nkind: book\ntopics: [computing, computing]\n---\nx\n'
    ),
    "literature/computing/no-year.md": "---\nkind: web\nlevel: niche\ntopics: [unknown, ml]\n---\nx\n",
    "literature/computing/str-year.md": "---\ntitle:\nyear: '2019'\nsuperseded_by: other\n---\nx\n",
    "literature/computing/float-year.md": "---\ntitle: 3.50\nyear: 2018.5\ntopics: x\n---\nx\n",
    "literature/computing/null-year.md": (
        "---\ntitle: ~\nyear: null\nkind: ~\nlevel: null\nauthors: null\nsuperseded_by: null\ntopics: ~\n---\nx\n"
    ),
    "literature/computing/bool-year.md": "---\ntitle: yes\nyear: true\ntopics: [1, ml]\n---\nx\n",
    "literature/bio/2022-ñ.md": "---\ntitle: Ñandú ✓\nyear: 2022\ntopics: [ñandú]\n---\nx\n",
    "literature/empty/README.md": "# Literature: empty\n",
    "knowledge/computing/c-one.md": (
        "---\nclaim: One | two\nconfidence: high\nlevel: basic\ntopics: [llm]\n---\nx\n"
    ),
    "knowledge/computing/c-old.md": "---\nclaim: Old\nsuperseded_by: c-one\ntopics: [orphan, loop-a]\n---\nx\n",
    "knowledge/computing/broken.md": "no frontmatter\n",
    "knowledge/computing/list.md": "---\n- a\n---\nx\n",
    "knowledge/plain/p.md": "---\nclaim: P\ntopics: [plain, nulled]\n---\nx\n",
    "knowledge/README.md": OLD_BLOCK.replace("\n", "\r\n"),
    "literature/README.md": "# Literature",
    "research/2026-01-b/README.md": "---\ntitle: B\nstarted: 2026-01-02\nstatus: active\n---\nx\n",
    "research/2026-01-a/README.md": "---\ntitle: A\nstarted: '2026-01'\nstatus: done\ntopics: [ml]\n---\nx\n",
    "research/2025-z/README.md": "---\nstarted: 2025-12-31\nsuperseded_by: x\n---\nx\n",
    "research/README.md": OLD_BLOCK,
}
START, END = "<!-- hub:index:start -->", "<!-- hub:index:end -->"
BAD_MARKERS = {
    "bad-markers": f"{END}\n{START}\n",
    "lone-start": f"# Notes\n\n{START}\nstale\n",
    "lone-end": f"# Notes\n\nstale\n{END}\n",
}


def copy_tree(source: Path, target: Path) -> None:
    shutil.copytree(source, target)
    (target / "mem-store.yaml").write_text("", encoding="utf-8")


def snapshot(root: Path) -> dict[str, bytes]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes()
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


def edge_store(root: Path, extra: dict[str, str] | None = None) -> Path:
    for rel, text in {**STORE_FILES, **(extra or {})}.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode("utf-8"))
    return root


def corpus_store(root: Path, *, reset: bool) -> Path:
    corpus.build(root)
    if reset:  # no index yet: top READMEs without a block, domain READMEs gone
        for kind in ("literature", "knowledge", "research"):
            for path in (root / kind).glob("*/README.md"):
                if kind != "research":
                    path.unlink()
            (root / kind / "README.md").write_text(f"# {kind}\n", encoding="utf-8")
    return root


@pytest.fixture(scope="module")
def stores(tmp_path_factory) -> dict[str, Path]:
    base = tmp_path_factory.mktemp("index-stores")
    return {
        "corpus-indexed": corpus_store(base / "corpus-indexed", reset=False),
        "corpus-reset": corpus_store(base / "corpus-reset", reset=True),
        "edges": edge_store(base / "edges"),
        **{
            name: edge_store(base / name, {"research/README.md": text})
            for name, text in BAD_MARKERS.items()
        },
    }


def run_python(root: Path, capsys) -> tuple[int, str, str]:
    code = read.cmd_index(argparse.Namespace(root=root))
    captured = capsys.readouterr()
    return code, captured.out, captured.err


def run_binary(binary: Path, root: Path) -> subprocess.CompletedProcess[str]:
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    return subprocess.run(
        [str(binary), "--root", str(root), "index"],
        capture_output=True,
        text=True,
        env=environment,
        check=False,
        timeout=120,
    )


@pytest.mark.parametrize("name", ["corpus-indexed", "corpus-reset", "edges", *BAD_MARKERS])
def test_native_index_writes_what_python_writes(name, stores, mem_binary, tmp_path, capsys):
    python_root, rust_root = tmp_path / "python", tmp_path / "rust"
    copy_tree(stores[name], python_root)
    copy_tree(stores[name], rust_root)
    code, out, err = run_python(python_root, capsys)
    done = run_binary(mem_binary, rust_root)
    assert (done.returncode, done.stdout, done.stderr) == (code, out, err)
    assert snapshot(rust_root) == snapshot(python_root)
    assert ("updated" in out) == (name not in {"corpus-indexed", *BAD_MARKERS})
    if code == 0:
        again = run_binary(mem_binary, rust_root)
        assert (again.returncode, again.stdout, again.stderr) == (0, "", "")


def unmarked(root: Path) -> None:
    (root / "mem-store.yaml").unlink()


def test_native_index_refuses_an_unmarked_store_as_python_does(stores, mem_binary, tmp_path):
    launcher = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
    if not launcher.is_file():
        pytest.skip("no mem-py launcher in this environment")
    results = []
    for name, command in (("python", str(launcher)), ("rust", str(mem_binary))):
        root = tmp_path / name
        copy_tree(stores["edges"], root)
        unmarked(root)
        done = subprocess.run(
            [command, "--root", str(root), "index"],
            capture_output=True,
            text=True,
            env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")},
            check=False,
            timeout=120,
        )
        results.append(((done.returncode, done.stdout, done.stderr), snapshot(root)))
    assert results[0][0][0] == 2
    assert "read-only: it has no mem-store.yaml" in results[0][0][2]
    assert results[0] == results[1]


def no_topics(root: Path) -> None:
    (root / "topics.yaml").unlink()


def binary_topics(root: Path) -> None:
    (root / "topics.yaml").write_bytes(b"computing: {}\n\xff\xfe\n")


@pytest.mark.parametrize(
    ("args", "env", "prepare"),
    [
        (["--bogus"], {}, None),
        (["--"], {}, None),
        (["extra"], {}, None),
        ([], {"MEM_SANDBOX": "1"}, None),
        ([], {}, no_topics),
        ([], {}, binary_topics),
    ],
    ids=[
        "parse-error",
        "double-dash",
        "positional",
        "sandbox",
        "no-topics",
        "non-utf8-topics",
    ],
)
def test_other_calls_run_through_python(args, env, prepare, mem_binary, tmp_path):
    """The binary hands these to `mem-py`: same exit code, stdout, stderr and files as the Python launcher itself."""
    launcher = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
    if not launcher.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir, launcher)
    source = edge_store(tmp_path / "source")
    results = []
    for name, command in (("python", [str(launcher)]), ("rust", [str(bin_dir / "mem")])):
        root = tmp_path / name
        copy_tree(source, root)
        if prepare:
            prepare(root)
        environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")} | env
        done = subprocess.run(
            [*command, "--root", str(root), "index", *args],
            capture_output=True,
            text=True,
            env=environment,
            check=False,
            timeout=120,
        )
        results.append(((done.returncode, done.stdout, done.stderr), snapshot(root)))
    assert_same_outcome(["--root", str(root), "index", *args], results[0][0], results[1][0])
    assert results[0][1] == results[1][1]
