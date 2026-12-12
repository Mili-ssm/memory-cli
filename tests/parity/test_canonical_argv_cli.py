"""An abbreviated long option or an `--opt=value` form is read by the native commands, as Python reads it.

The binary rewrites such a line to its canonical spelling (`cli::canonical`) before a native command sees it. Every
case runs the same line through Python and through a lone binary (no `mem-py` beside it), so a hand-over fails, and
compares exit code, output and the files written.
"""

from __future__ import annotations

import datetime
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import TODAY, Call, Machine, compare, init_project, pinned_env

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

CREATED = (TODAY - datetime.timedelta(days=20)).isoformat()
LESSON = f"---\nkind: lesson\nclaim: A live lesson\ncreated: {CREATED}\nobserved: 2\nstatus: active\n---\nBody line.\n"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.project.joinpath(".memory").mkdir()
    (machine.project / ".memory" / "live-lesson.md").write_text(LESSON, encoding="utf-8")
    machine.store.mkdir()
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("canonical-argv-cli"))


CASES = {
    "remember-abbreviated": ["remember", "--kin", "lesson", "--clai", "Abbreviated claim"],
    "remember-equals": ["remember", "--kind=lesson", "--claim=Equals claim"],
    "remember-both": ["remember", "--kind=lesson", "--cla=Mixed claim", "--sour", "a.b/c"],
    "forget-abbreviated": ["forget", "live-lesson", "--becau", "Because it was wrong"],
    "forget-equals": ["forget", "live-lesson", "--because=Because it was wrong"],
    "refute-equals": ["refute", "live-lesson", "--because=Refuted here"],
    "confirm-abbreviated": ["confirm", "live-lesson", "--not", "a note", "--sour", "a.b/c"],
    "confirm-equals": ["confirm", "live-lesson", "--note=a note", "--source=a.b/c"],
    "root-abbreviated": ["--ro", "{root}", "confirm", "live-lesson"],
}


@pytest.mark.parametrize("case", CASES)
def test_the_native_command_reads_the_spelling_as_python_does(case, lone, machine, tmp_path):
    args = [word.replace("{root}", str(machine.store)) for word in CASES[case]]
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0, (out, err)


@pytest.mark.parametrize(
    "args",
    [
        ["forget", "live-lesson", "--becaus"],
        ["confirm", "live-lesson", "--global=x"],
        ["remember", "--kind", "lesson", "--claim", "x", "--s", "y"],
    ],
    ids=["missing-value", "flag-with-value", "ambiguous"],
)
def test_a_line_argparse_refuses_is_refused_in_the_words_of_python(args, machine, tmp_path, beside):
    [(code, _, _)] = compare(beside, machine, tmp_path, [Call(args)])
    assert code == 2
