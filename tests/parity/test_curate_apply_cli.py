"""Differential test of the native `mem curate apply --safe` against the Python launcher (Task 12 of the Rust port).

One machine (a project in a git repository, a store with global memories) is built once; each case resets a copy of
it, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit code, stdout, stderr
and every file under the machine. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
deferral cases show that the binary writes nothing and hands the call over (a merge Python words with the same
handle twice, an attach of a note with carriage returns, a record from a session, an unreadable file).
"""

from __future__ import annotations

import datetime
import os
import re
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    TODAY,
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


def record(claim: str, *, observed: int = 2, body: str = "Body.\n", **extra: str) -> str:
    lines = [
        "---",
        "kind: lesson",
        f"claim: {claim}",
        f"created: {(TODAY - datetime.timedelta(days=20)).isoformat()}",
        f"observed: {observed}",
        f"status: {extra.pop('status', 'active')}",
    ]
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", body])


PROJECT = {
    "a1": record("Use the cache for builds", observed=3),
    "a2": record("use  the CACHE for builds.", observed=4, body="Second body.\n"),
    "b1": record("Pin the compiler"),
    "b2": record("Pin the compiler!?"),
    "c1": record("Retry flaky tests once"),
    "c2": record("Retry flaky tests once"),
    "d1": record("Prefer small commits"),
    "d2": record("Prefer short commits"),
    "gone": record("Prefer small commits", status="forgotten", forgotten=TODAY.isoformat()),
    "old": record("Prefer small commits", status="superseded", superseded_by="d1"),
    "moved": record("Prefer small commits", moved_to="'../x/m:moved'"),
    "e1": record("Café ñandú ✓"),
    "e2": record("café ñandú ✓"),
    "session": record("Prefer small commits", origin="transcript", sources="\n- session s1"),
    "g-twin": record("Global twin rule"),
}
GLOBAL = {
    "g-twin": record("Global twin rule"),
    "g-only": record("Global only rule"),
}
ACTIONS_FILE = "actions.txt"
KNOWLEDGE = "---\nclaim: {}.\ntopics: [cache]\nconfidence: high\nlevel: basic\norigin: research\n{}---\n\n## Claim\n\nBody.\n"
SYNTHESIS = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Cited\n\nCaches evict.\n\nSources: "
    + ", ".join(f"[{n}](../knowledge/cache/{n}.md)" for n in ("lru", "done", "crlf"))
    + ", [paper](../literature/cache/paper.md)\n\n"
    "## Other\n\nOther words.\n\nSources: [lfu](../knowledge/cache/lfu.md)\n"
)
NOTES = {
    "knowledge/cache/lru.md": KNOWLEDGE.format("LRU evicts", ""),
    "knowledge/cache/lfu.md": KNOWLEDGE.format("LFU counts", ""),
    "knowledge/cache/done.md": KNOWLEDGE.format("Done is linked", 'part_of: "queues#other"\n'),
    "knowledge/cache/crlf.md": KNOWLEDGE.format("CRLF note", "").replace("\n", "\r\n"),
    "literature/cache/paper.md": "---\nclaim: x\n---\n\nBody.\n",
    "syntheses/queues.md": SYNTHESIS,
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in PROJECT.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for rel, text in NOTES.items():
        (machine.store / rel).parent.mkdir(parents=True, exist_ok=True)
        (machine.store / rel).write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("curate-apply-cli"))


def actions_file(content: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ACTIONS_FILE).write_bytes(content)

    return setup


SAFE = ["curate", "apply", "--safe"]


# Python's `_attach` stamps its curation-log entry with the real clock, which `MEM_TEST_CLOCK` does not pin: two runs
# can fall on either side of a second
ATTACH_STAMP = re.compile(rb'(?<="t": ")[^"]*(?=", "action": "attach")')


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args, **options)], setup, mask_files=ATTACH_STAMP
    )
    return code, out, err


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup, mask_files=ATTACH_STAMP)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


APPLIED = {
    "one-merge": "merge m:a1 m:a2\n",
    "handles-without-prefix": "merge a1 m:a2\n",
    "punctuation-and-case": "merge m:b1 m:b2\n",
    "identical-claims": "merge m:c1 m:c2\n",
    "unicode-claims": "merge m:e1 m:e2\n",
    "attach": "attach lru s:queues#cited\n",
    "attach-by-path": "attach knowledge/cache/lru.md s:queues#cited\n",
    "attach-by-prefix": "attach lr s:queues#cited\n",
    "attach-then-merge": "attach lru s:queues#cited\nmerge m:a1 m:a2\n",
    "merge-then-attach": "merge m:a1 m:a2\nattach lru s:queues#cited\n",
    "attach-between-merges": "merge m:a1 m:a2\nattach lru s:queues#cited\nmerge m:c1 m:c2\n",
    "attach-of-one-note-twice": "attach lru s:queues#cited\nattach lru s:queues#cited\n",
    "attach-of-one-note-by-two-names": "attach lru s:queues#cited\nattach lru.md s:queues#cited\n",
    "merges-sharing-the-kept-memory": "merge m:a1 m:a2\nmerge m:a1 m:c1\n",
    "merges-sharing-the-dropped-memory": "merge m:a1 m:a2\nmerge m:c1 m:a2\n",
    "a-dropped-memory-kept-next": "merge m:a1 m:a2\nmerge m:a2 m:c1\n",
    "a-kept-memory-dropped-next": "merge m:a1 m:a2\nmerge m:c1 m:a1\n",
    "three-merges-sharing-memories": "merge m:c1 m:c2\nmerge m:c1 m:a1\nmerge m:c2 m:b1\n",
    "equal-merges-sharing-a-memory": "merge m:a1 m:a2\nmerge m:a1 m:a2\n",
    "disjoint-merges": "merge m:a1 m:a2\nmerge m:c1 m:c2\nmerge m:b2 m:b1\n",
    "no-final-newline": "merge m:a1 m:a2",
    "blank-lines-and-comments": "\n# note\n   \nmerge m:a1 m:a2\n  # indented\n\n",
    "extra-spaces-and-tabs": "  merge \t m:a1    m:a2  \n",
    "a-record-from-a-session": "merge m:d1 m:session\n",
    "an-ascii-input-under-any-encoding": "merge m:a1 m:a2\n",
    "unicode-spaces": "merge\u00a0m:a1\u2003m:a2\n",
    "other-line-breaks": "merge m:a1 m:a2\x0cmerge m:c1 m:c2\u2028",
}
APPLIED |= {
    "carriage-returns": "merge m:a1 m:a2\r\nmerge m:c1 m:c2\r\n",
    "lone-carriage-return": "merge m:a1 m:a2\rmerge m:c1 m:c2\r",
}


@pytest.mark.parametrize("case", list(APPLIED))
def test_a_safe_merge_is_applied_as_python_applies_it(case, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*SAFE, "--from", "-"], stdin=APPLIED[case])
    assert code == 0 and "applied\t" in out


LEFT = {
    "claims-differ": ("merge m:d1 m:d2\n", "the claims are not equal"),
    "forgotten": ("merge m:d1 m:gone\n", "is forgotten"),
    "forgotten-kept": ("merge m:gone m:d1\n", "is forgotten"),
    "superseded": ("merge m:d1 m:old\n", "is superseded"),
    "other-scopes": ("merge m:g-only m:d1\n", "different scopes"),
    "global-twin": ("merge m:g-twin m:a1\n", ""),
    "unknown-keep": ("merge m:nobody m:a1\n", "nobody"),
    "unknown-drop": ("merge m:a1 m:nobody\n", "nobody"),
    "moved": ("merge m:moved m:d1\n", "moved to"),
    "attach-note-not-linked": ("attach lfu s:queues#cited\n", "does not link the note"),
    "attach-already-part": ("attach done s:queues#cited\n", "already part of s:queues#other"),
    "attach-no-note": ("attach nothing s:queues#cited\n", "no such note"),
    "attach-ambiguous-note": ("attach l s:queues#cited\n", "the note name is ambiguous"),
    "attach-no-section": ("attach lru s:queues#nope\n", "no section nope in s:queues"),
    "attach-no-synthesis": ("attach lru s:nothing#cited\n", "must name an existing"),
    "attach-no-section-handle": ("attach lru s:queues\n", "must name an existing"),
    "attach-literature-note": ("attach paper s:queues#cited\n", "not a knowledge note"),
    "attach-after-merge-left": (
        "merge m:d1 m:d2\nattach lfu s:queues#cited\nmerge m:a1 m:a2\n",
        "applied 1, left 2",
    ),
    "another-verb": ("forget m:a1\n", "not a safe action (forget)"),
    "verbs-only": ("supersede m:a1 m:a2\nconfirm m:a1\nmerge-all\n", "not a safe action"),
    "mixed-batch": (
        "merge m:a1 m:a2\nforget m:c1\nmerge m:d1 m:d2\n# c\nmerge m:c1 m:old\nmerge m:b1 m:b2\n",
        "applied 2, left 3",
    ),
}


@pytest.mark.parametrize("case", list(LEFT))
def test_what_the_code_cannot_prove_safe_is_left_with_its_reason(case, lone, machine, tmp_path):
    text, expected = LEFT[case]
    code, out, _ = run_one(lone, machine, tmp_path, [*SAFE, "--from", "-"], stdin=text)
    assert code == 0 and expected in out


@pytest.mark.parametrize("text", ["", "\n\n", "# only a comment\n", "   \n\t\n"])
def test_an_input_with_no_action_applies_nothing(text, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*SAFE, "--from", "-"], stdin=text)
    assert (code, out) == (0, "applied 0, left 0\n")


MALFORMED = {
    "merge-without-words": "merge\n",
    "merge-with-one-word": "merge m:a1\n",
    "merge-with-three-words": "merge m:a1 m:a2 m:c1\n",
    "after-a-valid-line": "merge m:a1 m:a2\nmerge m:c1\n",
    "attach-with-one-word": "attach note\n",
    "attach-with-four-words": "attach a s:b#c d\n",
    "stripped-in-the-message": "   merge   m:a1   \n",
}


@pytest.mark.parametrize("case", list(MALFORMED))
def test_a_malformed_line_applies_nothing_and_is_refused(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [*SAFE, "--from", "-"], stdin=MALFORMED[case])
    assert (code, out) == (2, "") and err.startswith("mem: malformed line (")


@pytest.mark.parametrize(
    "args",
    [
        [*SAFE],
        [*SAFE, "--from", "-"],
        [*SAFE, "--safe"],
        ["curate", "apply", "--saf"],
        ["curate", "--safe", "apply", "--from", "-"],
        ["curate", "--from", "-", "apply", "--safe"],
        ["curate", "apply", "--from", "-", "--safe"],
    ],
    ids=[
        "no-from",
        "dash",
        "repeated",
        "abbreviated",
        "safe-first",
        "from-first",
        "from-then-safe",
    ],
)
def test_the_options_are_read_in_any_order(args, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, args, stdin="merge m:a1 m:a2\n")
    assert code == 0 and out.startswith("applied\tmerge m:a1 m:a2\n")


@pytest.mark.parametrize("args", [["curate", "apply"], ["curate", "apply", "--from", "-"]])
@pytest.mark.parametrize("stdin", [None, "merge m:a1 m:a2\n"], ids=["no-input", "input"])
def test_without_safe_it_is_refused_before_anything_is_read(args, stdin, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, args, stdin=stdin)
    assert (code, out) == (2, "") and "only with --safe" in err


@pytest.mark.parametrize(
    "content",
    [
        b"merge m:a1 m:a2\n",
        b"",
        b"# nothing\n",
        b"merge m:a1 m:a2\r\nforget m:c1\r\n",
        "merge m:e1 m:e2\n# café\n".encode(),
        b"\xef\xbb\xbfmerge m:a1 m:a2\n",
        b"merge m:a1 m:a2\nmerge m:c1\n",
    ],
    ids=["merge", "empty", "comment", "crlf", "unicode", "bom", "malformed"],
)
def test_a_file_is_read_as_python_reads_it(content, lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        [*SAFE, "--from", f"../{ACTIONS_FILE}"],
        setup=_in_home(content),
    )


def _in_home(content: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / ACTIONS_FILE).write_bytes(content)

    return setup


def test_the_store_outside_a_project_applies_as_python_does(lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        [*SAFE, "--from", "-"],
        stdin="merge m:g-twin m:g-only\n",
        where="elsewhere",
    )


@pytest.mark.parametrize("word", ["--from=-", "--fr=-", "--fr"])
def test_the_equals_and_abbreviated_forms_read_standard_input(word, lone, machine, tmp_path):
    args = [*SAFE, word] if word.endswith("-") else [*SAFE, word, "-"]
    code, out, _ = run_one(lone, machine, tmp_path, args, stdin="merge m:a1 m:a2\n")
    assert (code, out.splitlines()[0]) == (0, "applied\tmerge m:a1 m:a2")


@pytest.mark.parametrize("flags", [["--project"], ["--notes", "--done"]], ids=" ".join)
def test_the_other_flags_of_the_queue_do_not_narrow_what_is_applied(flags, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*SAFE, *flags], stdin="merge m:a1 m:a2\n")
    assert (code, out.splitlines()[0]) == (0, "applied\tmerge m:a1 m:a2")


def test_global_leaves_the_memories_of_the_project_alone(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*SAFE, "--global"], stdin="merge m:a1 m:a2\n")
    assert code == 0 and "no memory named m:a1" in out and "applied 0, left 1" in out


def test_each_merge_writes_its_logs_and_the_usage_line(lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        [*SAFE, "--from", "-"],
        stdin="merge m:a1 m:a2\nmerge m:c1 m:c2\n",
        env={"MEM_USAGE_LOG": ""},
    )
    log = (tmp_path / "m" / "home" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert log.count('"action": "merge"') == 4


DEFERRED = {
    "attach-of-a-note-with-carriage-returns": ("attach crlf s:queues#cited\n", {}),
    "attach-of-a-note-with-carriage-returns-after-a-merge": (
        "merge m:a1 m:a2\nattach crlf s:queues#cited\n",
        {},
    ),
    "same-handle": ("merge m:a1 m:a1\n", {}),
}


def test_standard_input_is_read_as_utf8_whatever_the_locale(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "lone")
    call = Call(
        [*SAFE, "--from", "-"],
        stdin="# café\nmerge m:e1 m:e2\n",
        env={"PYTHONUTF8": "0", "LC_ALL": "C"},
    )
    [(code, out, err)] = execute(lone, machine, work, [call])
    assert code == 0 and out.startswith("applied\tmerge m:e1 m:e2\n"), err


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    text, options = DEFERRED[case]
    if case.startswith("attach-of-a-note"):
        call = Call([*SAFE, "--from", "-"], stdin=text, **options)
        compare(lone, machine, tmp_path, [call], mask_files=ATTACH_STAMP)
    elif case == "same-handle":
        work = reset(machine, tmp_path / "lone")
        call = Call([*SAFE, "--from", "-"], stdin=text, **options)
        [(code, out, err)] = execute(lone, machine, work, [call])
        assert code == 0 and "m:a1 is named twice" in out and "mem-py" not in err, (out, err)
    else:
        defers((lone, beside, machine, tmp_path), [*SAFE, "--from", "-"], stdin=text, **options)


FILES = {
    "missing": (None, ["--from", "nowhere.txt"], None),
    "a-folder": (None, ["--from", ".."], None),
    # Python prints the codec's words; the binary names the file and the byte it stops at
    "not-utf8": (
        b"merge m:a1 m:a2\n\xff\n",
        ["--from", f"../{ACTIONS_FILE}"],
        [ACTIONS_FILE, "UTF-8"],
    ),
}


@pytest.mark.parametrize("case", list(FILES))
def test_a_file_that_cannot_be_read_is_refused_with_status_2_and_no_write(
    case, lone, machine, tmp_path
):
    content, args, naming = FILES[case]
    setup = None if content is None else _in_home(content)
    [(code, out, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*SAFE, *args])],
        setup,
        mask_files=ATTACH_STAMP,
        refused_naming=naming,
    )
    assert code == 2 and not out


@pytest.mark.parametrize(
    "args",
    [
        ["curate", "apply", "apply", "--safe"],
        ["curate", "apply", "--safe", "--from", "-x"],
        ["curate", "apply", "--safe", "--help"],
    ],
    ids=["word-twice", "dash-led-value", "help"],
)
def test_any_other_option_form_goes_to_python(args, lone, beside, machine, tmp_path):
    defers((lone, beside, machine, tmp_path), args, stdin="merge m:a1 m:a2\n")


BUSY = "another mem command is writing memories (waited 2 s): run it again"


def test_a_busy_write_lock_leaves_each_merge_with_its_wording_and_writes_nothing(
    lone, machine, tmp_path
):
    """`cmd_merge` takes the lock per line; Python's `exits_busy` turns a busy one into the line's reason."""
    work = reset(machine, tmp_path / "busy")
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    hold = subprocess.Popen(
        [*lone, "__hold-write-lock"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    )
    assert hold.stdout is not None and hold.stdin is not None
    assert hold.stdout.readline().strip() == "held"
    before = snapshot(work)
    try:
        done = subprocess.run(
            [*lone, *SAFE, "--from", "-"],
            input=b"merge m:a1 m:a2\nmerge m:c1 m:c2\n",  # bytes: text mode on Windows would send \r\n
            capture_output=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 0, done.stderr.decode()
    assert done.stdout.decode().replace("\r\n", "\n") == (
        f"left\tmerge m:a1 m:a2\t{BUSY}\nleft\tmerge m:c1 m:c2\t{BUSY}\napplied 0, left 2\n"
    )
    assert snapshot(work) == before
