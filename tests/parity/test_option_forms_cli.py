"""Option spellings every native command reads through the shared rewrite (`rust/mem/src/cli/canonical.rs`).

An empty `--opt=` of an option that takes one value is `--opt ''` for argparse; the commands' own parsers read the
second form, so the first used to be handed over. Each case compares the native binary (a lone copy: a deferral
fails) with Python on a read command, a write command, a memory write that logs and a value Python refuses. The rewrite itself is checked against argparse by `tests/architecture/test_cli_canonical_corpus.py`.
"""

from __future__ import annotations

import pytest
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
    "write-dash-led-value": (["confirm", "live-lesson", "--note=-x"], 2),
    "read-show-section": (["show", "knowledge/cache/retry-with-a-token.md", "--section="], 0),
    "read-show-abbreviated": (["show", "knowledge/cache/retry-with-a-token.md", "--sec="], 0),
}


@pytest.mark.parametrize(("args", "status"), list(NATIVE.values()), ids=list(NATIVE))
def test_an_empty_equals_value_is_read_natively_as_python_reads_it(
    args, status, lone, machine, tmp_path
):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == status


def test_an_empty_value_python_refuses_is_refused_natively(lone, machine, tmp_path):
    calls = [Call(["confirm", "live-lesson", "--for="])]
    refused_natively(lone, machine, tmp_path, calls, ["--for: ''"])


# case: (argv, what the usage error names)
UNREADABLE = {
    "root-that-starts-with-a-dash": (["--root", "-x", "memories"], "--root: expected a folder"),
    "abbreviated-root-without-a-value": (["--ro"], "--ro: expected a folder"),
    "a-long-line-is-cut": (["confirm", "--", "-" + "x" * 2000], "xxx…"),
}


@pytest.mark.parametrize(("args", "named"), list(UNREADABLE.values()), ids=list(UNREADABLE))
def test_a_line_no_parser_reads_is_a_usage_error(args, named, lone, machine, tmp_path):
    refused_natively(lone, machine, tmp_path, [Call(args)], [named])
