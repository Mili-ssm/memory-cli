"""Differential test of the native `mem passages` against the Python launcher (Task 12, `mem passages`).

Each case runs `mem-py` and the Rust binary on the same store and compares exit code, stdout, stderr and the usage log,
then checks the store (files and folders) is as it was: `passages` is read-only. The native cases run a binary with no
`mem-py` beside it, so a deferral fails them; the deferral cases run one with `mem-py` beside it and prove the answer
is Python's and nothing was written.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sysconfig
from pathlib import Path

import pytest
from parity.usage_parity import assert_same_outcome
from parity.write_cli_world import place_launcher

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
PRINT_VARIABLES = ("COLUMNS", "PYTHON_COLORS", "FORCE_COLOR", "NO_COLOR")
QUERIES = [
    "alpha",
    "alpha beta",
    "alpha alpha",
    "ALPHA beta-gamma",
    "the",
    "zeta9 gamma",
    "nomatch",
    "cafe",
    "café über",
    "word",
]
OPTIONS = [
    [],
    ["--count", "1"],
    ["--count", "2", "--words", "50"],
    ["--words", "1"],
    ["--words", "7", "--count", "100"],
    ["--words", "100000"],
    ["--co", "3", "--wo", "120"],
    ["--words", "2", "--count", "1"],
    ["--count=2"],
]
NOTES = ["smith", "literature/q/smith.md", "mdonly", "weird", "empty", "tie", "tiny"]
REFUSALS = [
    ["nosource", "alpha"],
    ["literature/q/nosource.md", "alpha"],
    ["k", "alpha"],
    ["knowledge/q/k.md", "alpha"],
    ["missing", "alpha"],
    ["nested/odd.name", "alpha"],
    ["smi", "alpha"],
    ["s", "alpha"],
    ["smith", "alpha", "--count", "2", "--words", "9"],
]
DEFERRED = [
    # a query with no searchable words: argparse prints the usage of `mem`, laid out differently by each Python
    ["smith", "!!"],
    ["smith", ""],
    ["smith", "  "],
    ["missing", "!!"],
    ["smith", "alpha", "--count", "0"],
    ["smith", "alpha", "--words", "x"],
    ["smith", "alpha", "--count", " 2"],
    ["smith"],
    ["smith", "alpha", "extra"],
    ["smith", "alpha", "--help"],
    ["--help"],
    ["smith", "-x"],
    ["--", "smith", "alpha"],
]
STEM_NAMES = ["missing.", "..", ".hidden"]
LOREM = [
    *("alpha", "beta", "gamma", "delta", "epsilon", "zeta9", "eta", "theta", "iota", "kappa"),
    *("lambda", "mu", "the", "of", "and", "a", "to", "in", "word", "words", "wordy"),
]

# every kind of separator `str.split()` knows, accents, a ligature, a zero-width space and every line ending
WEIRD = (
    "caf\u00e9 \u00fcber alpha\u00a0beta\u2003gamma\u3000delta "
    "\x1czeta9\x1deta\x85theta\u2028iota\u2029alpha\u200bbeta "
    "\ufb01 alpha-beta ALPHA \u0130stanbul na\u00efve alpha\r\nbeta\ralpha "
)


def _text(words: int, seed: int) -> str:
    out = []
    state = seed
    for i in range(words):
        state = (state * 1103515245 + 12345) % 2**31
        word = LOREM[state % len(LOREM)]
        out.extend([word.capitalize() if i % 17 == 0 else word, "\n" if i % 11 == 0 else " "])
    return "".join(out)


def _put(root: Path, rel: str, data: str | bytes) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        path.write_text(data, encoding="utf-8", newline="\n")
    else:
        path.write_bytes(data)


def _literature(slug: str) -> str:
    return f"---\ntitle: Paper {slug}\nauthors: [Ada]\nyear: 2020\nkind: paper\nlevel: basic\ntopics: [queue]\n---\nBody.\n"


def build(root: Path) -> None:
    root.mkdir(parents=True, exist_ok=True)
    _put(root, "topics.yaml", "queue:\n  title: Queue\n")
    for slug in ("smith", "smith2", "mdonly", "weird", "empty", "tie", "tiny", "nosource"):
        _put(root, f"literature/q/{slug}.md", _literature(slug))
    _put(root, "literature/q/odd.name.md", _literature("odd"))
    _put(root, "knowledge/q/k.md", "---\nclaim: A claim\ntopics: [queue]\n---\nBody.\n")
    sources = root / ".sources"
    _put(sources, "smith/small.txt", "alpha beta")
    _put(sources, "smith/big.txt", _text(2600, 7))
    _put(sources, "smith/huge.md", _text(5000, 3))
    _put(sources, "smith/.hidden.txt", _text(100, 5))
    _put(sources, "smith/dir.txt/inner.txt", "x")
    _put(sources, "mdonly/a.md", _text(900, 11))
    _put(sources, "mdonly/b.md", _text(901, 12))
    _put(sources, "mdonly/notes.pdf", "alpha " * 4000)
    _put(sources, "empty/e.txt", "")
    _put(sources, "tiny/t.txt", "alpha")
    # two sources of one size: the name decides; identical windows: the position decides
    _put(sources, "tie/b.txt", "alpha beta " * 400)
    _put(sources, "tie/a.txt", "alpha beta " * 400)
    _put(
        sources,
        "weird/w.txt",
        WEIRD * 120,
    )
    (sources / "weird" / "w2.txt").write_bytes(
        b"\xef\xbb\xbfalpha \xff\xfe beta \xc3 gamma \xed\xa0\x80 \xf0\x9f alpha \xe2\x82 the "
        * 300
    )
    if os.name != "nt":
        (sources / "mdonly" / "link.txt").symlink_to(sources / "smith" / "big.txt")


@pytest.fixture(scope="module")
def store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("passages-cli") / "store"
    build(root)
    return root


@pytest.fixture(scope="module")
def lone(mem_binary, tmp_path_factory) -> list[str]:
    """The binary with no `mem-py` beside it: a call it defers fails."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("passages-lone")
    shutil.copy2(mem_binary, folder / "mem")
    return [str(folder / "mem")]


@pytest.fixture(scope="module")
def beside(mem_binary, tmp_path_factory) -> list[str]:
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("passages-beside")
    shutil.copy2(mem_binary, folder / "mem")
    place_launcher(folder)
    return [str(folder / "mem")]


def listing(root: Path) -> dict[str, bytes | None]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes() if p.is_file() else None
        for p in sorted(root.rglob("*"))
    }


def run(command: list[str], root: Path | None, args: list[str], work: Path, extra=None):
    work.mkdir(parents=True, exist_ok=True)
    environment = {
        k: v for k, v in os.environ.items() if not k.startswith("MEM_") and k not in PRINT_VARIABLES
    }
    environment |= {
        "HOME": str(work),
        "USERPROFILE": str(work),
        "MEM_DATA": str(work / "data"),
        "MEM_TEST_CLOCK": "1",
        "PYTHONUTF8": "1",
    }
    environment |= extra or {}
    root_args = [] if root is None else ["--root", str(root)]
    done = subprocess.run(
        [*command, *root_args, "passages", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="surrogateescape",
        env=environment,
        cwd=work,
        check=False,
        timeout=120,
    )
    log = work / "data" / "usage" / "log.jsonl"
    # the stamp is the one thing the clock pin does not fix (it holds the second)
    written = re.sub(r'"t": "[^"]*"', '"t": "T"', log.read_text("utf-8")) if log.is_file() else None
    return done.returncode, done.stdout, done.stderr, written


def same(commands, root: Path, tmp_path: Path, args: list[str], extra=None):
    before = listing(root)
    python = run([str(LAUNCHER)], root, args, tmp_path / "python", extra)
    rust = run(commands, root, args, tmp_path / "rust", extra)
    assert_same_outcome(["passages", *args], rust, python)
    assert listing(root) == before
    return python


@pytest.mark.parametrize("options", OPTIONS, ids=[" ".join(o) or "plain" for o in OPTIONS])
@pytest.mark.parametrize("query", QUERIES)
def test_passages_prints_what_python_prints(query, options, lone, store, tmp_path):
    same(lone, store, tmp_path, ["smith", query, *options])


@pytest.mark.parametrize("note", NOTES)
@pytest.mark.parametrize("query", ["alpha", "alpha beta the", "café"])
def test_every_kind_of_source_is_read_as_python_reads_it(note, query, lone, store, tmp_path):
    for options in ([], ["--words", "40", "--count", "9"]):
        same(lone, store, tmp_path / " ".join(options), [note, query, *options])


@pytest.mark.parametrize("args", REFUSALS, ids=[" ".join(a) or "none" for a in REFUSALS])
def test_a_refusal_is_python_s(args, lone, store, tmp_path):
    same(lone, store, tmp_path, args)


def test_the_matrix_is_not_vacuous(lone, store, tmp_path):
    """Passages are found, the best windows come in document order, and a miss and a refusal log nothing odd."""
    code, out, _, log = same(lone, store, tmp_path / "a", ["smith", "alpha beta", "--count", "3"])
    assert code == 0 and out.count("== words ") == 3 and '"hits": 3' in (log or "")
    code, out, err, log = same(lone, store, tmp_path / "b", ["smith", "nomatch"])
    assert (code, out, "no matching passage" in err, '"hits": 0' in (log or "")) == (
        0,
        "",
        True,
        True,
    )
    code, _, err, log = same(lone, store, tmp_path / "c", ["nosource", "alpha"])
    assert (code, "no source text" in err, log) == (1, True, None)


def test_an_empty_usage_log_switch_writes_nothing(lone, store, tmp_path):
    code, _, _, log = same(lone, store, tmp_path, ["smith", "alpha"], extra={"MEM_USAGE_LOG": "0"})
    assert (code, log) == (0, None)


def test_a_store_that_is_no_folder_is_refused_as_python_refuses_it(lone, store, tmp_path):
    (tmp_path / "file").write_text("x", encoding="utf-8", newline="\n")
    for root in (tmp_path / "file", tmp_path / "absent"):
        python = run([str(LAUNCHER)], root, ["smith", "alpha"], tmp_path / "python")
        assert run(lone, root, ["smith", "alpha"], tmp_path / "rust") == python
        assert python[0] == 2


@pytest.mark.parametrize(
    ("option", "value"),
    [("--count", "99999999999999999999999"), ("--words", "9223372036854775808")],
)
def test_a_number_beyond_64_bits_is_the_largest_one(option, value, lone, store, tmp_path):
    """Only the usage log differs from Python: it keeps the clamped number."""
    args = ["smith", "alpha", option, value]
    python = run([str(LAUNCHER)], store, args, tmp_path / "python")
    rust = run(lone, store, args, tmp_path / "rust")
    assert rust[:3] == python[:3]
    assert rust[0] == 0 and str(2**63 - 1) in (rust[3] or "")


@pytest.mark.parametrize("args", DEFERRED, ids=[" ".join(a) or "none" for a in DEFERRED])
def test_what_argparse_or_pathlib_words_is_left_to_python(args, beside, store, tmp_path):
    same(beside, store, tmp_path, args)


@pytest.mark.parametrize("name", STEM_NAMES)
def test_a_note_name_pathlib_words_its_own_way_is_refused_as_python_refuses_it(
    name, lone, store, tmp_path
):
    """Python 3.12 and 3.15 differ on the stem of `missing.`: the exit status, the streams' emptiness, the name and
    the log hold on both."""
    before = listing(store)
    python = run([str(LAUNCHER)], store, [name, "alpha"], tmp_path / "python")
    rust = run(lone, store, [name, "alpha"], tmp_path / "rust")
    assert (rust[0], rust[1], rust[3]) == (python[0], python[1], python[3]) == (1, "", None)
    assert f"no source text for {name}:" in rust[2]
    assert f"no source text for {name}:" in python[2]
    assert listing(store) == before


@pytest.mark.parametrize("variable", PRINT_VARIABLES)
def test_a_usage_error_where_the_print_may_differ_is_left_to_python(
    variable, lone, store, tmp_path
):
    """The binary answers it whatever the variable says; Python may wrap or colour its own usage."""
    args, extra = ["smith", "!!"], {variable: "40"}
    python = run([str(LAUNCHER)], store, args, tmp_path / "python", extra)
    rust = run(lone, store, args, tmp_path / "rust", extra)
    assert (rust[0], rust[1], rust[3]) == (python[0], python[1], python[3]) == (2, "", None)
    for err in (python[2], rust[2]):
        assert "query has no searchable words" in err, err


def _store_with_odd_names(root: Path, chosen: bool) -> None:
    """A literature note whose source folder holds a name that is not UTF-8: the largest file, or a smaller one."""
    build_root = root
    _put(build_root, "topics.yaml", "queue:\n  title: Queue\n")
    _put(build_root, "literature/q/odd.md", _literature("odd"))
    folder = build_root / ".sources" / "odd"
    _put(folder, "plain.txt", _text(300, 1))
    odd = os.fsencode(folder) + b"/big\xff.txt"
    try:  # Windows names are UTF-16: such a name cannot even be decoded there
        Path(os.fsdecode(odd)).write_text(_text(900 if chosen else 50, 2), encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        pytest.skip("this file system refuses a name that is not UTF-8")


@pytest.mark.parametrize("query", ["alpha", "zzzz"], ids=["found", "no-passage"])
def test_a_source_name_that_is_not_utf8_prints_as_python_prints_it(query, lone, tmp_path):
    r"""The name's byte reaches standard output as it is; standard error spells it `\udcff` escaped."""
    root = tmp_path / "store"
    _store_with_odd_names(root, chosen=True)
    code, out, err, log = same(lone, root, tmp_path / "run", ["odd", query])
    assert code == 0 and log is not None
    assert ("big\udcff" in out) if query == "alpha" else ("big\\udcff" in err)


def test_a_source_name_that_is_not_utf8_is_printed_whatever_the_streams_encoding(lone, tmp_path):
    root = tmp_path / "store"
    _store_with_odd_names(root, chosen=True)
    env = {"PYTHONUTF8": "0", "LC_ALL": "C"}
    done = run(lone, root, ["odd", "alpha"], tmp_path / "run", env)
    assert done[0] == 0 and "big\udcff" in done[1], done
    assert done[1] == run(lone, root, ["odd", "alpha"], tmp_path / "utf8")[1]


def test_a_name_that_is_not_utf8_and_not_chosen_changes_nothing(lone, tmp_path):
    root = tmp_path / "store"
    _store_with_odd_names(root, chosen=False)
    code, out, _, _ = same(lone, root, tmp_path / "run", ["odd", "alpha"])
    assert code == 0 and "plain.txt" in out
