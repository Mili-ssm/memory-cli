"""Differential test of the native `mem synthesis list` and `mem synthesis topics` against the Python launcher
(Task R9b1 of the Rust port plan).

Same method as `test_synthesis_new_cli.py`: one machine (a project, a store with a topic tree and syntheses, a data
folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust
binary with no `mem-py` beside it; exit code, stdout, stderr and every file under the machine are compared, so a
deferral fails. `list` and `topics` are native with every refusal of Python's, a synthesis Python loads with an
error (no frontmatter, a YAML error, no `## Summary` first) and a CRLF file included. What stays Python's, before
any write: a synthesis this port reads differently (a heading or character the Python versions read differently, a
YAML value this port does not hold) and what argparse answers (an abbreviated, repeated or `=` option, `--help`).
"""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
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

TOPICS = 'cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nnet: {}\nloose: null\nyes: {}\n"a\\tb": {}\n'


def synthesis_text(
    topics: str, body: str = "## Summary\n\nWhat it says.\n", title: str = "Existing"
) -> str:
    return f"---\ntitle: {title}\ntopics: {topics}\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n{body}"


PARTS = "## Summary\n\ns\n\n## Hot path\n\nx\n\n## Cold path\n\ny\n"
EXISTING = {
    "syntheses/queues.md": synthesis_text("[queue]", PARTS, "\"Queues: a title # with 'quotes'\""),
    "syntheses/vaults.md": synthesis_text("[vault, net]", title='"  Vaults  "'),
    "syntheses/caches.md": (
        "---\ntitle: Caches\ntopics:\n- loose\n# a comment\ncreated: '2026-11-30'\n"
        "updated: '2026-12-05'\n---\n\n## Summary\n\ns\n"
    ),
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in EXISTING.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-list-topics-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def write_in(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def clear_syntheses(work: Path) -> None:
    for path in (store_of(work) / "syntheses").glob("*.md"):
        path.unlink()


def only(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        clear_syntheses(work)
        write_in(rel, text)(work)

    return setup


def defers(rig, args, *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (args, code, err)


# --- list ------------------------------------------------------------------------------------------------------------

LIST = ["synthesis", "list"]


def test_every_synthesis_is_one_line_in_handle_order(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, LIST)
    assert (code, err) == (0, "")
    assert out == (
        "s:caches\t0 parts, updated 2026-12-05\tCaches\n"
        "s:queues\t2 parts, updated 2026-12-02\tQueues: a title # with 'quotes'\n"
        "s:vaults\t0 parts, updated 2026-12-02\tVaults\n"
    )


@pytest.mark.parametrize(
    "topic", ["cache", "queue", "shard", "vault", "net", "loose", "nonesuch", "", "Cache"], ids=str
)
def test_a_topic_keeps_the_syntheses_of_it_and_of_its_descendants(topic, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, [*LIST, "--topic", topic])
    assert (code, err) == (0, "")


def test_a_topic_filter_that_matches_the_whole_tree_and_one_that_matches_none(
    lone, machine, tmp_path
):
    _, out, _ = run_one(lone, machine, tmp_path, [*LIST, "--topic", "cache"])
    assert out.count("\n") == 1
    _, out, _ = run_one(lone, machine, tmp_path, [*LIST, "--topic", "shard"])
    assert not out


@pytest.mark.parametrize(
    "files",
    [
        {},
        {"syntheses/one.md": synthesis_text("[]", title="Only")},
        {
            "syntheses/z.md": synthesis_text("[net]", title="Zeta"),
            "syntheses/a-b.md": synthesis_text("[net]", PARTS + "\n## Summary\n\nagain\n", "Ay"),
            "syntheses/a.md": synthesis_text("[net]", title="日本語 ✓ ñ"),
            "syntheses/notes.txt": "not a synthesis\n",
        },
        {
            "syntheses/t.md": synthesis_text(
                "[net]",
                "## Summary\n\nx\n\n## Résumé\n\ny\n\n## 日本語 ✓\n\nz\n\n## Ñandú ü\n\nw\n",
            )
        },
        {
            "syntheses/t.md": synthesis_text(
                "[net]", "## \uff33\uff55\uff4d\uff4d\uff41\uff52\uff59\n\nx\n"
            )
        },
        {"syntheses/t.md": synthesis_text("[net]", title="'quoted: title'")},
        {"syntheses/t.md": synthesis_text("[net]", title="'a  # b'")},
        {"syntheses/t.md": synthesis_text("[net]").replace("2026-12-02", "'2026-12-02'")},
        {"syntheses/t.md": synthesis_text("[net]").replace("2026-12-02", "later")},
    ],
    ids=[
        "none",
        "one",
        "several",
        "unicode-headings",
        "full-width-summary",
        "yaml-quoted-title",
        "hash-title",
        "quoted-date",
        "text-date",
    ],
)
def test_the_listing_of_other_stores(files, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        clear_syntheses(work)
        for rel, text in files.items():
            write_in(rel, text)(work)

    code, _, err = run_one(lone, machine, tmp_path, LIST, setup=setup)
    assert (code, err) == (0, "")


def test_a_store_without_a_syntheses_folder_prints_nothing(lone, machine, tmp_path):
    def none(work: Path) -> None:
        clear_syntheses(work)
        (store_of(work) / "syntheses").rmdir()

    assert run_one(lone, machine, tmp_path, LIST, setup=none) == (0, "", "")


def test_without_a_topic_tree_a_topic_is_only_itself(lone, machine, tmp_path):
    def none(work: Path) -> None:
        (store_of(work) / "topics.yaml").unlink()

    code, out, _ = run_one(lone, machine, tmp_path, [*LIST, "--topic", "queue"], setup=none)
    assert code == 0 and out.startswith("s:queues")
    _, out, _ = run_one(lone, machine, tmp_path, [*LIST, "--topic", "cache"], setup=none)
    assert not out


@pytest.mark.parametrize(
    "args",
    [
        [*LIST, "--top", "cache"],
        [*LIST, "--topic=cache"],
        [*LIST, "--topic", "a", "--topic", "cache"],
    ],
    ids=str,
)
def test_an_abbreviated_joined_or_repeated_option_is_listed_as_python_lists_it(
    args, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, err) == (0, "") and out.startswith("s:queues")


def test_a_store_that_is_named_by_root_is_listed(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, ["--root", "../store", *LIST])
    assert code == 0, err


@pytest.mark.parametrize(
    ("name", "text", "error"),
    [
        ("no frontmatter", "just text\n", "ValueError: no YAML frontmatter"),
        (
            "no summary",
            synthesis_text("[net]", "## Details\n\nx\n"),
            "ValueError: the first section must be `## Summary`",
        ),
        ("a broken yaml", "---\ntitle: [oops\n---\n", "ParserError: while parsing a flow sequence"),
        (
            "an accent first",
            synthesis_text("[net]", "## R\u00e9sum\u00e9\n\nx\n"),
            "ValueError: the first section must be `## Summary`",
        ),
        (
            "a frontmatter that is no mapping",
            "---\n- a\n---\n",
            "ValueError: frontmatter is not a mapping",
        ),
        (
            "a crlf file with no summary",
            synthesis_text("[net]", "## Details\n").replace("\n", "\r\n"),
            "ValueError: the first section must be `## Summary`",
        ),
    ],
    ids=lambda v: v if isinstance(v, str) and " " in v else "",
)
def test_a_synthesis_that_python_skips_is_skipped_with_its_error(name, text, error, rig):
    lone, _, machine, tmp_path = rig
    code, out, err = run_one(
        lone, machine, tmp_path, LIST, setup=write_in("syntheses/bad.md", text)
    )
    assert code == 0 and out.startswith("s:caches"), name
    assert err.endswith(f"{os.sep}syntheses{os.sep}bad.md: {error}\n") and err.count("\n") == 1, err


@pytest.mark.parametrize(
    "root", ["../store", "./../store", "../store/"], ids=["relative", "dot-parts", "trailing-slash"]
)
def test_the_skipped_path_is_the_one_pathlib_prints(root, rig):
    lone, _, machine, tmp_path = rig
    setup = write_in("syntheses/bad.md", "just text\n")
    call = Call(["--root", root, *LIST])
    _, err = answered(lone, machine, tmp_path, call, setup, 0, "s:queues")
    assert err.startswith("mem: skipped ") and "bad.md: " in err, err


def test_a_crlf_synthesis_is_listed_as_python_lists_it(lone, machine, tmp_path):
    setup = write_in("syntheses/crlf.md", synthesis_text("[net]", PARTS).replace("\n", "\r\n"))
    code, out, err = run_one(lone, machine, tmp_path, LIST, setup=setup)
    assert (code, err) == (0, "") and "s:crlf\t2 parts, updated 2026-12-02\tExisting\n" in out


def test_a_synthesis_with_a_byte_order_mark_is_listed_as_python_lists_it(lone, machine, tmp_path):
    setup = write_in("syntheses/bom.md", "\ufeff" + synthesis_text("[net]", PARTS))
    code, out, err = run_one(lone, machine, tmp_path, LIST, setup=setup)
    assert (code, err) == (0, "") and "s:bom\t2 parts, updated 2026-12-02\tExisting\n" in out


@pytest.mark.parametrize("crlf", [False, True], ids=["bom", "bom-and-crlf"])
def test_the_topics_of_a_synthesis_with_a_byte_order_mark_are_replaced_as_python_replaces_them(
    crlf, lone, machine, tmp_path
):
    text = "\ufeff" + synthesis_text("[queue]")
    setup = write_in("syntheses/queues.md", text.replace("\n", "\r\n") if crlf else text)
    run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)


@pytest.mark.parametrize(
    "setup",
    [
        write_in(
            "syntheses/bad.md",
            synthesis_text("[net]", "## Summary\n\nx\n\n## Re\u209dume\n\ny\n"),
        ),
        write_in(
            "syntheses/bad.md",
            "---\ntitle: T\ntopics: [net]\rcreated: x\nupdated: x\n---\n\n## Summary\n",
        ),
    ],
    ids=["a-letter-newer-than-some-pythons", "a-lone-carriage-return-in-the-frontmatter"],
)
def test_a_synthesis_the_pythons_read_alike_enough_is_listed_natively(
    setup, lone, machine, tmp_path
):
    _, _, err = run_one(lone, machine, tmp_path, LIST, setup=setup)
    assert "hand-over" not in err


def test_a_synthesis_whose_yaml_does_not_load_is_skipped_by_name(rig):
    lone, _, machine, tmp_path = rig
    setup = write_in("syntheses/bad.md", "---\na: &x [*x]\n---\n")
    _, err = answered(lone, machine, tmp_path, Call(LIST), setup, 0, "s:queues")
    assert "skipped" in err and "bad.md" in err, err


# --- topics ----------------------------------------------------------------------------------------------------------


def topics(target: str, ids: str) -> list[str]:
    return ["synthesis", "topics", target, ids]


def read(work: Path, handle: str) -> str:
    return (store_of(work) / "syntheses" / f"{handle}.md").read_text("utf-8")


@pytest.mark.parametrize(
    ("target", "ids"),
    [
        ("s:queues", "cache"),
        ("s:queues", "cache,shard"),
        ("s:queues", " shard , ,cache ,shard"),
        ("queues", "cache"),
        ("s:queues", "yes,cache"),
        ("s:vaults", "vault"),
        ("s:caches", "cache,shard"),
        ("s:queues", "queue"),
    ],
    ids=str,
)
def test_the_topics_are_replaced_as_python_replaces_them(target, ids, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, topics(target, ids))
    assert (code, err) == (0, "")
    assert out.startswith(f"s:{target.removeprefix('s:')}\ttopics ")


def test_the_file_the_log_and_the_usage_line_are_what_python_writes(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache, shard"))
    assert (code, out, err) == (0, "s:queues\ttopics cache, shard\n", "")
    work = tmp_path / "m"
    text = read(work, "queues")
    assert "topics: [cache, shard]\n" in text and "updated: '" in text
    assert text.endswith(PARTS)
    log = (store_of(work) / "syntheses" / ".curation-log").read_text("utf-8")
    assert '"action": "topics"' in log and '"handle": "queues"' in log
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "synthesis", "action": "topics"' in usage


def test_a_block_list_with_a_comment_becomes_a_flow_list(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, topics("s:caches", "shard"))
    assert code == 0, err
    head = read(tmp_path / "m", "caches").split("---")[1]
    assert "topics: [shard]\n" in head and "# a comment" in head


def test_two_calls_in_a_row_log_twice(lone, machine, tmp_path):
    calls = [Call(topics("s:queues", "cache")), Call(topics("s:queues", "shard"))]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}
    log = (store_of(tmp_path / "m") / "syntheses" / ".curation-log").read_text("utf-8")
    assert log.count('"action": "topics"') == 2


@pytest.mark.parametrize(
    ("args", "message"),
    [
        (topics("s:none", "cache"), "no synthesis named s:none"),
        (topics("s:Queues", "cache"), "no synthesis named s:Queues"),
        (topics("s:", "cache"), "no synthesis named s:"),
        (topics("s:queues#hot-path", "cache"), "topics takes s:<handle>"),
        (topics("s:queues", ""), "at least one topic is required"),
        (topics("s:queues", " , ,"), "at least one topic is required"),
        (topics("s:queues", "cache,nonesuch"), "unknown topic 'nonesuch'"),
        (topics("s:queues", "vault"), "s:vaults already covers the topic vault"),
        (topics("s:queues", "cache,net,vault"), "s:vaults already covers the topic net"),
        (topics("s:none#x", "nonesuch"), "no synthesis named s:none#x"),
    ],
    ids=str,
)
def test_a_refusal_has_pythons_words_and_writes_nothing(args, message, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: {message}")
    assert not (store_of(tmp_path / "m") / "syntheses" / ".curation-log").exists()


def test_a_store_without_a_topic_tree_refuses_with_its_words(lone, machine, tmp_path):
    def none(work: Path) -> None:
        (store_of(work) / "topics.yaml").unlink()

    code, out, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=none)
    assert (code, out, err) == (2, "", "mem: topics.yaml is missing\n")


def test_a_topic_tree_that_is_not_a_mapping_refuses_with_its_words(lone, machine, tmp_path):
    def listed(work: Path) -> None:
        (store_of(work) / "topics.yaml").write_text("- a\n", encoding="utf-8", newline="\n")

    code, _, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=listed)
    assert (code, err) == (2, "mem: topics.yaml must be a mapping of topic ids\n")


def test_a_broken_synthesis_is_refused_with_its_error_when_it_is_the_target(
    lone, machine, tmp_path
):
    setup = write_in("syntheses/queues.md", synthesis_text("[queue]", "## Details\n\nx\n"))
    code, _, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)
    assert (code, err) == (
        2,
        "mem: queues.md: ValueError: the first section must be `## Summary`\n",
    )


def test_another_broken_synthesis_is_skipped_by_the_clash_check(lone, machine, tmp_path):
    setup = write_in("syntheses/broken.md", "no frontmatter\n")
    code, _, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)
    assert (code, err) == (0, "")


def test_a_synthesis_without_a_topics_field_is_refused(lone, machine, tmp_path):
    setup = write_in("syntheses/queues.md", synthesis_text("[queue]").replace("topics:", "tags:"))
    code, _, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)
    assert code == 2 and err.startswith("mem: ")


def test_a_synthesis_with_crlf_in_its_frontmatter_is_refused_with_its_words(
    lone, machine, tmp_path
):
    setup = write_in("syntheses/queues.md", synthesis_text("[queue]").replace("\n", "\r\n"))
    code, out, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)
    assert (code, out, err) == (
        2,
        "",
        "mem: queues.md has CRLF line ends: convert it to LF first\n",
    )


def test_a_synthesis_with_crlf_only_in_its_body_has_its_topics_replaced(lone, machine, tmp_path):
    text = synthesis_text("[queue]", "## Summary\r\n\r\nx\r\n")
    setup = write_in("syntheses/queues.md", text)
    code, out, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=setup)
    assert (code, err) == (0, "") and out.startswith("s:queues\ttopics ")


def test_a_file_that_cannot_be_written_is_refused(lone, machine, tmp_path):
    def locked(work: Path) -> None:
        (store_of(work) / "syntheses" / "queues.md").chmod(0o444)

    code, _, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=locked)
    assert (code, err) == (2, "mem: not writable: queues.md\n")


def test_a_sandboxed_session_answers_as_python_does(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, topics("s:queues", "cache"), env={"MEM_SANDBOX": "1"})
    run_one(lone, machine, tmp_path, LIST, env={"MEM_SANDBOX": "1"})


@pytest.mark.parametrize(
    ("name", "args", "setup"),
    [
        ("a topic with a control character", topics("s:queues", "a\tb"), None),
        ("a broken yaml topic tree", topics("s:queues", "cache"), "yaml"),
    ],
    ids=lambda v: v if isinstance(v, str) and " " in v else "",
)
def test_odd_topics_are_answered_by_the_binary(name, args, setup, rig):
    def prepare(work: Path) -> None:
        if setup == "yaml":
            (store_of(work) / "topics.yaml").write_text("a: [\n", encoding="utf-8", newline="\n")

    lone, _, machine, tmp_path = rig
    if setup is None:
        wrote = {"home/store/syntheses/queues.md": r"a\tb"}
        answered(lone, machine, tmp_path, Call(args), prepare, 0, "s:queues", wrote)
    else:
        answered(lone, machine, tmp_path, Call(args), prepare, 2, "invalid YAML in topics.yaml")


def test_a_store_that_is_not_marked_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def unmarked(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    code, out, err = run_one(lone, machine, tmp_path, topics("s:queues", "cache"), setup=unmarked)
    assert (code, out, err) == (
        2,
        "",
        'mem: synthesis writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


# --- refs and the rest of argparse's ---------------------------------------------------------------------------------

DEFERRED = {
    "list-help": [*LIST, "--help"],
    "list-extra-word": [*LIST, "queues"],
    "topics-one-word": ["synthesis", "topics", "s:queues"],
    "topics-help": ["synthesis", "topics", "--help"],
    "topics-an-option": ["synthesis", "topics", "s:queues", "cache", "--owner-approved"],
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_argparse_answers_goes_to_python_before_any_write(case, rig):
    def proposals(work: Path) -> None:
        (work / "home" / "proj" / "proposals.txt").write_text(
            "hot-path | 1 | add n:x\n", encoding="utf-8"
        )

    defers(rig, DEFERRED[case], setup=proposals)
