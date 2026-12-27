"""Option spellings every native command reads through the shared rewrite (`rust/mem/src/cli/canonical.rs`).

An empty `--opt=` of an option that takes one value is `--opt ''` for argparse; the commands' own parsers read the
second form, so the first used to be handed over. Each case compares the native binary (a lone copy: a deferral
fails) with Python on a read command, a write command, a memory write that logs and a value Python refuses. The rewrite itself is checked against argparse by `tests/architecture/test_cli_canonical_corpus.py`.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess

import pytest
from memory_cli import mem
from parity.refusals_w2a import refused_natively
from parity.write_cli_world import (
    Call,
    Machine,
    compare,
    init_project,
    pinned_env,
)

pytestmark = pytest.mark.slow

RECORD = (
    "---\nkind: lesson\nclaim: A live lesson\ncreated: 2026-11-20\nobserved: 2\nstatus: active\n---\n"
    "Body line.\n\n## Why\n\nBecause.\n"
)


NOTE = (
    "---\nclaim: Retry the cache queue with a token\ntopics: [cache]\nconfidence: high\nlevel: basic\n"
    "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nRetry with a token.\n"
)


def build(root):
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    folder = machine.project / ".memory"
    folder.mkdir()
    (folder / "live-lesson.md").write_bytes(RECORD.encode("utf-8"))
    (machine.store / "memories").mkdir(parents=True)
    note = machine.store / "knowledge" / "cache" / "retry-with-a-token.md"
    note.parent.mkdir(parents=True)
    note.write_text(NOTE, encoding="utf-8", newline="\n")
    (machine.store / "topics.yaml").write_text("cache: {}\n", encoding="utf-8", newline="\n")
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("option-forms-cli"))


# case: (argv, exit status of both implementations)
NATIVE = {
    "write-confirm-note": (["confirm", "live-lesson", "--note="], 0),
    "write-observe-source-refused": (["observe", "live-lesson", "--source="], 2),
    "write-remember-source": (
        ["remember", "--kind", "lesson", "--claim", "A new lesson", "--source="],
        0,
    ),
    "write-remember-empty-claim-refused": (["remember", "--kind", "lesson", "--claim="], 2),
    "write-abbreviated": (["confirm", "live-lesson", "--no="], 0),
    "write-dash-led-value-refused": (["confirm", "live-lesson", "--note", "-x"], 2),
    # a forgotten value is an error, never the text that gets stored
    "write-separator-as-value-refused": (["remember", "--claim", "--", "--kind", "lesson"], 2),
    "write-accented-dash-value-refused": (["confirm", "live-lesson", "--note", "-é"], 2),
    "write-repeated-option": (
        ["confirm", "live-lesson", "--source", "s", "--note", "one", "--note", "two"],
        0,
    ),
    "read-stats-path-alone-refused": (["stats", "a"], 2),
    "write-unify-mixed-forms-refused": (["unify", "a", "--drop", "b"], 2),
    "read-curate-from-alone-is-ignored": (["curate", "--from", "x"], 0),
    # one case for each shape a value or a word that starts with a dash, a repeat or a `--` takes
    "write-dash-value-after-equals": (
        ["confirm", "live-lesson", "--source", "s", "--note=--no"],
        0,
    ),
    "write-dash-value-with-a-space": (
        ["confirm", "live-lesson", "--source", "s", "--note", "- one"],
        0,
    ),
    "write-negative-number-value": (["confirm", "live-lesson", "--source", "s", "--note", "-5"], 0),
    "read-search-text-with-a-dash": (["search", "-retry cache"], 0),
    "read-search-negative-number": (["search", "-1"], 0),
    "read-search-after-separator": (["search", "--", "--cache"], 0),
    "read-search-trailing-separator": (["search", "cache", "--"], 0),
    "read-repeated-option": (["find", "--topic", "none", "--topic", "cache"], 0),
    "read-repeated-limit": (["search", "cache", "--limit", "3", "--limit", "2"], 0),
    "read-show-section": (["show", "knowledge/cache/retry-with-a-token.md", "--section="], 0),
    "read-show-abbreviated": (["show", "knowledge/cache/retry-with-a-token.md", "--sec="], 0),
}


@pytest.mark.parametrize(("args", "status"), list(NATIVE.values()), ids=list(NATIVE))
def test_an_option_spelling_is_read_natively_as_python_reads_it(
    args, status, lone, machine, tmp_path
):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == status


def test_an_empty_value_python_refuses_is_refused_natively(lone, machine, tmp_path):
    calls = [Call(["confirm", "live-lesson", "--for="])]
    refused_natively(lone, machine, tmp_path, calls, ["--for", "''"])


# case: (argv, what the usage error names)
UNREADABLE = {
    "root-that-starts-with-a-dash": (["--root", "-x", "memories"], "--root: expected a folder"),
    "abbreviated-root-without-a-value": (["--ro"], "--ro: expected a folder"),
    "a-long-line-is-cut": (["confirm", "--", "-" + "x" * 2000], "xxx…"),
}


@pytest.mark.parametrize(("args", "named"), list(UNREADABLE.values()), ids=list(UNREADABLE))
def test_a_line_no_parser_reads_is_a_usage_error(args, named, lone, machine, tmp_path):
    refused_natively(lone, machine, tmp_path, [Call(args)], [named])


def free_text_options() -> list[tuple[str, ...]]:
    """`(command..., option)` for every option of argparse that takes one value of any text."""
    found: list[tuple[str, ...]] = []

    def walk(parser: argparse.ArgumentParser, path: tuple[str, ...]) -> None:
        for action in parser._actions:  # pyright: ignore[reportPrivateUsage]
            if isinstance(action, argparse._SubParsersAction):  # pyright: ignore[reportPrivateUsage]
                for name, sub in action.choices.items():  # pyright: ignore[reportUnknownVariableType]
                    walk(sub, (*path, name))  # pyright: ignore[reportUnknownArgumentType]
            elif (
                action.option_strings
                and action.nargs is None
                and action.type is None
                and action.choices is None
            ):
                found.append((*path, action.option_strings[-1]))

    walk(mem.build_parser(), ())
    return [words for words in found if words[0] not in RUNTIME]


# their parsers are the drivers' own, not the canonical line
RUNTIME = ("hook", "capture", "auto", "research", "corroborate", "integrate", "synthesize")


@pytest.mark.parametrize("words", free_text_options(), ids=" ".join)
def test_every_free_text_option_takes_a_value_that_starts_with_a_dash(
    words, lone, machine, tmp_path
):
    """Whatever the command says of the rest of the line, it does not refuse to read the value."""
    *command, option = words
    home = shutil.copytree(machine.root, tmp_path / "world", symlinks=True) / "home"
    if (command, option) == (["synthesis", "split"], "--group"):
        command = [*command, "--apply", "p.json"]  # `--group` alone is no call
    done = subprocess.run(
        [*lone, *command, option, "- dash value"],
        env=pinned_env(machine) | {"MEM_STORE": str(home / "store"), "HOME": str(home)},
        cwd=home / "proj",
        capture_output=True,
        stdin=subprocess.DEVNULL,
        check=False,
    )
    said = done.stderr.decode("utf-8", "replace")
    assert "expected one argument" not in said
    assert "starts with a dash" not in said
