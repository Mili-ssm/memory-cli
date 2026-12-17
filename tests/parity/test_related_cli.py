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
from parity.usage_parity import assert_same_outcome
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


def build_matcher(root: Path) -> None:
    """Subjects whose names hold what the matcher reads by hand (`_`, `-`, `'`, `J.`, a lowercase surname, blanks)."""
    root.mkdir(parents=True, exist_ok=True)
    _put(root, "topics.yaml", search_store.TOPICS)
    for slug, title in [
        ("underscore", "Alpha_Beta gamma delta epsilon"),
        ("hyphen", "Well-known retry the cache"),
        ("apostrophe", "Don't retry the cache queue"),
    ]:
        _put(root, f"knowledge/cache/{slug}.md", _knowledge(title, "Subject."))
    for slug, authors, year in [
        ("initial", "[Ada J.]", "year: 2020\n"),
        ("oneil", "[Pat O'Neil]", "year: 2021\n"),
        ("blank", "['']", "year: 2020\n"),
        ("spaces", "['  ']", "year: 2020\n"),
        ("lower", "[ada smith]", "year: 2022\n"),
        ("octal", "[Ann Brown]", "year: 02020\n"),
        ("float", "[Ann Brown]", "year: 2020.0\n"),
        ("float-negative", "[Ann Brown]", "year: -1.5\n"),
        ("float-exponent", "[Ann Brown]", "year: 1.0e+22\n"),
        ("quoted", "[Ann Brown]", 'year: "2020"\n'),
    ]:
        _put(
            root,
            f"literature/queue/{slug}.md",
            _literature(f"Paper {slug}", authors, year, "Abstract."),
        )
    for slug, body in [
        ("m-underscore", "alpha_beta gamma delta epsilon and ALPHA_BETA Gamma DELTA epsilon"),
        ("m-underscore-split", "alpha beta gamma delta epsilon"),
        ("m-hyphen", "well known retry the cache"),
        ("m-hyphen-kept", "well-known retry the cache"),
        ("m-apostrophe", "Don't retry the cache queue"),
        ("m-apostrophe-curly", "Don\u2019t retry the cache queue"),
        ("m-initial", "J.2020 only"),
        ("m-initial-space", "J. 2020 only"),
        ("m-initial-inside", "xJ.5 2020"),
        ("m-oneil", "O'Neil said 2021"),
        ("m-oneil-bare", "Neil 2021"),
        ("m-lower", "smith 2022 and Smith 2022"),
        ("m-lower-cap", "Smith 2022"),
        ("m-cr", "Smith 2022\rsmith\r2022 and J.\r2020 Brown\r1040"),
        ("m-control", "retry\x01the\x02cache\x1fqueue and smith\x01\x7f2022 Brown\x0c2020"),
        ("m-float", "Brown x-1.5 and Brown 1e+22 and Brown 1.5"),
        ("m-float-int", "Brown 2020 and Brown 1.5 and Brown 10000000000000000000000"),
        ("m-year", "Brown 1040 Brown 02020 Brown 2020 Brown 2020.0 Brown None"),
        ("m-nbsp-link", "[x](\u00a0subject.md\u00a0) smith 2022 [y](\u2028linked.md\u2029)"),
        ("m-gap-40", "smith " + "z" * 38 + " 2022"),
        ("m-gap-41", "smith " + "z" * 39 + " 2022"),
    ]:
        _put(root, f"knowledge/cache/{slug}.md", _knowledge(slug, body))


def _bad_note(root: Path) -> None:
    (root / "knowledge/cache/bad.md").write_bytes(b"---\nclaim: \xff\n---\nbody\n")


def _yaml_note(root: Path) -> None:
    _put(root, "knowledge/cache/bad.md", "---\nclaim: [unclosed\n---\nbody\n")


def _folder_topics(root: Path) -> None:
    (root / "topics.yaml").unlink()
    (root / "topics.yaml").mkdir()


BREAKS = {
    "missing": lambda root: (root / "topics.yaml").unlink(),
    "list": lambda root: (root / "topics.yaml").write_text("- a\n- b\n", encoding="utf-8"),
    "binary": lambda root: (root / "topics.yaml").write_bytes(b"cache: \xff\xfe\n"),
    "yaml": lambda root: (root / "topics.yaml").write_text("cache: [unclosed\n", encoding="utf-8"),
    "folder": _folder_topics,
    "bad-note": _bad_note,
    "yaml-note": _yaml_note,
}


def break_topics(root: Path, how: str) -> None:
    """A copy of the plain store whose `topics.yaml` or a note Python rejects in its own words."""
    build_plain(root)
    BREAKS[how](root)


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
    build_matcher(base / "matcher")
    for how in BREAKS:
        break_topics(base / f"topics-{how}", how)
    names = ("rich", "plain", "accent", "matcher", *(f"topics-{how}" for how in BREAKS))
    return {name: base / name for name in names}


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
    assert_same_outcome(["related", *args], rust, python)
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


MATCHER_SUBJECTS = [
    "knowledge/cache/underscore.md",
    "knowledge/cache/hyphen.md",
    "knowledge/cache/apostrophe.md",
    "literature/queue/initial.md",
    "literature/queue/oneil.md",
    "literature/queue/blank.md",
    "literature/queue/spaces.md",
    "literature/queue/lower.md",
    "literature/queue/octal.md",
    "literature/queue/quoted.md",
]


@pytest.mark.parametrize("subject", MATCHER_SUBJECTS)
def test_unlinked_mentions_matcher_branches_match_python(subject, lone, stores, tmp_path):
    """`_`, `-`, `'`, a surname `J.` or `O'Neil`, blank authors, a lowercase surname, CR and control characters,
    a gap of 40 and of 41, and a link padded with Unicode space, all natively."""
    same(lone, "matcher", stores, tmp_path, [subject, "--unlinked-mentions", "--detail", "paths"])


@pytest.mark.parametrize(
    ("subject", "expected"),
    [
        ("knowledge/cache/underscore.md", ["m-underscore"]),
        ("knowledge/cache/hyphen.md", ["m-hyphen-kept", "m-hyphen"]),
        ("knowledge/cache/apostrophe.md", ["m-apostrophe-curly", "m-apostrophe"]),
        ("literature/queue/initial.md", ["m-initial"]),
        ("literature/queue/oneil.md", ["m-oneil"]),
        ("literature/queue/blank.md", []),
        ("literature/queue/lower.md", ["m-control", "m-cr", "m-gap-40", "m-lower", "m-nbsp-link"]),
    ],
)
def test_matcher_cases_find_something(subject, expected, lone, stores, tmp_path):
    """The matcher cases are not vacuous: what Python finds is what the case expects."""
    _, out, _ = same(
        lone, "matcher", stores, tmp_path, [subject, "--unlinked-mentions", "--detail", "paths"]
    )
    found = [line.split("\t")[1].rsplit("/", 1)[1].removesuffix(".md") for line in out.splitlines()]
    assert found == expected


@pytest.mark.parametrize(
    ("subject", "expected"),
    [
        ("literature/queue/float.md", ["m-year"]),
        ("literature/queue/float-negative.md", ["m-float"]),
        ("literature/queue/float-exponent.md", ["m-float"]),
    ],
)
def test_unlinked_mentions_of_a_float_year_run_natively(subject, expected, lone, stores, tmp_path):
    """A float year is looked for as Python's `str` writes it (`-1.5`, `1e+22`)."""
    _, out, _ = same(
        lone, "matcher", stores, tmp_path, [subject, "--unlinked-mentions", "--detail", "paths"]
    )
    found = [line.split("\t")[1].rsplit("/", 1)[1].removesuffix(".md") for line in out.splitlines()]
    assert found == expected


# The breaks whose error is printed natively with libyaml's words; every other one may be handed over.
NATIVE_BREAKS = {"yaml", "yaml-note"}


@pytest.mark.parametrize("how", list(BREAKS))
def test_related_over_a_broken_store_matches_python(how, beside, lone, tmp_path, stores):
    """The errors the corpus load can raise are printed natively with Python's words, or handed over."""
    for flags in ([], ["--unlinked-mentions"]):
        args = ["knowledge/cache/subject.md", *flags]
        python = same(beside, f"topics-{how}", stores, tmp_path / "beside", args)
        code, out, err = run(lone, stores[f"topics-{how}"], args, tmp_path / "lone")
        if "mem-py" in err:
            assert how not in NATIVE_BREAKS
            assert code != 0
        else:
            assert (code, out, err) == python
