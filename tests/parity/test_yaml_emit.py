"""Differential test of the Rust YAML writer against PyYAML (Task 6b of the Rust port plan).

The hidden `mem __yaml-dump --style A|B|C` entry writes the canonical JSON of a value as YAML (`mem_core::yaml::dump`).
The owner's acceptance is not byte parity but, for every record: (1) the engine's Safe and Hub loaders read from the
Rust text the values they read from PyYAML's text, (2) writing what was written gives the same bytes (no git churn),
(3) plain block YAML. The byte-match rate against `yaml.safe_dump` is reported, and pinned only for the corpus.
Skipped when the Rust binary cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import datetime
import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
import yaml
from hypothesis import HealthCheck, example, given, settings
from hypothesis import strategies as st
from memory_cli.core.yaml_load import safe_load
from parity import yaml_canon

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

STYLES = {
    "A": False,
    "B": None,
    "C": True,
}  # style letter -> `default_flow_style` of the engine call site


def pyyaml_dump(value: Any, style: str) -> str:
    return yaml.safe_dump(
        value, sort_keys=False, allow_unicode=True, width=10**6, default_flow_style=STYLES[style]
    )


def _environment() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}


@pytest.fixture(scope="session")
def rust_dump(mem_binary: Path) -> Callable[[Any, str], str]:
    environment = _environment()

    def dump(canonical: list, style: str) -> str:
        done = subprocess.run(
            [str(mem_binary), "__yaml-dump", "--style", style],
            input=json.dumps(canonical).encode(),
            capture_output=True,
            env=environment,
            check=False,
            timeout=60,
        )
        assert done.returncode == 0, done.stderr.decode()
        return done.stdout.decode("utf-8")

    return dump


def check_contract(rust_dump: Callable[[Any, str], str], value: Any, style: str) -> tuple[str, str]:
    """Asserts the three acceptance criteria for `value`; returns the Rust and the PyYAML text."""
    canonical = yaml_canon.canonical(value)
    ours = rust_dump(canonical, style)
    theirs = pyyaml_dump(value, style)
    # (1) the same values from both loaders; PyYAML's own text is the reference for Hub, the value itself for Safe
    assert yaml_canon.load(ours, "safe") == canonical, f"safe: {ours!r}"
    if (
        yaml_canon.load(theirs, "safe") == canonical
    ):  # PyYAML's text is not always faithful (NEL, LS, PS)
        assert yaml_canon.load(ours, "hub") == yaml_canon.load(theirs, "hub"), f"hub: {ours!r}"
    # (2) a byte fixpoint
    assert rust_dump(yaml_canon.load(ours, "safe"), style) == ours, f"fixpoint: {ours!r}"
    # (3) readable: no line folding (PyYAML's width is the same) and no flow at the top of a block document
    assert len(ours.splitlines()) <= len(theirs.splitlines()), f"folded: {ours!r}"
    if style == "A":
        assert not ours.startswith(("{", "[")), ours
    return ours, theirs


@pytest.mark.parametrize("style", ["A", "B"])
def test_every_corpus_record_is_written_within_the_contract(rust_dump, corpus_heads, style):
    assert len(corpus_heads) > 50
    same = written = 0
    for name, head in corpus_heads:
        value = safe_load(head)
        if not isinstance(value, dict):
            continue
        written += 1
        try:
            ours, theirs = check_contract(rust_dump, value, style)
        except AssertionError as exc:
            raise AssertionError(f"{name}: {exc}") from exc
        same += ours == theirs
    # Pinned on purpose: the corpus holds engine-written records, and byte equality with PyYAML means the first
    # Rust rewrite of an existing store makes no one-time diff. Generated records only need the contract above.
    assert same == written, f"{same} of {written} corpus heads match PyYAML bytes"


# One case per accepted divergence of `mem_core::yaml::dump` from `yaml.safe_dump` (pinned by Rust golden tests too).
@pytest.mark.parametrize(
    ("text", "kept"),
    [
        ("\U0001f600 emoji\t", '"\U0001f600 emoji\\t"'),  # PyYAML escapes `\U0001F600`
        ("a\x85b\u2028c\u2029d", '"a\\Nb\\Lc\\Pd"'),  # PyYAML single-quotes them and loses them
    ],
)
def test_accepted_divergences_stay_readable_and_exact(rust_dump, text, kept):
    value = {"k": text}
    ours, theirs = check_contract(rust_dump, value, "A")
    assert ours == f"k: {kept}\n"
    assert ours != theirs
    # the Hub loader too reads exactly the value, whatever PyYAML's own text does
    assert yaml_canon.load(ours, "hub") == yaml_canon.canonical(value)


# Characters one might expect to differ (libyaml and PyYAML both treat them as printable, or both escape them).
@pytest.mark.parametrize("char", ["\xa0", "\u3000", "\u2003", "\u200b", "\ufeff", "\x7f", "\r"])
def test_other_special_characters_match_pyyaml_bytes(rust_dump, char):
    for text in (f"a{char}b", char, f"{char}a", f"a{char}"):
        ours, theirs = check_contract(rust_dump, {"k": text}, "A")
        assert ours == theirs, text


_FIRST, _LAST = datetime.datetime(1000, 1, 1), datetime.datetime(2999, 12, 31, 23, 59, 59)
DATETIMES = st.one_of(
    st.datetimes(min_value=_FIRST, max_value=_LAST),
    st.datetimes(
        min_value=_FIRST,
        max_value=_LAST,
        timezones=st.integers(-23 * 60 - 59, 23 * 60 + 59).map(
            lambda minutes: datetime.timezone(datetime.timedelta(minutes=minutes))
        ),
    ),
)


@settings(
    max_examples=int(os.environ.get("YAML_PARITY_EXAMPLES", "300")),
    deadline=None,
    suppress_health_check=[HealthCheck.function_scoped_fixture],
    derandomize=True,
)
@example(value=datetime.datetime(2026, 12, 1, 10, 0, 0))
@example(value=datetime.datetime(2026, 12, 1, 10, 0, 0, 250000, datetime.UTC))
@given(value=DATETIMES)
def test_a_datetime_in_a_block_record_is_written_exactly_as_pyyaml_does(rust_dump, value):
    record = {
        "reviewed": value,
        "list": [value + datetime.timedelta(0)],
    }  # a copy: one object would get an anchor
    ours, theirs = check_contract(rust_dump, record, "A")
    assert ours == theirs


# Every spelling of a timestamp the loader accepts, in the record shapes the writer meets: loaded from the text (so the
# Rust timestamp parser runs, not only the canonical form) and written back, the bytes are Python's or the shape is refused.
TIMESTAMPS = [
    "2026-12-01T10:00:00Z", "2026-12-01T10:00:00+05", "2026-12-01T10:00:00+05:30", "2026-12-01T10:00:00-05:30",
    "2026-12-01T10:00:00 +05:30", "2026-12-01T10:00:00  \t +05:30", "2026-12-01 10:00:00 Z", "2026-12-01t10:00:00z",
    "2026-12-01 10:00:00", "2026-12-01T10:00:00.1Z", "2026-12-01T10:00:00.10", "2026-12-01T10:00:00.123456",
    "2026-12-01T10:00:00.1234567", "2026-12-01T10:00:00.123456789+01:00", "2026-12-01T10:00:00.000000100",
    "2026-1-5T9:00:00", "2026-1-5 9:00:00", "2026-12-01T9:00:00", "2026-12-01T10:00:00+05:75",
    "2026-12-01T10:00:00+05:60", "2026-12-01T10:00:00-0530", "2026-12-01", "'2026-12-01T10:00:00Z'",
    "2026-12-01T10:00:00+23:59", "2026-12-01T10:00:00+24:00", "2026-12-01T24:00:00", "2026-12-01T10:60:00",
]  # fmt: skip
TIMESTAMP_SHAPES = {
    "scalar": "k: {t}\n",
    "list": "k:\n  - {t}\n  - {t}\n",
    "nested": "k:\n  a:\n    b: {t}\n",
    "flow": "k: [{t}]\n",
    "key": "{t}: 1\n",
}


@pytest.mark.parametrize("shape", sorted(TIMESTAMP_SHAPES))
@pytest.mark.parametrize("stamp", TIMESTAMPS)
def test_a_timestamp_loaded_from_text_is_written_as_pyyaml_does(mem_binary, stamp, shape):
    text = TIMESTAMP_SHAPES[shape].format(t=stamp)
    loaded = yaml_canon.load(text, "safe")
    if loaded == yaml_canon.ERROR:
        return
    rust_load = subprocess.run(
        [str(mem_binary), "__yaml-load", "--profile", "safe"],
        input=text.encode(),
        capture_output=True,
        env=_environment(),
        check=False,
        timeout=60,
    )
    assert rust_load.returncode == 0, f"{text!r}: {rust_load.stderr.decode()}"
    assert json.loads(rust_load.stdout) == loaded, text
    value = safe_load(text)
    expected = pyyaml_dump(value, "A")
    # a flow-written value is refused by the port (a datetime in flow layout); in block layout the bytes are Python's
    done = subprocess.run(
        [str(mem_binary), "__yaml-dump", "--style", "A"],
        input=rust_load.stdout,
        capture_output=True,
        env=_environment(),
        check=False,
        timeout=60,
    )
    assert done.returncode == 0, f"{text!r}: {done.stderr.decode()}"
    assert done.stdout.decode() == expected, text


@pytest.mark.parametrize("style", ["B", "C"])
def test_a_datetime_in_a_flow_layout_is_refused(mem_binary, style):
    done = subprocess.run(
        [str(mem_binary), "__yaml-dump", "--style", style],
        input=json.dumps(["list", [["datetime", "2026-12-05T08:20:41.000000", None]]]).encode(),
        capture_output=True,
        env=_environment(),
        check=False,
        timeout=60,
    )
    assert done.returncode == 1


# --- property test -----------------------------------------------------------------------------------------

TRICKY = [
    "yes", "No", "ON", "off", "y", "~", "null", "2026-11-17", "2026-11", "010", "0x1F", "1_000", "1:30", "1.5",
    "1.5.0", "1e3", ".inf", ".NaN", "=", "<<", "a: b", "a:b", "a #b", "a#b", "- a", "-", "?a", "? a", "[a]",
    "{a}", "|", ">a", "!a", "&a", "*a", "%a", "@a", "`a", "'q'", '"q"', "it's", "", " ", "  pad", "pad  ",
    "a\tb", "a\nb", "a\n", "\n", "é ✓ 日本", "\U0001f600", "\x85", "\u2028", "---", "...", "x" * 80,
]  # fmt: skip
TEXTS = st.one_of(
    st.sampled_from(TRICKY),
    st.text(
        alphabet=st.characters(exclude_categories=("Cs",), exclude_characters="\x00"), max_size=14
    ),
    st.lists(st.sampled_from(TRICKY), min_size=2, max_size=4).map("".join),
)
FLOATS = st.floats(allow_nan=True, allow_infinity=True)
DATES = st.dates(min_value=datetime.date(1000, 1, 1), max_value=datetime.date(2999, 12, 31))
SCALARS = st.one_of(
    TEXTS,
    st.integers(-(10**25), 10**25),
    FLOATS,
    st.booleans(),
    st.none(),
    DATES,
)
# A key holding CR is written `? "\r"` by libyaml and simple by PyYAML (a documented divergence): no CR in keys.
KEYS = TEXTS.filter(lambda text: "\r" not in text)
VALUES = st.recursive(
    SCALARS,
    lambda children: st.one_of(
        st.lists(children, max_size=4),
        st.dictionaries(KEYS, children, max_size=4),
    ),
    max_leaves=12,
)
RECORDS = st.dictionaries(KEYS, VALUES, min_size=1, max_size=5)
FLOAT_RECORDS = st.dictionaries(st.sampled_from("abcde"), FLOATS, min_size=1)

PROPERTY = settings(
    max_examples=int(os.environ.get("YAML_PARITY_EXAMPLES", "300")),
    deadline=None,
    suppress_health_check=[HealthCheck.function_scoped_fixture, HealthCheck.too_slow],
    derandomize=True,
)


@PROPERTY
@given(value=RECORDS, style=st.sampled_from(sorted(STYLES)))
def test_generated_records_are_written_within_the_contract(rust_dump, value, style):
    check_contract(rust_dump, value, style)


@PROPERTY
@example(
    value={"a": 70368744177664.62}, style="A"
)  # an exact tie: Python's repr rounds to even, Rust's shortest up
@example(
    value={"a": 1e15, "b": 1e16, "c": 0.00001, "d": 1e22, "e": 1.5e22}, style="A"
)  # repr switches to exponent
@example(value={"a": -0.0, "b": 0.0001, "c": 123456789.125}, style="B")
@given(value=FLOAT_RECORDS, style=st.sampled_from(sorted(STYLES)))
def test_floats_are_written_exactly_as_pyyaml_does(rust_dump, value, style):
    ours, theirs = check_contract(rust_dump, value, style)
    assert ours == theirs


@pytest.mark.parametrize("style", ["A", "B"])
def test_a_long_string_is_never_folded_and_matches_pyyaml_bytes(rust_dump, style):
    long = "word " * 400
    value = {"k": long.rstrip(), "pad": long, "u": "café ✓ 日本"}
    ours, theirs = check_contract(rust_dump, value, style)
    assert ours == theirs
