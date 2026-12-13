"""Differential test of the native `mem related` against the Python launcher (R10 of the Rust port plan).

Each case runs `mem-py` and the Rust binary on the same store and compares exit code, stdout and stderr, then checks
the store (files and folders) is as it was: `related` is read-only. The native cases run a binary with no `mem-py`
beside it, so a deferral fails them. Two stores: a rich one (`search_store`, with accents, links of every shape and a
skipped note) for the links, backlinks and similar notes, and an ASCII one for `--unlinked-mentions`, which the
binary matches by hand and hands over for text outside ASCII and a few punctuation ranges.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sysconfig
from pathlib import Path

import pytest
from parity import search_store
from parity.write_cli_world import place_launcher

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
RICH_PATHS = [
    "knowledge/cache/links.md",
    "linked-back",
    "knowledge/cache/title-only.md",
    "knowledge/cache/a-copy.md",
    "literature/queue/paper.md",
    "research/2026-12-cache/README.md",
    "knowledge/shard/in-shard",
    "r00",
]
RICH_FLAGS = [
    [],
    ["--limit", "2"],
    ["--limit", "20"],
    ["--detail", "paths"],
    ["--detail", "facts"],
    ["--detail", "snippet", "--limit", "3"],
    ["--detail", "summary"],
    ["--superseded"],
    ["--superseded", "--detail", "paths", "--limit", "50"],
    ["--lim", "2"],
    ["--sup"],
]
PLAIN_PATHS = [
    "knowledge/cache/subject.md",
    "literature/queue/smith2020.md",
    "literature/queue/jones.md",
    "literature/queue/nobody.md",
    "knowledge/cache/short-title.md",
    "knowledge/cache/linker.md",
]
MENTION_FLAGS = [
    ["--unlinked-mentions"],
    ["--unlinked-mentions", "--detail", "paths"],
    ["--unlinked-mentions", "--detail", "snippet"],
    ["--unlinked-mentions", "--superseded"],
]


def _knowledge(title: str, body: str, extra: str = "") -> str:
    return f"---\nclaim: {title}\ntopics: [cache]\nconfidence: high\nlevel: basic\n{extra}---\n{body}\n"


def _literature(title: str, authors: str, year: str, body: str) -> str:
    return (
        f"---\ntitle: {title}\nauthors: {authors}\n{year}kind: paper\nlevel: basic\n"
        f"topics: [queue]\n---\n{body}\n"
    )


def _put(root: Path, rel: str, text: str) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def build_plain(root: Path) -> None:
    """Notes that name each other: a phrase title, `Surname ... YEAR`, links that hide a mention, a superseded one."""
    root.mkdir(parents=True, exist_ok=True)
    _put(root, "topics.yaml", search_store.TOPICS)
    phrase = "Retry the cache queue with a token"
    _put(
        root,
        "knowledge/cache/subject.md",
        _knowledge(phrase, "Body of the subject.\n\n[o](linked-out.md)"),
    )
    _put(
        root, "knowledge/cache/linked-out.md", _knowledge("Linked out", "Retry cache queue token.")
    )
    _put(
        root,
        "knowledge/cache/mentioner.md",
        _knowledge("Mentions it", "We rely on RETRY the  cache\nqueue with a TOKEN here."),
    )
    _put(
        root,
        "knowledge/cache/part-word.md",
        _knowledge("Not a phrase", "retry the cache queue with a tokens"),
    )
    _put(
        root,
        "knowledge/cache/linker.md",
        _knowledge("Links and names", "[x](subject.md) retry the cache queue with a token"),
    )
    _put(
        root,
        "knowledge/cache/label-only.md",
        _knowledge("Label only", "[Retry the cache queue with a token](short-title.md)"),
    )
    _put(root, "knowledge/cache/short-title.md", _knowledge("Short title here", "Short title here"))
    _put(
        root,
        "knowledge/cache/old.md",
        _knowledge("Old", "retry the cache queue with a token", "superseded_by: subject\n"),
    )
    _put(root, "knowledge/cache/unclosed.md", "---\nclaim: cache\n")
    _put(
        root,
        "literature/queue/smith2020.md",
        _literature("Queue theory", "[Ada Smith, Bob]", "year: 2020\n", "Abstract."),
    )
    _put(
        root,
        "literature/queue/jones.md",
        _literature("Jones paper", "[Carl Q. Jones]", "year: '1999'\n", "Abstract."),
    )
    _put(root, "literature/queue/nobody.md", _literature("Nobody paper", "[]", "", "Abstract."))
    _put(
        root,
        "knowledge/cache/cites-smith.md",
        _knowledge("Cites", "As Smith (see the later survey, 2020) says; also Jones, 1999."),
    )
    _put(root, "knowledge/cache/far-smith.md", _knowledge("Far", "Smith " + "x" * 39 + " 2020"))
    _put(root, "knowledge/cache/near-smith.md", _knowledge("Near", "Smith\n" + "y" * 38 + " 2020"))
    _put(
        root,
        "knowledge/cache/word-smith.md",
        _knowledge("Word", "Smithy said in 2020 and Smith in 20201"),
    )
    _put(root, "knowledge/cache/none-year.md", _knowledge("None year", "nobody None"))
    _put(
        root,
        "knowledge/cache/dash.md",
        _knowledge("Dashes", "retry — the “cache” queue → with a token"),
    )


@pytest.fixture(scope="module")
def stores(tmp_path_factory) -> dict[str, Path]:
    base = tmp_path_factory.mktemp("related-cli")
    search_store.build(base / "rich", extra=30)
    build_plain(base / "plain")
    build_plain(base / "accent")
    _put(
        base / "accent",
        "knowledge/cache/naive.md",
        _knowledge("Naive", "retry the cache queue with a token naïve"),
    )
    return {name: base / name for name in ("rich", "plain", "accent")}


@pytest.fixture(scope="module")
def lone(mem_binary, tmp_path_factory) -> list[str]:
    """The binary with no `mem-py` beside it: a call it defers fails."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("related-lone")
    shutil.copy2(mem_binary, folder / "mem")
    return [str(folder / "mem")]


@pytest.fixture(scope="module")
def beside(mem_binary, tmp_path_factory) -> list[str]:
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("related-beside")
    shutil.copy2(mem_binary, folder / "mem")
    place_launcher(folder)
    return [str(folder / "mem")]


def listing(root: Path) -> dict[str, bytes | None]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes() if p.is_file() else None
        for p in sorted(root.rglob("*"))
    }


def run(command: list[str], root: Path | None, args: list[str], work: Path):
    work.mkdir(parents=True, exist_ok=True)
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= {
        "HOME": str(work),
        "USERPROFILE": str(work),
        "MEM_DATA": str(work / "data"),
        "MEM_TEST_CLOCK": "1",
        "PYTHONUTF8": "1",
    }
    root_args = [] if root is None else ["--root", str(root)]
    done = subprocess.run(
        [*command, *root_args, "related", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=environment,
        cwd=work,
        check=False,
        timeout=120,
    )
    return done.returncode, done.stdout, done.stderr


def same(commands, name, stores, tmp_path, args):
    root = stores[name]
    before = listing(root)
    python = run([str(LAUNCHER)], root, args, tmp_path / "python")
    rust = run(commands, root, args, tmp_path / "rust")
    assert rust == python
    assert listing(root) == before
    return python


@pytest.mark.parametrize("flags", RICH_FLAGS, ids=[" ".join(f) or "plain" for f in RICH_FLAGS])
@pytest.mark.parametrize("path", RICH_PATHS)
def test_related_prints_what_python_prints(path, flags, lone, stores, tmp_path):
    same(lone, "rich", stores, tmp_path, [path, *flags])


@pytest.mark.parametrize("flags", [[], *MENTION_FLAGS], ids=lambda f: " ".join(f) or "plain")
@pytest.mark.parametrize("path", PLAIN_PATHS)
def test_related_in_an_ascii_store_runs_natively(path, flags, lone, stores, tmp_path):
    same(lone, "plain", stores, tmp_path, [path, *flags])


def test_unlinked_mentions_find_the_names(lone, stores, tmp_path):
    """The matrix is not vacuous: the phrase, the surname and year, and the punctuated text are found."""
    _, out, _ = same(
        lone,
        "plain",
        stores,
        tmp_path / "a",
        ["knowledge/cache/subject.md", "--unlinked-mentions", "--detail", "paths"],
    )
    assert out.splitlines() == [
        "mentions\tknowledge/cache/dash.md",
        "mentions\tknowledge/cache/mentioner.md",
    ]
    _, out, _ = same(
        lone,
        "plain",
        stores,
        tmp_path / "b",
        ["literature/queue/smith2020.md", "--unlinked-mentions", "--detail", "paths"],
    )
    assert "knowledge/cache/cites-smith.md" in out
    assert "knowledge/cache/near-smith.md" in out
    assert "knowledge/cache/far-smith.md" not in out


@pytest.mark.parametrize(
    "args",
    [
        ["m:abc"],
        ["no-such-note"],
        ["knowledge/cache"],
        ["knowledge/cache/missing.md"],
        ["cache-"],
        ["knowledge/cache/old.md"],
        ["knowledge/cache/old.md", "--superseded"],
        ["knowledge/cache/unclosed.md"],
        ["knowledge/cache/links.md", "--detail", "paths", "--limit", "1"],
    ],
    ids=" ".join,
)
@pytest.mark.parametrize("name", ["rich", "plain"])
def test_related_refusals_and_odd_calls_match(args, name, lone, stores, tmp_path):
    same(lone, name, stores, tmp_path, args)


@pytest.mark.parametrize(
    "args",
    [
        [],
        ["--limit", "0", "x"],
        ["x", "--limit", "abc"],
        ["x", "--detail", "bogus"],
        ["a", "b"],
        ["x", "--unknown"],
        ["x", "--limit=2"],
        ["--", "x"],
        ["--help"],
        ["knowledge/cache/links.md", "--help"],
        ["-h"],
    ],
    ids=lambda a: " ".join(a) or "no-arguments",
)
def test_related_calls_argparse_words_are_answered_as_python_does(args, beside, stores, tmp_path):
    same(beside, "rich", stores, tmp_path, args)


@pytest.mark.parametrize("flags", MENTION_FLAGS, ids=" ".join)
def test_unlinked_mentions_over_other_text_are_handed_over(flags, beside, lone, stores, tmp_path):
    """Accents and the like are outside what the matcher reproduces: the binary hands the call over, and prints what Python does."""
    args = ["knowledge/cache/subject.md", *flags]
    same(beside, "accent", stores, tmp_path / "beside", args)
    code, _, err = run(lone, stores["accent"], args, tmp_path / "lone")
    assert code != 0
    assert "mem-py" in err


def test_unlinked_mentions_of_the_rich_store_are_handed_over(beside, stores, tmp_path):
    same(beside, "rich", stores, tmp_path, ["knowledge/cache/links.md", "--unlinked-mentions"])


def test_no_store_is_refused_as_python_refuses_it(lone, stores, tmp_path):
    python = run([str(LAUNCHER)], None, ["x"], tmp_path / "python")
    assert run(lone, None, ["x"], tmp_path / "rust") == python
    assert python[0] == 2
