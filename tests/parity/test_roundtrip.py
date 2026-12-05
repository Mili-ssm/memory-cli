"""The record contract (docs/record-contract.md) as a test: the Python engine reads and writes the parity corpus byte for byte.

An engine-written record loads and re-renders through the emitter that wrote it to the same bytes. A hand-written
edge case splits and joins unchanged, and one engine rewrite of it is a fixpoint whose first result is pinned for the
known non-preserving quirks. The Rust engine must reproduce every pinned result.
"""

import datetime
import os
import shutil
from pathlib import Path

import pytest
import yaml
from memory_cli.commands import common, edit
from memory_cli.core import frontmatter
from memory_cli.memories import parse, write
from memory_cli.notes import note
from memory_cli.syntheses import document
from memory_cli.syntheses import edit as synthesis_edit
from parity import corpus

LATER = corpus.LATER
LATER_TEXT = LATER.isoformat()


@pytest.fixture(scope="module")
def store(tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("parity") / "store"
    corpus.build(root)
    return root


@pytest.fixture(scope="module")
def groups(store) -> dict[str, list[Path]]:
    return corpus.classify(store)


def read(path: Path) -> str:
    return path.read_bytes().decode("utf-8")


def of(groups, store, *kinds: str, folder: str = "") -> list[Path]:
    """The corpus files of the given origins whose store-relative path starts with `folder`."""
    found = [p for k in kinds for p in groups[k]]
    return sorted(p for p in found if p.relative_to(store).as_posix().startswith(folder))


def pick(groups, folder: str, stem: str) -> Path:
    """The one edge or fixture file `stem` in the store folder `folder` (stems repeat across kinds)."""
    [path] = [
        p for p in (*groups["edge"], *groups["fixture"]) if p.stem == stem and folder in p.parts
    ]
    return path


def copy_of(path: Path, tmp_path: Path) -> Path:
    target = tmp_path / path.name
    shutil.copyfile(path, target)
    return target


def test_the_corpus_covers_every_group(groups):
    assert {k: len(v) > 0 for k, v in groups.items()} == dict.fromkeys(groups, True)


def snapshot(root: Path) -> dict[str, bytes]:
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def test_build_is_deterministic(tmp_path):
    corpus.build(tmp_path / "a")
    corpus.build(tmp_path / "b")
    assert snapshot(tmp_path / "a") == snapshot(tmp_path / "b")


def test_build_does_not_depend_on_the_host_environment(tmp_path, monkeypatch):
    corpus.build(tmp_path / "a")
    for name in ("MEM_PROJECT", "MEM_STORE", "MEM_MEMORIES", "MEM_DATA"):
        monkeypatch.setenv(name, str(tmp_path / "elsewhere"))
    monkeypatch.setenv("MEM_SANDBOX", "0")
    corpus.build(tmp_path / "b")
    assert snapshot(tmp_path / "a") == snapshot(tmp_path / "b")
    assert os.environ["MEM_SANDBOX"] == "0"  # restored


def test_the_cli_builds_the_same_store(tmp_path):
    assert corpus.main([str(tmp_path / "cli")]) == 0
    corpus.build(tmp_path / "api")
    assert snapshot(tmp_path / "cli") == snapshot(tmp_path / "api")


# (a) engine-written records re-render to their own bytes


def test_written_memories_rerender_to_their_bytes(groups, store):
    failures = []
    for path in of(groups, store, "written", folder="memories/"):
        loaded = parse._parse(path, "global")
        if loaded.error or write._render(loaded) != read(path):
            failures.append(path.name)
    assert failures == []


def test_written_notes_rerender_to_their_bytes(groups, store):
    failures = []
    for path in (
        of(groups, store, "written", folder="knowledge/")
        + of(groups, store, "written", folder="literature/")
        + of(groups, store, "written", folder="research/")
    ):
        data, body, _ = note.split_frontmatter(read(path))
        if edit._dump_frontmatter(data) + body != read(path):
            failures.append(path.name)
    assert failures == []


def test_written_syntheses_rerender_to_their_bytes(groups, store):
    template = (corpus.TEMPLATES / "synthesis.md").read_text(encoding="utf-8")
    failures = []
    for path in of(groups, store, "written", folder="syntheses/"):
        syn = document.load_one(path)
        text = synthesis_edit.render_new(
            template,
            title=syn.title,
            topics=syn.topics,
            summary=syn.sections[0].text,
            today=datetime.date.fromisoformat(syn.created),
        )
        if syn.updated != syn.created:
            text = synthesis_edit.bumped(text, datetime.date.fromisoformat(syn.updated))
        if syn.error or text != read(path):
            failures.append(path.name)
    assert failures == []


# (b) hand-written records: split and join keep every byte; one engine rewrite is a fixpoint


def test_split_then_join_keeps_every_byte(groups, store):
    failures = []
    for path in of(groups, store, "edge", "fixture"):
        text = read(path)
        parts = frontmatter.split(text)
        if parts is None or frontmatter.join(parts.lines, parts.body, like=parts) != text:
            failures.append(path.name)
    assert failures == []


def rewrite_memory(path: Path) -> str:
    write.update(parse._parse(path, "global"), LATER)
    return read(path)


def rewrite_note(path: Path) -> str:
    path.write_bytes(common._set_field(read(path), "updated", LATER_TEXT).encode("utf-8"))
    return read(path)


def rewrite_synthesis(path: Path) -> str:
    path.write_bytes(synthesis_edit.bumped(read(path), LATER).encode("utf-8"))
    return read(path)


REWRITES = (
    ("memories/", rewrite_memory),
    ("knowledge/", rewrite_note),
    ("literature/", rewrite_note),
    ("research/", rewrite_note),
    ("syntheses/", rewrite_synthesis),
)


# The records a rewrite refuses with a ValueError (each one pinned below), by store folder.
REFUSED = {"memories/": {"edge-empty-frontmatter.md"}}


@pytest.mark.parametrize(("folder", "rewrite"), REWRITES)
def test_one_engine_rewrite_is_a_fixpoint(groups, store, tmp_path, folder, rewrite):
    failures, refused = [], set()
    for path in of(groups, store, "edge", "fixture", "updated", "written", folder=folder):
        target = copy_of(path, tmp_path)
        try:
            first = rewrite(target)
        except ValueError:
            refused.add(path.name)
            continue
        if rewrite(target) != first:
            failures.append(path.name)
    assert failures == []
    assert refused == REFUSED.get(folder, set())


# The first rewrite of the known quirks, pinned: the Rust engine must produce these bytes.

MEMORY_KEPT = (
    "edge-crlf",
    "edge-bom",
    "edge-bom-crlf",
    "edge-unicode",
    "edge-date-like",
    "edge-key-order",
    "edge-fence-trailing-spaces",
    "edge-no-trailing-newline",
)
MEMORY_CHANGED = {
    # blank lines dropped; a bare `no`/`on` read as a bool is written back as false/true
    "edge-blank-lines": "---\nkind: lesson\nclaim: A blank line inside\nobserved: 1\n---\nBody.\n",
    "edge-yes-no-on": (
        "---\nkind: lesson\nclaim: Bare booleans\nobserved: 1\nstatus: active\nload: false\n"
        "promote: false\nshort_by: true\n---\n"
    ),
    # a folded plain scalar becomes one line (width 10**6)
    "edge-long-folded": (
        "---\nkind: lesson\nclaim: A plain scalar folded over two continuation lines to the end\n"
        "observed: 1\nstatus: active\ncontext: " + " ".join(["word"] * 40) + "\n---\nBody.\n"
    ),
    # `valid_until_set` moves after `valid_until`; a flow list becomes a block list
    "edge-mark-before-date": (
        "---\nkind: lesson\nclaim: The mark comes first\nobserved: 1\nstatus: active\n"
        "valid_until: 2027-02-01\nvalid_until_set: manual\nsources:\n- a\n- b\n---\nBody.\n"
    ),
    # comments dropped, unknown keys kept in place, nested values re-indented as block style
    "edge-unknown-keys": (
        "---\nkind: lesson\nclaim: Unknown keys survive\nobserved: 1\nstatus: active\nmystery:\n- 1\n"
        "- 2\nnested:\n  a: 1\n  b:\n  - x\n  - y\n---\nBody.\n"
    ),
    # the last of two equal keys wins and is written once, at the first one's place
    "edge-duplicate-key": "---\nkind: lesson\nclaim: Second\nobserved: 1\n---\nBody.\n",
    # double quotes become single quotes where the text allows
    "edge-quotes-colons": (
        "---\nkind: lesson\nclaim: 'He said: \"go\" # not a comment'\nobserved: 1\nstatus: active\n"
        "context: 'it''s: odd'\nsources:\n- https://example.org/a#frag\n- 'a: b'\n---\nBody.\n"
    ),
}


@pytest.mark.parametrize("name", MEMORY_KEPT)
def test_memory_rewrite_keeps_the_bytes(groups, store, tmp_path, name):
    path = pick(groups, "memories", name)
    assert rewrite_memory(copy_of(path, tmp_path)) == read(path)


@pytest.mark.parametrize("name", MEMORY_CHANGED)
def test_memory_rewrite_pins_the_first_result(groups, store, tmp_path, name):
    path = pick(groups, "memories", name)
    assert rewrite_memory(copy_of(path, tmp_path)) == MEMORY_CHANGED[name]


def test_memory_rewrite_refuses_an_empty_frontmatter(groups, tmp_path):
    path = pick(groups, "memories", "edge-empty-frontmatter")
    target = copy_of(path, tmp_path)
    with pytest.raises(ValueError, match="not a mapping"):
        write.update(parse._parse(target, "global"), LATER)
    assert read(target) == read(path)
    assert parse._parse(path, "global").error == "ValueError: frontmatter is not a mapping"


def test_note_rewrite_sets_updated_in_place_and_keeps_every_other_byte(groups, store, tmp_path):
    expected = {
        "edge-crlf": None,
        "edge-comments": None,
        "edge-empty-frontmatter": f"---\nupdated: '{LATER_TEXT}'\n---\n\n## Claim\n\nC.\n",
        "edge-no-trailing-newline": None,
        "attention-replaces-recurrence": None,
    }
    for name, want in expected.items():
        path = pick(groups, "knowledge", name)
        bumped = read(path).replace("updated: 2026-11-07", f"updated: '{LATER_TEXT}'")
        assert rewrite_note(copy_of(path, tmp_path)) == (want or bumped), name


def test_note_rewrite_appends_updated_when_absent_and_keeps_a_literature_note_otherwise(
    groups, tmp_path
):
    path = pick(groups, "literature", "edge-2018-crlf-paper")
    got = rewrite_note(copy_of(path, tmp_path))
    assert got == read(path).replace(
        "added: 2026-11-07\r\n", f"added: 2026-11-07\r\nupdated: '{LATER_TEXT}'\r\n"
    )


def test_synthesis_bump_quotes_updated_and_keeps_the_rest(groups, tmp_path):
    for name in ("edge-crlf", "edge-bom", "edge-comments"):
        path = pick(groups, "syntheses", name)
        got = rewrite_synthesis(copy_of(path, tmp_path))
        want = read(path)
        want = want.replace("updated:   2026-11-07   ", "updated: 2026-11-07")
        assert got == want.replace("updated: 2026-11-07", f"updated: '{LATER_TEXT}'"), name


def test_synthesis_with_topics_flows_the_list_drops_its_comment_and_refuses_crlf(groups, tmp_path):
    commented = pick(groups, "syntheses", "edge-comments")
    _, new = synthesis_edit.with_topics(commented, ["computing", "ml"], LATER)
    assert "topics: [computing, ml]\n" in new
    assert "# inline" not in new
    assert "# kept by hand edits only" in new
    crlf = pick(groups, "syntheses", "edge-crlf")
    with pytest.raises(ValueError, match="CRLF"):
        synthesis_edit.with_topics(crlf, ["computing"], LATER)


# The two loaders disagree on bare scalars: the contract keeps both.


def test_memory_and_note_loaders_read_bare_scalars_differently():
    text = "a: no\nb: 2026-11-07\nc: on\n"
    assert yaml.safe_load(text) == {"a": False, "b": datetime.date(2026, 11, 7), "c": True}
    assert note.load_yaml(text) == {"a": "no", "b": "2026-11-07", "c": "on"}


# When `yaml.safe_dump` (allow_unicode=True, width 10**6) quotes a string, and with which quotes.
PLAIN = ("a:b", "a#b", "it's", 'say "x"', "?a", "2026-11", "a,b", "café ✓", "1.5.0")
SINGLE_QUOTED = (
    "2026-11-07",  # date
    "yes",
    "no",
    "on",
    "off",
    "true",
    "null",
    "~",  # bool and null words
    "1234",
    "1.5",
    "0x1f",
    "1_000",
    "12:30",  # numbers, hex, sexagesimal
    "- a",
    "# a",
    "@a",
    "*a",
    "&a",
    "!a",
    "%a",
    "|a",
    ">a",
    "[a]",
    "{a}",
    "=",
    "<<",  # leading indicator
    "a: b",
    "a #b",
    "trailing: ",  # `: ` and ` #` inside
    "",
    " ",
    "  pad",
    "pad  ",  # empty and padded
    "'q'",  # embeds a quote: doubled
)
DOUBLE_QUOTED = ("a\tb", "\x07")  # escapes force double quotes


def dumped(value: str) -> str:
    return yaml.safe_dump(value, allow_unicode=True, width=10**6).split("\n")[0]


@pytest.mark.parametrize("value", PLAIN)
def test_safe_dump_leaves_the_string_plain(value):
    assert dumped(value) == value


@pytest.mark.parametrize("value", SINGLE_QUOTED)
def test_safe_dump_single_quotes_the_string(value):
    assert dumped(value) == "'" + value.replace("'", "''") + "'"


@pytest.mark.parametrize("value", DOUBLE_QUOTED)
def test_safe_dump_double_quotes_a_string_that_needs_escapes(value):
    assert dumped(value).startswith('"')


def test_safe_dump_escapes_non_ascii_without_allow_unicode():
    assert yaml.safe_dump("café") == '"caf\\xE9"\n'


def test_the_note_loader_reads_crlf_and_bom_like_lf_and_rejects_a_duplicate_key(groups):
    by_name = {p.stem: read(p) for p in groups["edge"] if "knowledge" in p.parts}
    crlf, _, _ = note.split_frontmatter(by_name["edge-crlf"])
    bom, _, _ = note.split_frontmatter(by_name["edge-bom"])
    assert crlf["claim"] == "A CRLF note"
    assert bom["claim"] == "A BOM note"
    with pytest.raises(note.FrontmatterError, match="duplicate key"):
        note.split_frontmatter(by_name["edge-duplicate-key"])
    data, _, _ = note.split_frontmatter(by_name["edge-yes-no-on"])
    assert (data["claim"], data["topics"], data["extra"]) == ("yes", ["on", "no", "off"], "no")
