"""The native preflight (`protocol.preflight`) against Python's `protocol.require`, for every native command.

Python runs `today.pin_from_env` and then `protocol.require` before it reads the command line, so a clock pin that is
not a day (exit 2) wins over a `MEM_REQUIRE_PROTOCOL` that is refused (exit 78), whatever the command. The lone
binary (no `mem-py` beside it, so a hand-over fails) must print the same bytes and leave the world as Python does.
A refusal writes nothing: the files and folders are the same before and after. The argv of each command is the one
of `COMMANDS` in `rust/mem/src/main.rs` (a guard fails when a command is added there without a row here), and
`mem-settle` has the same preflight.

Spellings that `int()` or `date.fromisoformat` read but the binary cannot judge exactly are left to Python: the
binary is run beside `mem-py` for them and must still equal Python; so is a call that the preflight lets run (a
command runs in a world without a store, and the binary may hand it over).
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import pytest
from memory_cli.core import resources
from parity.write_cli_world import LAUNCHER
from support import process_mode
from support.isolation import child_basics

if TYPE_CHECKING:
    from collections.abc import Mapping

pytestmark = pytest.mark.slow

MAIN = Path(__file__).parents[2] / "rust" / "mem" / "src" / "main.rs"
ARGV = {
    "hook::run": ("hook", "offload-policy"),
    "confirm::run": ("confirm", "x"),
    "curate::run": ("curate",),
    "memories::run": ("memories",),
    "rules::run": ("rules",),
    "remember::run": ("remember", "--kind", "lesson", "--claim", "a note"),
    "mark::run": ("forget", "x"),
    "moves::run": ("move", "m:x", "--to", "parent"),
    "promote::run": ("promote", "--no", "m:x"),
    "pairs::run": ("merge", "a", "b"),
    "settle::run": ("settle", "log"),
    "triage::run": ("triage", "hold", "x"),
    "memory::edit::run": ("memory", "edit", "m:x", "--claim", "a claim"),
    "edit::new::run": (
        "new",
        "research",
        "--slug",
        "a-note",
        "--title",
        "a title",
        "--question",
        "why",
        "--topics",
        "t",
    ),
    "edit::synthesis::run": (
        "synthesis",
        "new",
        "--title",
        "a title",
        "--topics",
        "t",
        "--slug",
        "a-note",
    ),
    "edit::project_synthesis::run": (
        "project-synthesis",
        "add",
        "plans",
        "a heading",
        "--paths",
        "a",
        "--body-file",
        "body.md",
    ),
    "edit::split::run": ("synthesis", "split", "--status"),
    "edit::integrate::run": ("synthesis", "integrate", "--candidates"),
    "show::run": ("show", "x"),
    "find::run": ("find",),
    "index::run": ("index",),
    "check::run": ("check",),
    "history_commit::run": ("history", "commit"),
    "history_merge_file::run": ("history", "merge-file", "base", "ours", "theirs"),
    "init::run": ("init",),
    "lifetimes::run": ("lifetimes",),
    "projects::run": ("projects", "list"),
    "projects_link::run": ("projects", "link"),
    "projects_unlink::run": ("projects", "unlink"),
    "terms::run": ("terms", "list"),
    "search::run": ("search", "x"),
    "session_index::run": ("session-index",),
    "compact_log::run": ("compact-log",),
    "signal::run": ("signal",),
    "install_command::run": ("install-command",),
    "protocol::run": ("protocol",),
    "report::run": ("diagnostics",),
    "edit::rename::run": ("rename", "note", "new-note"),
    "edit::unify::run": ("unify", "keep", "other", "--body-file", "body.md"),
    "edit::note::run": ("note", "dispute", "n", "--clear"),
    "edit::import::run": ("import", "src"),
    "edit::fetch_sources::run": ("fetch-sources",),
    "passages::run": ("passages", "x", "y"),
    "related::run": ("related", "x"),
    "review::run": ("review",),
    "search_eval::run": ("search-eval",),
    "stats::run": ("stats",),
    "topics::run": ("topics",),
}
# argv forms that name no command: the preflight still runs before the command line is parsed
EXTRA_ARGV = {"help": ("--help",), "version": ("--version",), "empty": ()}
# commands that share one entry of COMMANDS with the one ARGV names (`pairs::run`)
SHARED_ARGV = {"distinct": ("distinct", "a", "b"), "supersede": ("supersede", "a", "b")}
HOOK_PAYLOAD = b'{"session_id": "s", "hook_event_name": "SessionStart"}'
BAD_PINS = [
    "tomorrow",
    "2026-13-01",
    "2026-02-30",
    "it's",
    'say "hi"',
    'it\'s "both"',
    "caf\u00e9-\u00fc\u00f1",
    "\u200b\x07tab\there",
    " 2026-12-07",
    "2026-12-07 ",
    "0000-01-01",
    "2026/12/07",
]
LOW = ["0", "-1", " -0 ", "00"]
HIGH = ["3", "22", "x", " ", "2_", "1.0", "0x2", "_2", "99999999999999999999", "+ 2", "2 2"]
ACCEPTED = ["1", "2", " 2", "+2", "02", "0_2", "2 \t", "\u00a02"]
# read by Python, not judged by the binary: it hands the call over
LEFT_TO_PYTHON_PINS = ["20261207", "2026-W50-1", "2026W501"]
LEFT_TO_PYTHON_PROTOCOLS = ["\u0662", "\u0661_\u0661", "1" * 4001, "2\u00a02"]
GOOD_PIN = "2026-12-07"


class Run(NamedTuple):
    code: int
    out: bytes
    err: bytes
    before: dict[str, bytes]
    after: dict[str, bytes]


def env_of(root: Path, extra: Mapping[str, str]) -> dict[str, str]:
    return {
        **child_basics(),
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "MEM_DATA": str(root / "data"),
        "PATH": str(root / "bin"),
        "PYTHONUTF8": "1",
        "MEM_PLUGIN_ROOT": str(root / "plugin"),
        **extra,
    }


def snapshot(root: Path) -> dict[str, bytes]:
    """Every file (its bytes) and folder under `root`, the root's own name masked."""
    found: dict[str, bytes] = {}
    for base, folders, files in os.walk(root):
        here = Path(base)
        for name in folders:
            found[(here / name).relative_to(root).as_posix()] = b"<folder>"
        for name in files:
            found[(here / name).relative_to(root).as_posix()] = (
                (here / name).read_bytes().replace(str(root).encode(), b"<root>")
            )
    return found


def run(
    command: list[str],
    root: Path,
    args: tuple[str, ...],
    extra: Mapping[str, str],
    stdin: bytes | None = None,
) -> Run:
    for folder in ("home", "data", "bin", "plugin"):
        (root / folder).mkdir(parents=True)
    before = snapshot(root)
    done = subprocess.run(
        [*command, *args],
        env=env_of(root, extra),
        cwd=root / "home",
        capture_output=True,
        input=stdin,
        stdin=subprocess.DEVNULL if stdin is None else None,
        timeout=120,
        check=False,
    )
    mask = str(root).encode()
    return Run(
        done.returncode,
        done.stdout.replace(mask, b"<root>"),
        done.stderr.replace(mask, b"<root>"),
        before,
        snapshot(root),
    )


def compare(  # ruff: ignore[too-many-arguments] - the call under test
    pair: tuple[list[str], list[str]],
    tmp_path: Path,
    args: tuple[str, ...],
    extra: Mapping[str, str],
    *,
    wrote_nothing: bool,
    stdin: bytes | None = None,
) -> Run:
    """Python and the binary (`pair`) end alike, byte for byte; a refusal also leaves the world as it was."""
    python, rust = pair
    expected = run(python, tmp_path / "python", args, {**extra, "MEM_IMPL": "python"}, stdin)
    actual = run(rust, tmp_path / "rust", args, extra, stdin)
    assert (actual.code, actual.out, actual.err) == (expected.code, expected.out, expected.err)
    assert actual.after == expected.after
    if wrote_nothing:
        assert actual.before == actual.after
    return actual


def bad_pin(value: str) -> dict[str, str]:
    return {"MEM_TEST_CLOCK": "1", "MEM_TODAY": value}


def protocol_of(value: str) -> dict[str, str]:
    return {"MEM_REQUIRE_PROTOCOL": value}


@pytest.fixture(scope="module")
def python() -> list[str]:
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    return [str(LAUNCHER)]


NATIVE = {**ARGV, **{f"pairs::{key}": value for key, value in SHARED_ARGV.items()}}
ROWS = {**NATIVE, **{f"argv::{key}": value for key, value in EXTRA_ARGV.items()}}
# `preflight(&env)` takes only the environment and runs before the command line is parsed (`main.rs` collects argv
# first), so the values
# are one class per route: a read command, a write command, the stdin path and the two argv forms with no command.
# `protocol::tests` in rust/mem/src/protocol.rs holds the full value tables.
REFUSED_NAMES = ["memories::run", "remember::run", "hook::run", "argv::help", "argv::empty"]
REFUSED_ROWS = pytest.mark.parametrize("name", REFUSED_NAMES)
RUNNING_ROWS = pytest.mark.parametrize("name", ["memories::run", "remember::run"])


def test_every_native_command_has_an_argv_here():
    listed = re.search(r"const COMMANDS: &\[Command\] = &\[(.*?)\];", MAIN.read_text(), re.DOTALL)
    assert listed, "the COMMANDS table of main.rs moved"
    names = re.findall(r"^\s*([\w:]+),$", listed.group(1), re.MULTILINE)
    assert set(names) == set(ARGV)
    assert len(names) == len(set(names))


@REFUSED_ROWS
@pytest.mark.parametrize("pin", BAD_PINS)
def test_a_pin_that_is_not_a_day_exits_2_with_pythons_words(tmp_path, python, lone, name, pin):
    done = compare((python, lone), tmp_path, ROWS[name], bad_pin(pin), wrote_nothing=True)
    assert done.code == 2
    assert done.err.startswith(b"memory: MEM_TODAY must be YYYY-MM-DD, got ")


@REFUSED_ROWS
@pytest.mark.parametrize("value", LOW)
def test_a_protocol_below_the_first_exits_78_and_tells_to_update(
    tmp_path, python, lone, name, value
):
    done = compare((python, lone), tmp_path, ROWS[name], protocol_of(value), wrote_nothing=True)
    assert done.code == 78
    assert b"update the plugin or install an older memory-cli" in done.err


@REFUSED_ROWS
@pytest.mark.parametrize("value", HIGH)
def test_a_protocol_above_the_last_exits_78_and_tells_to_upgrade(
    tmp_path, python, lone, name, value
):
    done = compare((python, lone), tmp_path, ROWS[name], protocol_of(value), wrote_nothing=True)
    assert done.code == 78
    assert b"run: uv tool install --upgrade memory-cli" in done.err


@REFUSED_ROWS
@pytest.mark.parametrize("pin", ["tomorrow", "it's"])
@pytest.mark.parametrize("value", ["0", "3", "x"])
def test_a_bad_pin_wins_over_a_refused_protocol(tmp_path, python, lone, name, pin, value):  # ruff: ignore[too-many-arguments, too-many-positional-arguments] - one fixture each
    extra = {**bad_pin(pin), **protocol_of(value)}
    done = compare((python, lone), tmp_path, ROWS[name], extra, wrote_nothing=True)
    assert done.code == 2


@RUNNING_ROWS
@pytest.mark.parametrize("value", ACCEPTED)
def test_an_accepted_protocol_runs_the_command_as_python_does(
    tmp_path, python, beside, name, value
):
    compare((python, beside), tmp_path, NATIVE[name], protocol_of(value), wrote_nothing=False)


@RUNNING_ROWS
def test_a_valid_pin_and_an_empty_protocol_change_nothing(tmp_path, python, beside, name):
    extra = {**bad_pin(GOOD_PIN), **protocol_of("")}
    compare((python, beside), tmp_path, NATIVE[name], extra, wrote_nothing=False)


PYTHON_WORDS_THE_CALL = {
    "show::run",  # without a store, a bare name may find a memory: Python answers (`_memories_need_no_store`)
}
# valid calls that the binary hands to Python in this world, where Python words the refusal: `project-synthesis add`
# a project (`notes/project_synthesis.rs`), and `remember` a project or global folder Python resolves without side
# effects (`memories/remember.rs`, `locate_project`),
# `history merge-file` files that do not exist (Python words the read error after `mem history merge-file:`)
BINARY_HANDS_THE_CALL_OVER = {
    "edit::project_synthesis::run",
    "remember::run",
    "history_merge_file::run",
}
NOT_ANSWERED_ALONE = PYTHON_WORDS_THE_CALL | BINARY_HANDS_THE_CALL_OVER


# on Windows `diagnostics` answers only `--help` natively (`report.rs`), and `init` and `signal` hand every call to
# Python (`init.rs`, `signal.rs`)
WINDOWS_HANDS_OVER = {"report::run", "init::run", "signal::run"}


@pytest.mark.parametrize("name", [name for name in NATIVE if name not in NOT_ANSWERED_ALONE])
def test_a_world_without_a_store_is_answered_by_the_binary_alone(tmp_path, python, lone, name):
    if os.name == "nt" and name in WINDOWS_HANDS_OVER:
        pytest.skip("the binary hands this command to Python on Windows")
    compare((python, lone), tmp_path, NATIVE[name], protocol_of("2"), wrote_nothing=False)


@pytest.mark.parametrize(
    "extra",
    [bad_pin("tomorrow"), bad_pin("it's"), protocol_of("0"), protocol_of("3"), protocol_of("x")],
)
def test_a_refusal_is_the_same_with_a_hook_payload_on_stdin(tmp_path, python, lone, extra):
    """The refusal comes before stdin is read: same bytes, same exit, nothing written, whatever is piped in."""
    argv = ARGV["hook::run"]
    done = compare(
        (python, lone), tmp_path / "piped", argv, extra, wrote_nothing=True, stdin=HOOK_PAYLOAD
    )
    bare = compare((python, lone), tmp_path / "bare", argv, extra, wrote_nothing=True)
    assert (done.code, done.out, done.err) == (bare.code, bare.out, bare.err)


@pytest.mark.parametrize(
    "pin", [{"MEM_TODAY": "tomorrow"}, {"MEM_TEST_CLOCK": "0", "MEM_TODAY": "x"}]
)
def test_a_pin_without_the_gate_is_no_pin(tmp_path, python, beside, pin):
    compare((python, beside), tmp_path, ARGV["protocol::run"], pin, wrote_nothing=False)


@pytest.mark.parametrize(
    "extra",
    [bad_pin(value) for value in LEFT_TO_PYTHON_PINS]
    + [protocol_of(value) for value in LEFT_TO_PYTHON_PROTOCOLS],
)
def test_a_spelling_only_python_judges_is_left_to_it(tmp_path, python, beside, extra):
    compare((python, beside), tmp_path, ARGV["protocol::run"], extra, wrote_nothing=False)


def test_a_command_the_binary_does_not_know_gets_the_same_refusal(tmp_path, python, lone):
    for extra in (bad_pin("tomorrow"), protocol_of("3")):
        compare(
            (python, lone),
            tmp_path / str(len(extra)),
            ("bogus-command",),
            extra,
            wrote_nothing=True,
        )


@pytest.fixture(scope="module")
def settle_binary(tmp_path_factory) -> Path:
    try:
        built = process_mode._build_rust_binaries()["mem-settle"]
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary is not available: {exc}")
    folder = tmp_path_factory.mktemp("preflight-settle")
    return folder / Path(shutil.copy2(built, folder / built.name)).name


SETTLE_CASES = {
    "bad-pin": bad_pin("it's"),
    "low": protocol_of("0"),
    "high": protocol_of("3"),
    "both": {**bad_pin("tomorrow"), **protocol_of("3")},
    "served": protocol_of("2"),
    "spelled": protocol_of(" 0_2"),
    "good-pin": bad_pin(GOOD_PIN),
}


@pytest.mark.parametrize("case", SETTLE_CASES)
@pytest.mark.parametrize("words", [("status",), ("ack",), ("run",)])
def test_mem_settle_refuses_as_python_does(tmp_path, settle_binary, case, words):
    extra = SETTLE_CASES[case]
    args = (*words, "--store", str(tmp_path / "no-store"))
    compare(
        (resources.mem_command("mem-settle"), [str(settle_binary)]),
        tmp_path,
        args,
        extra,
        wrote_nothing=case in {"bad-pin", "low", "high", "both"},
    )
