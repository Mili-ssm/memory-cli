"""Differential test of the native `mem unify` against the Python launcher (Rust port).

Same method as `test_rename_cli.py`: one machine (a project with the body files, a store with a topic tree, notes that
link to each other, the generated indexes) is built once; each case resets a copy, runs the command through `mem-py`,
resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine (notes as
their canonical tagged form, the curation log as bytes with its time and group id masked, the usage log) are compared.
The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary
writes nothing (files and folders) and hands the call over. Python takes no write lock for this command. The text of
an argparse usage error is Python's on every system (3.12 and 3.15 word it differently).
"""

from __future__ import annotations

import datetime
import os
import re
import stat
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nvault: {}\n"
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')
GUIDE = "../../docs/guide.md"
OLD_STAMP = "2026-01-01T00:00:00Z"  # the line a case stores before the call


def knowledge(claim: str, topics: str, confidence: str, body: str) -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [{topics}]\nconfidence: {confidence}\nlevel: basic\norigin: research\n"
        f"updated: '2026-12-01'\n---\n\n## Claim\n\n{body}"
    )


def literature(title: str, author: str, year: int, body: str = "x\n") -> str:
    return (
        f"---\ntitle: {title}\nauthors: [{author}]\nyear: {year}\nkind: paper\nlevel: basic\n"
        f"url: https://example.org/x\ntopics: [cache]\nadded: '2026-12-01'\n---\n\n## TL;DR\n\n{body}"
    )


BETA = "../cache/beta-note.md"
GAMMA = "../queue/gamma-note.md"
DOC_BETA = "../knowledge/cache/beta-note.md"  # as the files of docs/ link to it
LINKS = (
    f'See [beta]({DOC_BETA}) and [anchored]({DOC_BETA}#claim) and [titled]({DOC_BETA} "a title")\n'
    f"and [angle](<{DOC_BETA}>), [encoded](../knowledge/cache/beta%2Dnote.md), "
    f"[gamma](../knowledge/queue/gamma-note.md#x), [other](../knowledge/cache/alpha-note.md) "
    f"and [web](https://example.org/beta-note.md).\n\n"
    f"[ref]: {DOC_BETA}\n\n"
    "```\n"
    f"[fenced]({DOC_BETA})\n"
    "```\n\n"
    f"Code `[span]({DOC_BETA})` stays.\n"
)
STORE_FILES = {
    "knowledge/cache/alpha-note.md": knowledge(
        "Alpha holds", "cache", "high", f"Alpha. See [guide]({GUIDE}).\n"
    ),
    "knowledge/cache/beta-note.md": knowledge(
        "Beta holds", "cache, vault", "low", f"Beta, see [gamma]({GAMMA}).\n"
    ),
    "knowledge/queue/gamma-note.md": knowledge(
        "Gamma holds", "queue", "medium", "Gamma, see [alpha](../cache/alpha-note.md).\n"
    ),
    "knowledge/queue/solo-note.md": knowledge(
        "Solo holds", "queue", "high", "Nothing links here.\n"
    ),
    "knowledge/cache/shared-name.md": knowledge("Same handle, cache", "cache", "high", "x\n"),
    "knowledge/queue/shared-name.md": knowledge("Same handle, queue", "queue", "high", "x\n"),
    "literature/cache/2020-lovelace-cache-notes.md": literature(
        "Cache notes", "Lovelace", 2020, "[a note](../../knowledge/cache/beta-note.md)\n"
    ),
    "literature/cache/2020-lovelace-other-notes.md": literature("Other notes", "Lovelace", 2020),
    "research/2026-12-cache-study/README.md": (
        "---\ntitle: Cache study\nstarted: 2026-12\nquestion: Which?\ntopics: [cache]\n---\n\n"
        "## Notes\n\nSee [beta](../../knowledge/cache/beta-note.md).\n"
    ),
    "docs/guide.md": (
        "# Guide\n\n[beta](../knowledge/cache/beta-note.md) and [gamma](../knowledge/queue/gamma-note.md)\n"
    ),
    "docs/linking.md": LINKS,
    "plain.md": "[beta](knowledge/cache/beta-note.md)\n",
}
BODIES = {
    "body.md": f"## Claim\n\nUnified claim. See [guide]({GUIDE}) and [gamma]({GAMMA}).\n",
    "body-without-links.md": "## Claim\n\nUnified claim, no links.\n",
    "body-with-a-broken-link.md": "## Claim\n\n"
    f"Unified. [guide]({GUIDE}), [gamma]({GAMMA}), [gone](../../docs/gone.md).\n",
    "body-literature.md": "## TL;DR\n\nUnified literature.\n",
    "body-empty.md": "  \n\n",
    "body-fence.md": "---\nclaim: x\n---\nText\n",
    "body-secret.md": f"## Claim\n\npassword: hunter2hunter2 [guide]({GUIDE}) [gamma]({GAMMA})\n",
    "body-zebra.md": f"## Claim\n\nThe zebra [guide]({GUIDE}) [gamma]({GAMMA})\n",
    "body-no-newline.md": f"## Claim\n\nNo final newline [guide]({GUIDE}) [gamma]({GAMMA})",
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in STORE_FILES.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    for name, text in BODIES.items():
        (machine.project / name).write_text(text, encoding="utf-8", newline="\n")
    [(code, _, err)] = execute([str(LAUNCHER)], machine, root, [Call(["index"])])
    assert code == 0, err
    (store / ".curation-log").unlink(missing_ok=True)
    return machine


@pytest.fixture(autouse=True)
def real_log_stamps(monkeypatch):
    """Python stamps the log with the real clock and a random group: the format and the window are checked, the
    values masked, and every line of a call shares its group."""
    content = world._content
    opened = datetime.datetime.now(datetime.UTC).replace(microsecond=0)

    def masked(path, relative):
        data = content(path, relative)
        if path.name != ".curation-log" or not isinstance(data, bytes):
            return data
        closed = datetime.datetime.now(datetime.UTC)
        for stamp in LOG_STAMP.findall(data):
            at = datetime.datetime.strptime(stamp.decode(), "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=datetime.UTC
            )
            if stamp != OLD_STAMP.encode():
                assert opened <= at <= closed, (stamp, opened, closed)
        assert b'"t": "' + world.PINNED_STAMP.encode() not in data, "the real clock is stamped"
        groups = list(dict.fromkeys(LOG_GROUP.findall(data)))
        data = LOG_STAMP.sub(b'"t": "MASKED"', data)
        for number, group in enumerate(groups):
            data = data.replace(group, b"GROUP%030d" % number)
        return data

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("unify-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def stored(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def unify(*notes: str, body: str = "body.md", flags: tuple[str, ...] = ()) -> list[str]:
    return ["unify", *notes, "--body-file", body, *flags]


def unified(rig, args, setup=None, **options):
    lone, machine, tmp_path = rig
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def text_of(tmp_path: Path, rel: str) -> str:
    return (store_of(tmp_path / "m") / rel).read_text("utf-8")


# --- what `unify` writes -------------------------------------------------------------------------------------------


def test_two_notes_are_unified_with_the_index_the_log_and_the_usage_line(lone, machine, tmp_path):
    code, out, err = unified((lone, machine, tmp_path), unify("alpha-note", "beta-note"))
    assert (code, out, err) == (0, "alpha-note\tunified from 2 notes, 10 links rewritten\n", "")
    alpha = text_of(tmp_path, "knowledge/cache/alpha-note.md")
    # the body follows the frontmatter
    assert alpha.split("\n---\n", 1)[1].lstrip("\n") == BODIES["body.md"]
    assert (
        "Unified claim." in alpha
        and "confidence: low" in alpha
        and f"updated: '{world.TODAY.isoformat()}'" in alpha
    )
    assert "superseded_by: alpha-note" in text_of(tmp_path, "knowledge/cache/beta-note.md")
    log = text_of(tmp_path, ".curation-log")
    assert log.count('"action": "unify"') >= 3
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "unify", "notes": 2, "links": 10, "drop": false' in usage


def test_three_notes_join_the_topics_and_take_the_lowest_confidence(lone, machine, tmp_path):
    code, out, err = unified(
        (lone, machine, tmp_path), unify("alpha-note", "beta-note", "gamma-note")
    )
    assert (code, err) == (0, "")
    assert out.startswith("alpha-note\tunified from 3 notes, ")
    alpha = text_of(tmp_path, "knowledge/cache/alpha-note.md")
    assert "topics: [cache, vault, queue]" in alpha and "confidence: low" in alpha


def test_the_links_to_the_other_notes_are_rewritten_as_python_rewrites_them(
    lone, machine, tmp_path
):
    code, _, err = unified((lone, machine, tmp_path), unify("alpha-note", "beta-note"))
    assert code == 0, err
    linking = text_of(tmp_path, "docs/linking.md")
    alpha = "../knowledge/cache/alpha-note.md"
    assert f"[beta]({alpha})" in linking
    assert f"[anchored]({alpha}#claim)" in linking
    assert f'[titled]({alpha} "a title")' in linking
    assert f"[angle](<{alpha}>)" in linking
    assert f"[encoded]({alpha})" in linking, "a link spelled with an escape"
    assert f"[ref]: {alpha}" in linking, "a reference-style link"
    assert f"[fenced]({DOC_BETA})" in linking, "a fenced link is code"
    assert f"`[span]({DOC_BETA})`" in linking, "a code span is code"
    assert "[web](https://example.org/beta-note.md)" in linking
    assert "(knowledge/cache/alpha-note.md)" in text_of(tmp_path, "plain.md")


@pytest.mark.parametrize(
    "args",
    [
        unify("knowledge/cache/alpha-note.md", "knowledge/cache/beta-note"),
        unify("alpha", "beta"),
        unify("alpha-note.md", "beta-note.md"),
        [
            "unify",
            "alpha-note",
            "beta-note",
            "--body-file",
            "body.md",
            "--drop",
            "--owner-approved",
        ],
        ["unify", "--body-file", "body.md", "alpha-note", "beta-note"],
        # the canonical rewrite of argparse's own spellings is the binary's
        ["unify", "alpha-note", "beta-note", "--body-file=body.md"],
        ["unify", "alpha-note", "beta-note", "--body", "body.md", "--dr"],
        unify("alpha-note", "beta-note", flags=("--drop", "--drop")),
        ["unify", "--drop", "alpha-note", "beta-note", "--body-file", "body-without-links.md"],
        unify("alpha-note", "gamma-note", "beta-note", body="body-no-newline.md"),
        unify("2020-lovelace-cache-notes", "2020-lovelace-other-notes", body="body-literature.md"),
    ],
    ids=str,
)
def test_every_way_to_name_and_order_the_call_is_read_as_python_reads_it(
    args, lone, machine, tmp_path
):
    code, _, err = unified((lone, machine, tmp_path), args)
    assert code in {0, 1}, err


def test_a_literature_unify_keeps_the_union_of_the_topics_without_a_confidence(
    lone, machine, tmp_path
):
    args = unify(
        "2020-lovelace-cache-notes",
        "2020-lovelace-other-notes",
        body="body-literature.md",
        flags=("--drop",),
    )
    code, _, err = unified((lone, machine, tmp_path), args)
    assert code == 0, err
    assert "confidence" not in text_of(tmp_path, "literature/cache/2020-lovelace-cache-notes.md")


def test_the_absolute_path_and_the_root_option_name_the_note_and_the_store(lone, machine, tmp_path):
    note = str(store_of(tmp_path / "m") / "knowledge" / "cache" / "alpha-note.md")
    code, _, err = unified((lone, machine, tmp_path), unify(note, "beta-note"))
    assert code == 0, err
    code, _, err = unified(
        (lone, machine, tmp_path),
        ["--root", "../store", *unify("alpha-note", "beta-note", body="../proj/body.md")],
        where="elsewhere",
    )
    assert code == 0, err


def test_the_body_on_standard_input_is_the_text(lone, machine, tmp_path):
    call = Call(unify("alpha-note", "beta-note", body="-"), stdin=BODIES["body.md"])
    [(code, out, err)] = compare(lone, machine, tmp_path, [call])
    assert (code, err) == (0, "") and out.startswith("alpha-note\tunified")


def test_the_log_gets_the_group_after_the_earlier_lines(lone, machine, tmp_path):
    old = f'{{"t": "{OLD_STAMP}", "action": "x", "handle": "h", "before": "b"}}\n'
    setup = stored(".curation-log", old)
    code, _, err = unified((lone, machine, tmp_path), unify("alpha-note", "beta-note"), setup)
    assert code == 0, err
    assert text_of(tmp_path, ".curation-log").startswith(old)


def test_a_sandboxed_unify_writes_what_python_writes(lone, machine, tmp_path):
    code, _, err = unified(
        (lone, machine, tmp_path), unify("alpha-note", "beta-note"), env={"MEM_SANDBOX": "1"}
    )
    assert code == 0, err


# --- restore: a unify made by one implementation is undone by the other --------------------------------------------


def files_of(work: Path) -> dict[str, bytes]:
    store = store_of(work)
    return {
        p.relative_to(store).as_posix(): p.read_bytes()
        for p in sorted(store.rglob("*"))
        if p.is_file() and p.name != ".curation-log"
    }


@pytest.mark.parametrize("who", ["rust-then-python", "python-then-rust", "rust-then-rust"])
def test_restore_gives_back_a_unify_made_by_either_implementation(who, lone, machine, tmp_path):
    maker, undoer = {
        "rust-then-python": (lone, [str(LAUNCHER)]),
        "python-then-rust": ([str(LAUNCHER)], lone),
        "rust-then-rust": (lone, lone),
    }[who]
    work = reset(machine, tmp_path / "m")
    pristine = files_of(work)
    [(code, _, err)] = execute(maker, machine, work, [Call(unify("alpha-note", "beta-note"))])
    assert code == 0, err
    assert files_of(work) != pristine
    [(code, out, err)] = execute(undoer, machine, work, [Call(["restore", "alpha-note"])])
    assert code == 0, err
    assert out.startswith("alpha-note\trestored to before unify of ")
    assert files_of(work) == pristine


# --- what `unify` refuses in Python's words ------------------------------------------------------------------------

SUPERSEDED = stored(
    "knowledge/cache/beta-note.md",
    knowledge("Beta holds", "cache, vault", "low", "Beta.\n").replace(
        "level: basic", "superseded_by: gamma-note\nlevel: basic"
    ),
)
SUPERSEDES = stored(
    "knowledge/queue/solo-note.md",
    knowledge("Solo holds", "queue", "high", "Solo.\n").replace(
        "level: basic", "superseded_by: beta-note\nlevel: basic"
    ),
)
REFUSED = {
    "no-note": (unify("alpha-note", "nothing"), None, "mem: no note nothing\n"),
    "no-keep": (unify("nothing", "alpha-note"), None, "mem: no note nothing\n"),
    "empty-name": (unify("alpha-note", ""), None, "mem: no note \n"),
    "a-document": (unify("alpha-note", "docs/guide.md"), None, "mem: no note docs/guide.md\n"),
    "a-readme": (
        unify("alpha-note", "knowledge/cache/README.md"),
        None,
        "mem: no note knowledge/cache/README.md\n",
    ),
    "ambiguous": (
        unify("alpha-note", "shared-name"),
        None,
        (
            "mem: ambiguous: shared-name matches 2 notes: knowledge/cache/shared-name.md, "
            "knowledge/queue/shared-name.md\n"
        ),
    ),
    "the-same-note-twice": (
        unify("alpha-note", "beta-note", "alpha-note"),
        None,
        "mem: the same note is named twice: unify needs different notes\n",
    ),
    "the-same-note-by-two-names": (
        unify("alpha-note", "knowledge/cache/alpha-note.md"),
        None,
        "mem: the same note is named twice: unify needs different notes\n",
    ),
    "different-types": (
        unify("alpha-note", "2020-lovelace-cache-notes"),
        None,
        "mem: the notes are of different types: unify joins notes of one type\n",
    ),
    "keep-already-superseded": (
        unify("beta-note", "alpha-note"),
        SUPERSEDED,
        "mem: knowledge/cache/beta-note.md is already superseded by gamma-note\n",
    ),
    "other-already-superseded": (
        unify("alpha-note", "beta-note"),
        SUPERSEDED,
        "mem: knowledge/cache/beta-note.md is already superseded by gamma-note\n",
    ),
    "a-note-supersedes-the-other": (
        unify("alpha-note", "beta-note"),
        SUPERSEDES,
        (
            "mem: knowledge/queue/solo-note.md is already superseded by beta-note: unify into the "
            "note that replaced it, or leave it\n"
        ),
    ),
    "the-text-drops-links": (
        unify("alpha-note", "beta-note", body="body-without-links.md"),
        None,
        "mem: the unified text drops the links docs/guide.md, knowledge/queue/gamma-note.md; use --drop if that is meant.\n",
    ),
    "the-text-is-empty": (
        unify("alpha-note", "beta-note", body="body-empty.md"),
        None,
        "mem: the body is empty\n",
    ),
    "the-text-opens-with-a-fence": (
        unify("alpha-note", "beta-note", body="body-fence.md"),
        None,
        "mem: the body starts with a frontmatter fence: pass the text after the frontmatter\n",
    ),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it_and_writes_nothing(case, lone, machine, tmp_path):
    args, setup, want = REFUSED[case]

    def with_terms(work: Path) -> None:
        # Python makes the list in its scan, before it looks at the notes
        soft_nothing(work)
        if setup:
            setup(work)

    work = reset(machine, tmp_path / "m")
    with_terms(work)
    before = snapshot(work)
    code, out, err = unified((lone, machine, tmp_path), args, with_terms)
    assert (code, out, err) == (1, "", want)
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"


# pathlib reads an empty path as `.`, a folder; Windows opens a folder with EACCES and a path through a file with
# ENOENT, where POSIX says EISDIR and ENOTDIR
IS_A_DIRECTORY = "Permission denied" if os.name == "nt" else "Is a directory"
NOT_A_DIRECTORY = "No such file or directory" if os.name == "nt" else "Not a directory"


@pytest.mark.parametrize(
    ("body", "reason"),
    [
        ("missing.md", None),
        ("", IS_A_DIRECTORY),
        (".", IS_A_DIRECTORY),
        ("body.md/x", NOT_A_DIRECTORY),
    ],
    ids=str,
)
def test_a_body_that_cannot_be_read_is_refused_in_the_words_of_the_system(
    body, reason, lone, machine, tmp_path
):
    code, out, err = unified((lone, machine, tmp_path), unify("alpha-note", "beta-note", body=body))
    assert (code, out) == (1, "")
    assert err.startswith("mem: cannot read the body: ")
    assert reason is None or f"({reason})" in err


def soft_nothing(work: Path) -> None:
    path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("soft: nothing-matches-this\n", encoding="utf-8")


def zebra(work: Path) -> None:
    path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("zebra\n", encoding="utf-8")


def soft_zebra(work: Path) -> None:
    path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("soft: zebra\n", encoding="utf-8")


@pytest.mark.parametrize(
    "case",
    [
        ("body-secret.md", None, (), 4),
        ("body-zebra.md", zebra, (), 4),
        ("body-zebra.md", soft_zebra, (), 5),
        ("body-zebra.md", soft_zebra, ("--owner-approved",), 0),
    ],
    ids=["secret", "hard-term", "soft-term", "soft-term-approved"],
)
def test_a_scan_refusal_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    body, setup, flags, expected = case
    args = unify("alpha-note", "beta-note", body=body, flags=flags)
    code, out, err = unified((lone, machine, tmp_path), args, setup)
    assert code == expected
    assert (not out) == (expected != 0)
    assert (err.startswith("mem: ")) == (expected != 0)


def test_the_forbidden_terms_list_is_made_even_when_the_notes_are_refused(lone, machine, tmp_path):
    unified((lone, machine, tmp_path), unify("alpha-note", "nothing"))
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def test_a_unify_that_introduces_a_problem_puts_every_file_back(lone, machine, tmp_path):
    args = unify("alpha-note", "beta-note", body="body-with-a-broken-link.md")
    work = reset(machine, tmp_path / "m")
    before = snapshot(work)
    code, out, err = unified((lone, machine, tmp_path), args)
    assert (code, out) == (1, "")
    assert err.startswith("mem: the unified notes have 1 problems, so nothing was written:\n")
    assert "broken link ../../docs/gone.md" in err
    after = snapshot(tmp_path / "m")
    store_files = {name: data for name, data in after.items() if name.startswith("home/store/")}
    assert store_files == {n: d for n, d in before.items() if n.startswith("home/store/")}


def test_a_problem_older_than_the_unify_does_not_block_it(lone, machine, tmp_path):
    old = stored("docs/old.md", "[gone](missing.md)\n")
    code, _, err = unified((lone, machine, tmp_path), unify("alpha-note", "beta-note"), old)
    assert code == 0, err


def locked_file(work: Path) -> None:
    (store_of(work) / "docs" / "linking.md").chmod(stat.S_IREAD)


def locked_note(work: Path) -> None:
    (store_of(work) / "knowledge" / "cache" / "beta-note.md").chmod(stat.S_IREAD)


@pytest.mark.skipif(os.name == "nt", reason="Windows keeps no read-only folders")
@pytest.mark.skipif(hasattr(os, "geteuid") and os.geteuid() == 0, reason="root writes everywhere")
@pytest.mark.parametrize(
    ("setup", "message"),
    [(locked_file, "docs/linking.md"), (locked_note, "knowledge/cache/beta-note.md")],
    ids=["a-linking-file", "an-other-note"],
)
def test_a_read_only_target_refuses_before_any_write(setup, message, lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    try:
        soft_nothing(work)
        setup(work)
        before = snapshot(work)

        def prepared(work: Path) -> None:
            soft_nothing(work)
            setup(work)

        code, out, err = unified(
            (lone, machine, tmp_path), unify("alpha-note", "beta-note"), prepared
        )
        assert (code, out) == (1, "")
        assert err.startswith("mem: not writable: ") and message in err
        assert snapshot(tmp_path / "m") == before, "a refusal wrote something"
    finally:
        for folder in (tmp_path / "m", *(tmp_path / "m").rglob("*")):
            if folder.is_dir() and not folder.is_symlink():
                folder.chmod(folder.stat().st_mode | 0o700)


@pytest.mark.skipif(os.name == "nt", reason="Windows keeps no read-only folders")
@pytest.mark.skipif(hasattr(os, "geteuid") and os.geteuid() == 0, reason="root writes everywhere")
def test_a_write_that_fails_midway_puts_every_file_back(lone, machine, tmp_path):
    """The folder of a linking file refuses the write, after the notes were rewritten."""
    work = reset(machine, tmp_path / "m")
    soft_nothing(work)
    folder = store_of(work) / "docs"
    try:
        folder.chmod(stat.S_IREAD | stat.S_IEXEC)
        before = snapshot(work)
        [(code, out, err)] = execute(lone, machine, work, [Call(unify("alpha-note", "beta-note"))])
        assert (code, out) == (1, "")
        assert "docs" in err and err.endswith("; nothing was written\n"), err
        assert snapshot(work) == before
    finally:
        folder.chmod(stat.S_IRWXU)


def test_a_markdown_file_that_cannot_be_read_stops_the_unify(lone, machine, tmp_path):
    code, out, err = unified(
        (lone, machine, tmp_path),
        unify("alpha-note", "beta-note"),
        stored("docs/body.md", b"# \xff\xfe not utf-8\n"),
    )
    assert (code, out) == (1, "")
    assert err == (
        "mem: cannot read docs/body.md to rewrite its links (file is not valid UTF-8): "
        "fix it, then unify\n"
    )


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was (files and folders) and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    oracle = options.pop("oracle", True)
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def without_the_marker(work: Path) -> None:
    (store_of(work) / "mem-store.yaml").unlink()


def unreadable_note(work: Path) -> None:
    (store_of(work) / "knowledge" / "cache" / "beta-note.md").write_text(
        "---\nclaim: [oops\n---\n\nx\n", encoding="utf-8", newline="\n"
    )


DEFERRED = {
    # the usage errors and the help are argparse's, worded differently by Python 3.12 and 3.15
    "help": (["unify", "--help"], {}),
    "short-help": (["unify", "-h"], {}),
    "no-words": (["unify", "--body-file", "body.md"], {}),
    "one-word": (unify("alpha-note"), {}),
    "no-body-file": (["unify", "alpha-note", "beta-note"], {}),
    "body-file-without-a-value": (["unify", "alpha-note", "beta-note", "--body-file"], {}),
    "an-option": (unify("alpha-note", "beta-note", flags=("--force",)), {}),
    "dash-note": (unify("-alpha-note", "beta-note"), {}),
    "abbreviated-command": (["unif", "alpha-note", "beta-note", "--body-file", "body.md"], {}),
}


INDEX_REFUSED = {
    "stray-start-marker": stored("knowledge/README.md", "<!-- hub:index:start -->\n"),
    "doubled-start-marker": stored(
        "knowledge/README.md",
        "<!-- hub:index:start -->\n<!-- hub:index:start -->\n<!-- hub:index:end -->\n",
    ),
    "end-before-start": stored(
        "knowledge/cache/README.md", "<!-- hub:index:end -->\n<!-- hub:index:start -->\n"
    ),
}


@pytest.mark.parametrize("case", list(INDEX_REFUSED))
def test_a_store_whose_index_is_refused_is_unified_as_python_unifies_it(
    case, lone, machine, tmp_path
):
    code, out, err = unified(
        (lone, machine, tmp_path), unify("alpha-note", "beta-note"), INDEX_REFUSED[case]
    )
    assert (code, out) == (1, "")
    assert err.startswith("mem: the unified notes have 1 problems, so nothing was written:\n")


def test_a_note_named_after_an_option_is_joined_as_python_joins_it(lone, machine, tmp_path):
    args = ["unify", "alpha-note", "--body-file", "body.md", "beta-note"]
    code, out, err = unified((lone, machine, tmp_path), args)
    assert (code, err) == (0, ""), out


def test_an_unreadable_note_is_refused_before_any_write(lone, machine, tmp_path):
    call = Call(unify("alpha-note", "beta-note"))
    said = "knowledge/cache/beta-note.md has no readable frontmatter"
    answered(lone, machine, tmp_path, call, unreadable_note, 2, said)


def test_a_store_without_its_marker_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = unified(
        (lone, machine, tmp_path), unify("alpha-note", "beta-note"), without_the_marker
    )
    assert (code, out, err) == (
        2,
        "",
        'mem: unify writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_folder_that_does_not_exist_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    code, out, err = unified(
        (lone, machine, tmp_path),
        unify("alpha-note", "beta-note"),
        env={"MEM_STORE": str(tmp_path / "nonexistent-store")},  # the platform's own spelling
    )
    missing = tmp_path / "nonexistent-store"
    assert (code, out, err) == (2, "", f"mem: the store folder does not exist: {missing}\n")


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_in_unify_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, options = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, **options)
