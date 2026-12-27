"""Differential test of the native `mem rename` against the Python launcher (Task 12rn of the Rust port plan).

Same method as `test_synthesis_attach_cli.py`: one machine (a project, a store with a topic tree, notes that link to
each other, the generated indexes, a sources folder, a data folder) is built once; each case resets a copy, runs the
command through `mem-py`, resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder
under the machine (notes as their canonical tagged form, the curation log as bytes with its time and group id
masked) are compared. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral
cases show that the binary writes nothing (files and folders) and hands the call over. Python takes no write lock
and logs no usage line for this command, so neither is tested. Help is Python's on every system.
"""

from __future__ import annotations

import datetime
import os
import re
import stat
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
from parity.odd_input_refusal import refused_naming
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

TOPICS = "cache: {}\nqueue: {parent: cache}\nvault: {}\nloose: null\n"
OLD_STAMP = "2026-01-01T00:00:00Z"  # the line a case stores before the call
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')
NEEDS_SYMLINKS = "a symlink needs privileges on Windows"


def knowledge(claim: str, topic: str = "cache", extra: str = "", body: str = "Body.\n") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [{topic}]\nconfidence: high\nlevel: basic\norigin: research\n"
        f"{extra}updated: '2026-12-01'\n---\n\n## Claim\n\n{body}"
    )


def literature(title: str, author: str, year: int, body: str = "x\n") -> str:
    return (
        f"---\ntitle: {title}\nauthors: [{author}]\nyear: {year}\nkind: paper\nlevel: basic\n"
        f"url: https://example.org/x\ntopics: [cache]\nadded: '2026-12-01'\n---\n\n## TL;DR\n\n{body}"
    )


LRU = "../cache/retry-with-a-token.md"
LINKS = (
    f'See [the token note]({LRU}) and [anchored]({LRU}#claim) and [titled]({LRU} "a title")\n'
    f"and [angle](<{LRU}>), [encoded](../cache/retry%2Dwith-a-token.md), "
    f"[other](../cache/lru-evicts.md) and [web](https://example.org/retry-with-a-token.md).\n\n"
    f"[ref]: {LRU}\n\n"
    "```\n"
    f"[fenced]({LRU})\n"
    "```\n\n"
    f"Code `[span]({LRU})` stays, and so do `` `[double]({LRU})` `` spans.\n"
    "The copy lives in .sources/retry-with-a-token/paper.txt and .sources/retry-with-a-token/.\n"
)
STORE_FILES = {
    "knowledge/cache/retry-with-a-token.md": knowledge(
        "Retry the cache queue with a token", body="Retry with a token.\n"
    ),
    "knowledge/cache/lru-evicts.md": knowledge("LRU evicts the oldest"),
    "knowledge/queue/queues-need-limits.md": knowledge(
        "A queue without a limit grows",
        "queue",
        "superseded_by: retry-with-a-token\ndistinct_from: [zeta-note, retry-with-a-token, alpha]\n",
        LINKS,
    ),
    "knowledge/queue/lonely-note.md": knowledge("Nothing links here", "queue"),
    "knowledge/cache/shared-name.md": knowledge("Same handle, cache"),
    "knowledge/queue/shared-name.md": knowledge("Same handle, queue", "queue"),
    "literature/cache/2020-lovelace-cache-notes.md": literature(
        "Cache notes",
        "Lovelace",
        2020,
        "[a note](../../knowledge/cache/retry-with-a-token.md)\n",
    ),
    "literature/cache/2020-lovelace-other-notes.md": literature("Other notes", "Lovelace", 2020),
    "literature/cache/2019-ethereum-org-guide.md": literature("Guide", "ethereumorg", 2019),
    "research/2026-12-cache-study/README.md": (
        "---\ntitle: Cache study\nstarted: 2026-12\nquestion: Which?\ntopics: [cache]\n---\n\n"
        "## Notes\n\nSee [token](../../knowledge/cache/retry-with-a-token.md).\n"
    ),
    "docs/guide.md": "# Guide\n\n[token](../knowledge/cache/retry-with-a-token.md) and [lit](../literature/cache/2020-lovelace-cache-notes.md)\n",
    "plain.md": "[token](knowledge/cache/retry-with-a-token.md)\n",
    ".sources/retry-with-a-token/paper.txt": "a copy\n",
    ".sources/2020-lovelace-cache-notes/paper.txt": "another copy\n",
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
    # the generated indexes link to every note, so a rename rewrites them too
    [(code, _, err)] = execute([str(LAUNCHER)], machine, root, [Call(["index"])])
    assert code == 0, err
    (store / ".curation-log").unlink(missing_ok=True)  # the stamps of the build are not the cases'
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
    return build(tmp_path_factory.mktemp("rename-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def stored(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def rename(
    note: str = "retry-with-a-token", stem: str = "retry-with-a-nonce", *more: str
) -> list[str]:
    return ["rename", note, stem, *more]


def renamed(rig, args, setup=None, **options):
    lone, machine, tmp_path = rig
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- what `rename` writes ------------------------------------------------------------------------------------------


def test_a_note_nothing_links_to_is_renamed_with_its_index_and_a_log_line(lone, machine, tmp_path):
    code, out, err = renamed((lone, machine, tmp_path), rename("lonely-note", "alone-note"))
    assert (code, out) == (0, "knowledge/queue/alone-note.md\n")
    assert err.startswith("rewrote ") and " in " in err
    log = (store_of(tmp_path / "m") / ".curation-log").read_text("utf-8")
    assert '"action": "rename", "handle": "knowledge/queue/alone-note.md"' in log
    assert '"from": "knowledge/queue/lonely-note.md"}' in log


def test_the_links_of_several_files_are_rewritten_as_python_rewrites_them(lone, machine, tmp_path):
    code, out, err = renamed((lone, machine, tmp_path), rename())
    assert (code, out) == (0, "knowledge/cache/retry-with-a-nonce.md\n")
    assert err.startswith("rewrote ") and "links in " in err
    work = store_of(tmp_path / "m")
    linked = (work / "knowledge" / "queue" / "queues-need-limits.md").read_text("utf-8")
    assert "retry-with-a-nonce.md#claim" in linked
    assert "[fenced](../cache/retry-with-a-token.md)" in linked, "a fenced link is code"
    assert "`[span](../cache/retry-with-a-token.md)`" in linked, "a code span is code"
    assert "superseded_by: retry-with-a-nonce" in linked
    assert (work / ".sources" / "retry-with-a-nonce" / "paper.txt").is_file()


@pytest.mark.parametrize(
    ("note", "stem"),
    [
        ("retry-with-a-token", "retry-with-a-nonce.md"),
        ("knowledge/cache/retry-with-a-token.md", "nonce-retry"),
        ("knowledge/cache/retry-with-a-token", "z"),
        ("retry-with-a-token.md", "a1"),
        ("lonely-note", "lonely-note-2"),
        ("2020-lovelace-cache-notes", "2020-lovelace-cache-papers"),
        ("literature/cache/2020-lovelace-cache-notes.md", "2020-lovelace-notes"),
        ("2019-ethereum-org-guide", "2019-ethereum-org-notes"),
    ],
    ids=str,
)
def test_every_way_to_name_the_note_is_renamed_as_python_renames_it(
    note, stem, lone, machine, tmp_path
):
    code, _, err = renamed((lone, machine, tmp_path), rename(note, stem))
    assert code == 0, err


def test_the_absolute_path_of_a_note_names_it(lone, machine, tmp_path):
    note = str(store_of(tmp_path / "m") / "knowledge" / "queue" / "lonely-note.md")
    code, _, err = renamed((lone, machine, tmp_path), rename(note, "alone-note"))
    assert code == 0, err


def test_a_literature_note_with_its_sources_moves_them(lone, machine, tmp_path):
    code, out, _ = renamed(
        (lone, machine, tmp_path), rename("2020-lovelace-cache-notes", "2020-lovelace-cache-papers")
    )
    assert (code, out) == (0, "literature/cache/2020-lovelace-cache-papers.md\n")
    assert (store_of(tmp_path / "m") / ".sources" / "2020-lovelace-cache-papers").is_dir()


def test_the_root_option_names_the_store(lone, machine, tmp_path):
    code, _, err = renamed(
        (lone, machine, tmp_path),
        ["--root", "../store", "rename", "lonely-note", "alone-note"],
        where="elsewhere",
    )
    assert code == 0, err


@pytest.mark.parametrize("dashes", [0, 1], ids=["first", "between"])
def test_dashes_before_plain_words_are_read_as_python_reads_them(dashes, lone, machine, tmp_path):
    words = ["lonely-note", "alone-note"]
    code, _, err = renamed(
        (lone, machine, tmp_path), ["rename", *words[:dashes], "--", *words[dashes:]]
    )
    assert code == 0, err


OTHER_ENDINGS = {
    "crlf": b"# Other\r\n\r\n[token](../knowledge/cache/retry-with-a-token.md)\r\n",
    "bom": b"\xef\xbb\xbf# Other\n\n[token](../knowledge/cache/retry-with-a-token.md)\n",
}


@pytest.mark.parametrize("case", list(OTHER_ENDINGS))
def test_a_file_with_other_line_endings_is_rewritten_as_python_rewrites_it(
    case, lone, machine, tmp_path
):
    setup = stored("docs/other.md", OTHER_ENDINGS[case])
    code, _, err = renamed((lone, machine, tmp_path), rename(), setup)
    assert code == 0, err


def test_the_log_gets_the_group_after_the_earlier_lines(lone, machine, tmp_path):
    old = f'{{"t": "{OLD_STAMP}", "action": "x", "handle": "h", "before": "b"}}\n'
    code, _, err = renamed((lone, machine, tmp_path), rename(), stored(".curation-log", old))
    assert code == 0, err
    log = (store_of(tmp_path / "m") / ".curation-log").read_text("utf-8")
    assert log.startswith(old) and log.count("\n") > 2


def test_a_second_rename_of_the_same_note_finds_it_under_its_new_name(lone, machine, tmp_path):
    calls = [Call(rename()), Call(rename("retry-with-a-nonce", "retry-again"))]
    results = compare(lone, machine, tmp_path, calls)
    assert [code for code, _, _ in results] == [0, 0]


# --- what `rename` refuses in Python's words -----------------------------------------------------------------------

NOT_RENAMED = (
    " is not a literature or knowledge note: give its path or exact handle "
    "(no prefix; investigations are not renamed)\n"
)
INSTRUCTION = (
    'knowledge name reads as an instruction ("use-..."): rename to a declarative claim such as "x-is-y" and '
    "update links\n"
)
TOO_LONG = "-".join(["abcdefghi"] * 9)
REFUSED: dict[str, tuple[list[str], Callable[[Path], None] | None, str]] = {
    "no-note": (rename("nothing"), f"mem: nothing{NOT_RENAMED}"),
    "a-prefix": (rename("retry"), f"mem: retry{NOT_RENAMED}"),
    "empty-note": (rename(""), f"mem: {NOT_RENAMED}"),
    "ambiguous": (
        rename("shared-name", "other-name"),
        (
            "mem: ambiguous: shared-name matches 2 notes: knowledge/cache/shared-name.md, "
            "knowledge/queue/shared-name.md\n"
        ),
    ),
    "readme": (rename("knowledge/cache/README.md"), f"mem: knowledge/cache/README.md{NOT_RENAMED}"),
    "a-document": (rename("docs/guide.md"), f"mem: docs/guide.md{NOT_RENAMED}"),
    "an-investigation": (
        rename("research/2026-12-cache-study/README.md"),
        f"mem: research/2026-12-cache-study/README.md{NOT_RENAMED}",
    ),
    "a-file-outside": (rename("plain.md"), f"mem: plain.md{NOT_RENAMED}"),
    "invalid-stem": (
        rename("lonely-note", "Bad Name"),
        "mem: invalid name 'Bad Name.md': rename to lowercase-words-with-hyphens.md, starting with a letter\n",
    ),
    "empty-stem": (
        rename("lonely-note", ""),
        "mem: invalid name '.md': rename to lowercase-words-with-hyphens.md, starting with a letter\n",
    ),
    "stem-with-a-newline": (
        rename("lonely-note", "a\n"),
        "mem: invalid name 'a\n.md': rename to lowercase-words-with-hyphens.md, starting with a letter\n",
    ),
    "instruction": (rename("lonely-note", "use-a-token"), f"mem: {INSTRUCTION}"),
    "instruction-after-so": (
        rename("lonely-note", "cache-so-use-it"),
        (
            'mem: knowledge name reads as an instruction ("use-..."): rename to a declarative claim '
            'such as "x-is-y" and update links\n'
        ),
    ),
    "too-long": (
        rename("lonely-note", TOO_LONG),
        (
            f"mem: knowledge name too long ({len(TOO_LONG)} characters): shorten the filename to at "
            "most 80 characters (keep the full sentence in `claim`) and update links\n"
        ),
    ),
    "same-name": (
        rename("lonely-note", "lonely-note"),
        "mem: a note named 'lonely-note' already exists\n",
    ),
    "name-of-another-folder": (
        rename("lonely-note", "retry-with-a-token"),
        "mem: a note named 'retry-with-a-token' already exists\n",
    ),
    "name-of-a-literature-note": (
        rename("2020-lovelace-cache-notes", "2020-lovelace-other-notes"),
        "mem: a note named '2020-lovelace-other-notes' already exists\n",
    ),
    "the-sources-are-taken": (
        rename("lonely-note", "alone-note"),
        "mem: .sources/alone-note already exists\n",
    ),
    "literature-with-a-knowledge-name": (
        rename("2020-lovelace-cache-notes", "lovelace-notes"),
        "mem: invalid name 'lovelace-notes.md': rename to year-firstauthor-slug.md\n",
    ),
    "literature-loses-the-year": (
        rename("2020-lovelace-cache-notes", "2021-lovelace-cache-notes"),
        "mem: the name must keep the prefix 2020-lovelace-\n",
    ),
    "literature-loses-the-author": (
        rename("2020-lovelace-cache-notes", "2020-hopper-cache-notes"),
        "mem: the name must keep the prefix 2020-lovelace-\n",
    ),
    "literature-repeats-the-author": (
        rename("2020-lovelace-cache-notes", "2020-lovelace-lovelace-notes"),
        "mem: the name repeats the author or the year after the prefix\n",
    ),
    "literature-repeats-the-year": (
        rename("2020-lovelace-cache-notes", "2020-lovelace-2020-notes"),
        "mem: the name repeats the author or the year after the prefix\n",
    ),
    "literature-author-in-two-tokens": (
        rename("2019-ethereum-org-guide", "2019-ethereum-guide"),
        "mem: the name must keep the prefix 2019-ethereum-org-\n",
    ),
}
SOURCES_TAKEN = stored(".sources/alone-note/x.txt", "taken\n")


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it_and_writes_nothing(case, lone, machine, tmp_path):
    args, want = REFUSED[case]
    setup = SOURCES_TAKEN if case == "the-sources-are-taken" else None
    work = reset(machine, tmp_path / "m")
    if setup:
        setup(work)
    before = snapshot(work)
    code, out, err = renamed((lone, machine, tmp_path), args, setup)
    assert (code, out, err) == (1, "", want)
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"


ACCENTED = stored(
    "literature/cache/2018-ada-lovelace-paper.md", literature("Paper", "Ådá Lovelace", 2018)
)


@pytest.mark.parametrize(
    ("new", "code"), [("2018-ada-lovelace-other", 0), ("2018-ada-other", 1)], ids=["kept", "cut"]
)
def test_an_accented_author_is_matched_without_its_accents(new, code, lone, machine, tmp_path):
    done = renamed((lone, machine, tmp_path), rename("2018-ada-lovelace-paper", new), ACCENTED)
    assert done[0] == code


def test_a_markdown_file_that_cannot_be_read_stops_the_rename(lone, machine, tmp_path):
    code, out, err = renamed(
        (lone, machine, tmp_path), rename(), stored("docs/body.md", b"# \xff\xfe not utf-8\n")
    )
    assert (code, out) == (1, "")
    assert err == (
        "mem: cannot read docs/body.md to rewrite its links (file is not valid UTF-8): fix it, then rename\n"
    )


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
def test_a_refused_index_after_the_rename_is_worded_as_python_words_it(
    case, lone, machine, tmp_path
):
    """Python renames, then refuses the index it cannot render (exit 1): the note stays renamed, nothing is logged."""
    code, out, err = renamed(
        (lone, machine, tmp_path), rename("lonely-note", "alone-note"), INDEX_REFUSED[case]
    )
    assert (code, out) == (1, "")
    assert err.startswith("mem: knowledge/queue/alone-note.md was renamed but the index")


def locked_file(work: Path) -> None:
    (store_of(work) / "docs" / "guide.md").chmod(stat.S_IREAD)


def locked_note(work: Path) -> None:
    (store_of(work) / "knowledge" / "cache" / "retry-with-a-token.md").chmod(stat.S_IREAD)


def locked_folder(work: Path) -> None:
    (store_of(work) / "knowledge" / "cache").chmod(stat.S_IREAD | stat.S_IEXEC)


def locked_sources(work: Path) -> None:
    (store_of(work) / ".sources").chmod(stat.S_IREAD | stat.S_IEXEC)


@pytest.fixture
def unlocked_on_reset(monkeypatch):
    """The reset of a case deletes the tree: a read-only folder in it is opened first."""
    remove = world.remove_tree

    def unlock_then_remove(path):
        for folder in [path, *path.rglob("*")]:
            if folder.is_dir() and not folder.is_symlink():
                folder.chmod(stat.S_IRWXU)
        remove(path)

    monkeypatch.setattr(world, "remove_tree", unlock_then_remove)


@pytest.mark.skipif(os.name == "nt", reason="Windows keeps no read-only folders")
@pytest.mark.skipif(hasattr(os, "geteuid") and os.geteuid() == 0, reason="root writes everywhere")
@pytest.mark.parametrize(
    ("setup", "message"),
    [
        (locked_file, "docs/guide.md"),
        (locked_note, "knowledge/cache/retry-with-a-token.md"),
        (locked_folder, "knowledge/cache"),
        (locked_sources, ".sources"),
    ],
    ids=["a-linking-file", "the-note", "its-folder", "the-sources-folder"],
)
@pytest.mark.usefixtures("unlocked_on_reset")
def test_a_read_only_target_refuses_before_any_write(setup, message, lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    try:
        setup(work)
        before = snapshot(work)
        code, out, err = renamed((lone, machine, tmp_path), rename(), setup)
        assert (code, out) == (1, "")
        assert err.startswith("mem: not writable: ") and message in err
        assert snapshot(tmp_path / "m") == before, "a refusal wrote something"
    finally:  # give write access back, so pytest can delete the folders
        for folder in (tmp_path / "m", *(tmp_path / "m").rglob("*")):
            if folder.is_dir() and not folder.is_symlink():
                folder.chmod(folder.stat().st_mode | 0o700)


@pytest.mark.skipif(os.name == "nt", reason="Windows keeps no read-only folders")
@pytest.mark.skipif(hasattr(os, "geteuid") and os.geteuid() == 0, reason="root writes everywhere")
@pytest.mark.usefixtures("unlocked_on_reset")
def test_a_write_that_fails_midway_puts_every_file_back(lone, machine, tmp_path):
    """The folder of a late linking file refuses the write, after earlier files were rewritten."""
    work = reset(machine, tmp_path / "m")
    folder = store_of(work) / "research" / "2026-12-cache-study"
    try:
        folder.chmod(stat.S_IREAD | stat.S_IEXEC)
        before = snapshot(work)
        [(code, out, err)] = execute(lone, machine, work, [Call(rename())])
        assert (code, out) == (1, "")
        assert "research" in err and err.endswith("; nothing was written\n"), err
        assert snapshot(work) == before
    finally:
        folder.chmod(stat.S_IRWXU)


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


def skip_on_windows(setup: Callable[[Path], None]) -> Callable[[Path], None]:
    def guarded(work: Path) -> None:
        if os.name == "nt":
            pytest.skip(NEEDS_SYMLINKS)
        setup(work)

    return guarded


def linked_markdown_file(work: Path) -> None:
    store = store_of(work)
    (store / "docs" / "elsewhere.md").write_text("[t](../knowledge/cache/retry-with-a-token.md)\n")
    (store / "docs" / "alias.md").symlink_to(store / "docs" / "elsewhere.md")


def linked_note(work: Path) -> None:
    store = store_of(work)
    real = store / "knowledge" / "queue" / "lonely-note.md"
    (store / "knowledge" / "cache" / "alias-note.md").symlink_to(real)


def linked_sources(work: Path) -> None:
    store = store_of(work)
    (store / "real-sources").mkdir()
    (store / ".sources" / "lonely-note").symlink_to(store / "real-sources")


def linked_new_name(work: Path) -> None:
    store = store_of(work)
    (store / "knowledge" / "queue" / "alone-note.md").symlink_to(store / "nowhere.md")


def linked_new_sources(work: Path) -> None:
    store = store_of(work)
    (store / ".sources" / "alone-note").symlink_to(store / "nowhere")


def linked_log(work: Path) -> None:
    store = store_of(work)
    (store / "elsewhere.log").write_text("", encoding="utf-8")
    (store / ".curation-log").symlink_to(store / "elsewhere.log")


def linked_folder(work: Path) -> None:
    store = store_of(work)
    (store / "knowledge" / "queue").rename(store / "real-queue")
    (store / "knowledge" / "queue").symlink_to(store / "real-queue")


def log_is_a_folder(work: Path) -> None:
    (store_of(work) / ".curation-log").mkdir()


def without_the_marker(work: Path) -> None:
    (store_of(work) / "mem-store.yaml").unlink()


def with_a_broken_index(work: Path) -> None:
    (store_of(work) / "topics.yaml").write_text("cache: [oops\n", encoding="utf-8")


def with_mixed_distinct_from(work: Path) -> None:
    note = store_of(work) / "knowledge" / "queue" / "queues-need-limits.md"
    note.write_text(
        note.read_text("utf-8").replace("[zeta-note,", "[3, zeta-note,"),
        encoding="utf-8",
        newline="\n",
    )


DEFERRED = {
    "help": (["rename", "--help"], {}),
    "short-help": (["rename", "-h"], {}),
    "no-words": (["rename"], {}),
    "one-word": (["rename", "lonely-note"], {}),
    "three-words": (rename("lonely-note", "alone-note", "extra"), {}),
    "an-option": (rename("lonely-note", "alone-note", "--force"), {}),
    "dash-note": (rename("-lonely-note", "alone-note"), {}),
    "dash-stem": (rename("lonely-note", "-alone-note"), {}),
    "abbreviated-command": (["renam", "lonely-note", "alone-note"], {}),
}


# (words, setup, what the refusal says)
REFUSED: dict[str, tuple[list[str], Callable[[Path], None] | None, str]] = {
    "stem-with-a-folder": (rename("lonely-note", "../x"), None, "cannot contain a folder"),
    "stem-with-a-folder-below": (rename("lonely-note", "a/b"), None, "cannot contain a folder"),
    "distinct-from-with-a-number": (
        rename("retry-with-a-token", "retry-with-a-nonce"),
        with_mixed_distinct_from,
        "distinct_from is not a list of names",
    ),
    "a-linking-file-is-a-link": (
        rename(),
        skip_on_windows(linked_markdown_file),
        "docs/alias.md is a link",
    ),
    "a-note-is-a-link": (
        rename("alias-note", "alone-note"),
        skip_on_windows(linked_note),
        "is a link",
    ),
    "the-note-is-in-a-linked-folder": (
        rename("lonely-note", "alone-note"),
        skip_on_windows(linked_folder),
        "link",
    ),
    "the-sources-are-a-link": (
        rename("lonely-note", "alone-note"),
        skip_on_windows(linked_sources),
        ".sources/lonely-note is a link",
    ),
    "the-new-name-is-a-broken-link": (
        rename("lonely-note", "alone-note"),
        skip_on_windows(linked_new_name),
        "points nowhere",
    ),
    "the-new-sources-are-a-broken-link": (
        rename("lonely-note", "alone-note"),
        skip_on_windows(linked_new_sources),
        "points nowhere",
    ),
    "log-is-a-folder": (rename(), log_is_a_folder, ".curation-log"),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_what_a_rename_cannot_take_is_refused_before_any_write(case, lone, machine, tmp_path):
    args, setup, said = REFUSED[case]
    answered(lone, machine, tmp_path, Call(args), setup, 2, said)


def test_a_sandboxed_rename_writes_what_python_writes(lone, machine, tmp_path):
    code, _, _ = renamed(
        (lone, machine, tmp_path), rename("lonely-note", "alone-note"), env={"MEM_SANDBOX": "1"}
    )
    assert code == 0


def test_a_store_without_its_marker_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = renamed(
        (lone, machine, tmp_path), rename("lonely-note", "alone-note"), without_the_marker
    )
    assert (code, out, err) == (
        2,
        "",
        'mem: rename writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_folder_that_does_not_exist_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    code, out, err = renamed(
        (lone, machine, tmp_path),
        rename("lonely-note", "alone-note"),
        env={"MEM_STORE": str(tmp_path / "nonexistent-store")},  # the platform's own spelling
    )
    missing = tmp_path / "nonexistent-store"
    assert (code, out, err) == (2, "", f"mem: the store folder does not exist: {missing}\n")


def test_a_curation_log_that_is_a_link_is_refused_before_any_write(lone, beside, machine, tmp_path):
    """Python renames the files and then fails on the log; a store file is a plain file on every system."""
    refused_naming(
        (lone, beside, machine, tmp_path), rename(), skip_on_windows(linked_log), ".curation-log"
    )


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_in_rename_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, options = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, **options)


def test_broken_topics_leave_the_rename_done_and_the_index_reported(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "lone")
    with_a_broken_index(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(rename("lonely-note", "alone-note"))])
    assert (code, out) == (1, ""), err
    assert "renamed but the index was not updated" in err
    assert list(store_of(work).rglob("alone-note.md"))


@pytest.mark.skipif(os.name == "nt", reason="Windows keeps no non-searchable folders")
@pytest.mark.skipif(hasattr(os, "geteuid") and os.geteuid() == 0, reason="root stats everywhere")
def test_a_path_that_cannot_be_checked_is_refused_before_any_write(lone, machine, tmp_path):
    """A sources folder that lists but cannot be searched cannot be judged."""
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    locked = store_of(work) / ".sources"
    locked.chmod(stat.S_IREAD)
    try:
        [(code, _, err)] = execute(lone, machine, work, [Call(rename("lonely-note", "alone-note"))])
    finally:
        locked.chmod(stat.S_IRWXU)
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert (code, "cannot be checked" in err) == (2, True), err
