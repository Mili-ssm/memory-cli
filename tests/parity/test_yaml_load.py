"""Differential test of the Rust YAML loader against PyYAML (Task 6 of the Rust port plan).

The hidden `mem __yaml-load --profile safe|hub` entry prints the canonical JSON of what `mem-core` loads; the same
shape comes from the engine's PyYAML loaders (`yaml_canon`). Both must give the same value, or both must refuse the
text. Skipped when the Rust binary cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path

import pytest
from hypothesis import HealthCheck, given, settings
from hypothesis import strategies as st
from memory_cli.core import frontmatter
from parity import corpus, yaml_canon
from support import process_mode

pytestmark = pytest.mark.slow

_BINARY_ENV = os.environ.get(
    "MEM_RUST_BIN"
)  # read at import: the per-test environment drops `MEM_*`


@pytest.fixture(scope="session")
def mem_binary() -> Path:
    try:
        binary = Path(_BINARY_ENV) if _BINARY_ENV else process_mode._build_rust_binary()
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        pytest.skip(f"the Rust binary is not available: {exc}")
    return binary


@pytest.fixture(scope="session")
def rust_load(mem_binary):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}

    def load(text: str, profile: str) -> list | str:
        done = subprocess.run(
            [str(mem_binary), "__yaml-load", "--profile", profile],
            input=text.encode(),
            capture_output=True,
            env=environment,
            check=False,
            timeout=60,
        )
        if done.returncode == 1:
            return yaml_canon.ERROR
        assert done.returncode == 0, done.stderr.decode()
        return json.loads(done.stdout)

    return load


def same(rust_load, text: str, profile: str) -> None:
    ours = rust_load(text, profile)
    theirs = yaml_canon.load(text, profile)
    assert ours == theirs, f"{profile}: {text!r}\nrust:   {ours}\npyyaml: {theirs}"


# Each text is one divergence candidate named for what it probes; the property tests below find more.
SCALARS = {
    "bools": "a: yes\nb: No\nc: ON\nd: off\ne: True\nf: FALSE\ng: y\nh: n\n",
    "nulls": "a: ~\nb: null\nc: Null\nd:\ne: NULL\nf: nil\n",
    "ints": "a: 010\nb: 0x1F\nc: 0b101\nd: 1_000\ne: -0x_f\nf: +5\ng: 0o17\nh: 08\ni: 1:30\nj: -1:30:15\nk: 0\nl: 00\n",
    "big_int": "a: 123456789012345678901234567890\nb: 0xffffffffffffffffffffffff\n",
    "floats": "a: .5\nb: 1.\nc: 1e3\nd: 1.0e+3\ne: 1.0e3\nf: .inf\ng: -.INF\nh: .nan\ni: 1:30.5\nj: 1_0.5\nk: -0.0\n",
    "timestamps": "a: 2026-11-17\nb: 2026-11-17 10:00:00\nc: 2026-1-7T1:02:03.5Z\nd: 2026-11-17 10:00:00 +2\ne: 2026-11-17T10:00:00-05:30\nf: 2001-12-14t21:59:43.10-05:00\ng: 2026-02-30\nh: 2026-11-17 24:00:00\n",
    "quoted_stay_strings": "a: 'yes'\nb: \"2026-11-17\"\nc: '1'\nd: \"~\"\ne: ''\n",
    "unicode": "a: Café ñandú — 日本語 ✓\nb: \"caf\\u00e9 \\U0001F600\"\nc: 'it''s'\n",
    "comments_and_colons": "a: b # c\nb: 'x: y'\nc: x:y\nd: a#b\ne: http://x.y/z\n",
    "block_scalars": "a: |\n  one\n  two\nb: >\n  folded\n  text\nc: |-\n  strip\n",
    "multiline_plain": "a: one\n  two\n  three\n",
    "flow": "a: [1, yes, 'x', {k: v}]\nb: {x: 1, y: [a, b]}\nc: []\nd: {}\n",
    "block_lists": "a:\n  - 1\n  - - nested\n    - 2\n  - k: v\n    w: 2\n",
    "tricky_keys": "yes: 1\n1: a\n~: b\n'quoted': c\n2026-11-17: d\n? complex\n: v\n",
    "duplicate_keys": "a: 1\nb: 2\na: 3\n",
    "colliding_keys": "1: a\ntrue: b\n1.0: c\n0x1: d\n",
    "nan_keys": ".nan: 1\n.nan: 2\n",
    "merge": "base: &b {x: 1, y: 2}\nuse:\n  <<: *b\n  y: 3\nother:\n  <<: [*b, {z: 1}]\n",
    "merge_duplicates": "<<: {a: 1}\na: 2\n",
    "merge_bad": "a:\n  <<: 5\n",
    "value_key": "=: 1\n",
    "value_scalar": "a: =\n",
    "anchors": "a: &x [1, 2]\nb: *x\n",
    "recursive_alias": "a: &a [*a]\n",
    "tags": "a: !!str 5\nb: !!int '7'\nc: !!float 1\nd: !!bool yes\ne: !! 5\nf: ! 5\n",
    "unsupported_tags": "a: !!set {x, y}\n",
    "local_tag": "a: !foo bar\n",
    "python_tag": "a: !!python/object:os.system x\n",
    "unhashable_key": "? [a]\n: 1\n",
    "empty": "",
    "comment_only": "# nothing\n",
    "two_documents": "---\na\n---\nb\n",
    "explicit_end": "a: 1\n...\n",
    "directive": "%YAML 1.1\n---\na: 1\n",
    "scalar_document": "just text\n",
    "list_document": "- a\n- b\n",
    "tab_indent": "\ta: 1\n",
    "tab_after_colon": "a:\tb\n",
    "unclosed_flow": "a: [1, 2\n",
    "bad_indent": "a: 1\n b: 2\n",
    "bad_escape": 'a: "\\q"\n',
    "control_char": "a: \x01\n",
    "crlf_text": "a: 1\r\nb: x\r\n",
    "datetime_keys_one_instant": "? 2026-01-01 01:00:00+01:00\n: a\n? 2026-01-01 00:00:00Z\n: b\n",
    "datetime_keys_naive_and_aware": "? 2026-01-01 00:00:00Z\n: a\n? 2026-01-01 00:00:00\n: b\n",
    "int_at_python_limit": "a: " + "1" * 4300 + "\n",
    "int_over_python_limit": "a: " + "1" * 4301 + "\n",
    "nel_empty_value": "a: \x85b: 2\n",
    "nel_in_quotes": "a: 'x\x85 y'\nb: \"p\x85 q\"\n",
    "nel_in_plain": "a: x\x85y\n",
    "tab_in_flow_after_multibyte": "é✓: [1,\n\t2]\n",
    "tab_block_after_multibyte": "é: 1\néb:\n\tc: 1\n",
    "bom_text": "\ufeffa: 1\n",
}


@pytest.mark.parametrize("profile", ["safe", "hub"])
@pytest.mark.parametrize("name", SCALARS)
def test_known_cases_match_pyyaml(rust_load, name, profile):
    same(rust_load, SCALARS[name], profile)


@pytest.fixture(scope="module")
def corpus_heads(tmp_path_factory) -> list[tuple[str, str]]:
    root = tmp_path_factory.mktemp("yaml-corpus") / "store"
    corpus.build(root)
    heads = []
    for path in sorted(root.rglob("*.md")):
        parts = frontmatter.split(path.read_bytes().decode("utf-8"))
        if parts is not None:
            heads.append((path.relative_to(root).as_posix(), parts.head))
    return heads


@pytest.mark.parametrize("profile", ["safe", "hub"])
def test_every_corpus_record_matches_pyyaml(rust_load, corpus_heads, profile):
    assert len(corpus_heads) > 50
    for name, head in corpus_heads:
        try:
            same(rust_load, head, profile)
        except AssertionError as exc:
            raise AssertionError(f"{name}: {exc}") from exc


# --- property tests -----------------------------------------------------------------------------------------

TRICKY = [
    "yes", "no", "on", "off", "y", "n", "Yes", "NO", "True", "false", "~", "null", "Null", "nil",
    "2026-11-17", "2026-11-17 10:00:00", "2026-1-7T1:02:03.5Z", "2026-13-01", "2026-11-17 10:00:00 +02:00",
    "010", "0o10", "0x1F", "0b11", "1_000", "08", "1:30", "1:30:15", "-1:30", "1:60", "0", "-0", "+1", "12",
    ".5", "1.", "1e3", "1E3", "1.0e+3", "1.0e3", ".inf", "-.inf", ".NaN", "1:30.5", "1_0.5", "-0.0",
    "=", "<<", "a b", "a:b", "a #b", "a#b", "http://x/y", "-", "- a", "é", "日本", "x" * 40, "✓",
]  # fmt: skip
WORDS = st.text(
    alphabet=st.characters(
        codec="utf-8",
        exclude_categories=("Cs", "Cc", "Zl", "Zp", "Cn", "Co"),
        exclude_characters="\ufeff\x85",
    ),
    max_size=12,
)


def quote(text: str, style: str) -> str:
    if style == "single":
        return "'" + text.replace("'", "''").replace("\n", " ") + "'"
    return json.dumps(text, ensure_ascii=style == "ascii")


PLAIN_SAFE = st.sampled_from(
    [t for t in TRICKY if t != "- a" and not t.startswith(("-", "="))] + ["-1:30"]
)
scalar_texts = st.one_of(
    PLAIN_SAFE,
    st.builds(
        quote,
        st.one_of(st.sampled_from(TRICKY), WORDS),
        st.sampled_from(["single", "double", "ascii"]),
    ),
    st.integers(-(10**25), 10**25).map(str),
    st.floats(allow_nan=False).map(repr),
    st.sampled_from(["", "~", "[]", "{}"]),
)
key_texts = st.one_of(
    st.sampled_from([
        "a",
        "b",
        "key",
        "yes",
        "no",
        "1",
        "1.0",
        "true",
        "~",
        "null",
        "2026-11-17",
        "=",
        "<<",
        "é",
        "x y",
    ]),
    st.builds(quote, WORDS, st.sampled_from(["single", "double"])),
)


def inline(text: str) -> str:
    return text if text.strip() else text + " "


def indented(lines: list[str]) -> list[str]:
    return [f"  {line}" for line in lines]


@st.composite
def flow_node(draw) -> list[str]:
    items = draw(
        st.lists(
            scalar_texts.filter(lambda t: not t.startswith(("[", "{")) and "," not in t), max_size=4
        )
    )
    if draw(st.booleans()):
        return ["{" + ", ".join(f"k{i}: {t}" for i, t in enumerate(items)) + "}"]
    return ["[" + ", ".join(items) + "]"]


@st.composite
def block_list(draw, depth: int) -> list[str]:
    out: list[str] = []
    for _ in range(draw(st.integers(1, 3))):
        child = draw(nodes(depth + 1))
        out.append(f"- {child[0]}")
        out.extend(indented(child[1:]))
    return out


@st.composite
def block_map(draw, depth: int) -> list[str]:
    out: list[str] = []
    for _ in range(draw(st.integers(1, 3))):
        key = draw(key_texts)
        child = draw(nodes(depth + 1))
        if len(child) == 1 and not child[0].startswith("- "):
            out.append(f"{key}: {child[0]}")
        else:
            out.append(f"{key}:")
            out.extend(indented(child))
    return out


def nodes(depth: int = 0) -> st.SearchStrategy[list[str]]:
    """Lines of one YAML value: a scalar, a flow collection, or a block collection at deeper indentation."""
    options = [scalar_texts.map(lambda t: [t]), flow_node()]
    if depth < 3:
        options += [block_list(depth), block_map(depth)]
    return st.one_of(options)


frontmatters = st.lists(st.tuples(key_texts, nodes()), min_size=0, max_size=5).map(
    lambda entries: "".join(
        f"{key}: {lines[0]}\n" + "".join(f"  {line}\n" for line in lines[1:])
        if len(lines) == 1 or not lines[0].startswith(("-",))
        else f"{key}:\n" + "".join(f"  {line}\n" for line in lines)
        for key, lines in entries
    )
)

PROPERTY = settings(
    max_examples=int(os.environ.get("YAML_PARITY_EXAMPLES", "300")),
    deadline=None,
    suppress_health_check=[HealthCheck.function_scoped_fixture, HealthCheck.too_slow],
    derandomize=True,
)


@PROPERTY
@given(text=frontmatters, profile=st.sampled_from(["safe", "hub"]))
def test_generated_frontmatter_matches_pyyaml(rust_load, text, profile):
    same(rust_load, text, profile)


@PROPERTY
@given(
    text=st.lists(scalar_texts, min_size=1, max_size=4).map(
        lambda ts: "".join(f"k{i}: {t}\n" for i, t in enumerate(ts))
    )
)
def test_scalar_resolution_matches_pyyaml(rust_load, text):
    for profile in ("safe", "hub"):
        same(rust_load, text, profile)


# Degenerate texts the parsers legitimately split on (documented in `mem_core::yaml`): an empty key written as a bare
# `:`, a comment glued to a closing quote or bracket, bare `-`/`?` and tabs after indicators, odd anchors and tags.
NOISE_ALPHABET = "ab1 :#,*'\"\n~=<[]{}"
KNOWN_SPLITS = re.compile(r"(?<![ \n])#|(?:^|\n|[\[{,]) *:")
NOISE = st.text(alphabet=NOISE_ALPHABET, max_size=40).filter(lambda t: not KNOWN_SPLITS.search(t))


@PROPERTY
@given(text=NOISE, profile=st.sampled_from(["safe", "hub"]))
def test_syntax_noise_matches_pyyaml(rust_load, text, profile):
    """Mostly invalid YAML: the two parsers must agree on what is a document and what is an error."""
    same(rust_load, text, profile)
