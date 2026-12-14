"""Every native memory command refuses a record it cannot read in the words of Python (`mem: <path>: <error>`, exit
2), before it takes the lock or writes. One table of commands, one of records: a YAML error, no frontmatter, bytes
that are not UTF-8, a file the process may not read, a global record and an unreadable record in a read-only store.
The native run has no `mem-py` beside it, so a hand-over fails."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from parity.unreadable_record_world import BROKEN, CHMOD_BARS_READS, DENIED, build, deny
from parity.write_cli_world import Call, compare

if TYPE_CHECKING:
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow

BECAUSE = ["--because", "x"]
EDIT = ["--claim", "Fine new claim words here"]
# command -> argv of the call that names `bad` (first) or `bad` after the readable `ok` (second); the pair commands
# of Python take both orders
SINGLE = {
    "confirm": lambda bad: ["confirm", bad],
    "refute": lambda bad: ["refute", bad, *BECAUSE],
    "forget": lambda bad: ["forget", bad, *BECAUSE],
    "triage": lambda bad: ["triage", "accept", bad],
    "memory-edit": lambda bad: ["memory", "edit", bad, *EDIT],
}
PAIRS = ("supersede", "merge", "distinct")


def pair(command: str, first: str, second: str) -> list[str]:
    return [command, first, second]


def calls(is_global: bool) -> dict[str, list[str]]:
    """Every command naming `bad`/`g-bad` as a placeholder, keyed by case id."""
    flag = ["--global"] if is_global else []
    ok = "g-ok" if is_global else "ok"
    cases = {name: build_args("{bad}") for name, build_args in SINGLE.items()}
    cases |= {f"{c}-bad-first": pair(c, "{bad}", ok) for c in PAIRS}
    cases |= {f"{c}-bad-second": pair(c, ok, "{bad}") for c in PAIRS}
    cases["distinct-bad-first"] = ["distinct", "m:{bad}", f"m:{ok}"]  # two bare names may be notes
    cases["distinct-bad-second"] = ["distinct", f"m:{ok}", "m:{bad}"]
    if not is_global:
        cases["move"] = ["move", "{bad}", "--to", "parent"]  # project-only
    if is_global:
        del cases["triage"]  # `triage` has no `--global`
        cases = {
            name: [*args[: _command_words(args)], *flag, *args[_command_words(args) :]]
            for name, args in cases.items()
        }
    return cases


def _command_words(args: list[str]) -> int:
    return 2 if args[:2] in (["memory", "edit"], ["triage", "accept"]) else 1


def argv(template: list[str], bad: str) -> list[str]:
    return [word.replace("{bad}", bad) for word in template]


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("unreadable-record-cli"))


def refused(lone, machine: Machine, tmp_path: Path, args: list[str], **options):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args, env=options.pop("env", {}))], **options
    )
    assert (code, out) == (2, "")
    return err


PROJECT_CASES = calls(is_global=False)
GLOBAL_CASES = calls(is_global=True)


@pytest.mark.parametrize("record", list(BROKEN))
@pytest.mark.parametrize("case", list(PROJECT_CASES))
def test_an_unreadable_record_is_refused_in_the_words_of_python(
    case, record, lone, machine, tmp_path
):
    refused(lone, machine, tmp_path, argv(PROJECT_CASES[case], record))


@pytest.mark.skipif(not CHMOD_BARS_READS, reason="chmod bars no read here")
@pytest.mark.parametrize("case", list(PROJECT_CASES))
def test_a_record_the_process_may_not_read_is_refused_in_the_words_of_python(
    case, lone, machine, tmp_path
):
    refused(lone, machine, tmp_path, argv(PROJECT_CASES[case], DENIED), setup=deny(DENIED))


@pytest.mark.parametrize("record", ["g-yaml-error", "g-not-utf8"])
@pytest.mark.parametrize("case", list(GLOBAL_CASES))
def test_an_unreadable_global_record_is_refused_in_the_words_of_python(
    case, record, lone, machine, tmp_path
):
    refused(lone, machine, tmp_path, argv(GLOBAL_CASES[case], record))


@pytest.mark.parametrize("record", ["g-yaml-error", "g-not-utf8"])
@pytest.mark.parametrize("case", ["triage", "memory-edit"])
def test_an_unreadable_global_record_named_without_the_flag_is_refused_in_the_words_of_python(
    case, record, lone, machine, tmp_path
):
    """A global handle reaches its record without `--global` (`triage` has no such flag)."""
    refused(lone, machine, tmp_path, argv(PROJECT_CASES[case], record))


@pytest.mark.parametrize("case", ["confirm", "forget", "supersede-bad-first", "merge-bad-first"])
def test_an_unreadable_record_in_a_read_only_store_is_refused_before_the_store(
    case, lone, machine, tmp_path
):
    """Python refuses the unreadable record first; a store without `mem-store.yaml` is the read-only one."""

    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    memories = {"MEM_MEMORIES": str(machine.store / "memories")}
    err = refused(
        lone, machine, tmp_path, argv(GLOBAL_CASES[case], "g-yaml-error"), env=memories, setup=setup
    )
    assert "read-only" not in err


def test_an_unreadable_second_record_after_one_in_a_read_only_store_goes_to_python(
    beside, machine, tmp_path
):
    """Python refuses the read-only store of the first record before it reads the second: the port hands that over."""

    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    memories = {"MEM_MEMORIES": str(machine.store / "memories")}
    args = argv(GLOBAL_CASES["merge-bad-second"], "g-yaml-error")
    err = refused(beside, machine, tmp_path, args, env=memories, setup=setup)
    assert "read-only" in err
