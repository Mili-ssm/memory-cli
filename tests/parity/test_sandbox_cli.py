"""The native refusals of a sandboxed session (`MEM_SANDBOX=1`) against Python's, for every command class (a).

Python parses the command line first and then runs `safe_io.sandbox_refusal` (`mem.py` `_dispatch`): a bad option
gives the parse error, not the refusal. The refusal names `new --url`, `--project`, `--all-projects` and every
`file` or `*_file` option outside the working folder and the folders of `MEM_SANDBOX_ROOTS`; `projects link` and
`unlink` refuse with their own line once a data folder exists. The binary must print the same bytes, exit with the
same code and leave the same files and folders. A call it can judge runs on a lone binary (no `mem-py` beside it, so
a hand-over fails); a call whose answer is Python's (a parse error, a store-less `projects link`) runs beside `mem-py`.

Class (b) commands (the sandbox narrows what they read, G2b): the ones whose Python path reaches only the narrowed
locations and the registry write (`SCOPED`: the read commands and the handle-based writes) pass `sandboxed` and answer
natively (`test_sandbox_scope_cli.py` compares what they print and write); `hook` and `session-index` read the
sandbox inside the engine (`ENGINE`). A guard fails when a command of `main.rs` is in no table.
"""

from __future__ import annotations

import os
import re
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING

import memory_cli
import pytest
from parity.usage_parity import assert_same_outcome
from parity.write_cli_world import (
    LAUNCHER,
    Machine,
    environment,
    init_project,
    pinned_env,
    raw,
    remove_tree,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

pytestmark = pytest.mark.slow

RUST_SRC = Path(__file__).parents[2] / "rust" / "mem" / "src"
TOPICS = "cache: {}\nqueue: {parent: cache}\nloose: null\n"
SYNTHESIS = (
    "---\ntitle: Existing\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n"
)
BODY = "A queue grows.\n\nSources: experience 2026-12-01\n"
SANDBOX = {"MEM_SANDBOX": "1"}
WINDOWS = os.name == "nt"
POSIX_ONLY = pytest.mark.skipif(WINDOWS, reason="creating a symlink needs a privilege on Windows")
WINDOWS_ONLY = pytest.mark.skipif(
    not WINDOWS, reason="case and separator variants of a Windows path"
)

# The commands of `COMMANDS` (main.rs) with a native sandbox answer, by the module that runs them. `REFUSING` have a
# refusal trigger (a file option, `--url` or the projects line); the others only have to be unchanged by the sandbox.
REFUSING = {
    "edit::new::run": "sandbox_gate",
    "edit::unify::run": "sandbox_gate",
    "edit::note::run": "sandbox_gate",
    "edit::synthesis::run": "sandbox_gate",
    "edit::integrate::run": "sandbox_gate",
    "edit::project_synthesis::run": "sandbox_gate",
    "edit::import::run": "sandbox_gate",
    "edit::fetch_sources::run": "sandbox_gate",
    "projects_link::run": "projects_refusal",
    "projects_unlink::run": "projects_refusal",
}
UNCHANGED = {
    "edit::rename::run": ("rename", "note", "new-note"),
    "edit::split::run": ("synthesis", "split", "--status"),
    "find::run": ("find", "x"),
    "index::run": ("index",),
    "check::run": ("check",),
    "history_commit::run": ("history", "commit"),
    "history_merge_file::run": ("history", "merge-file", "base", "ours", "theirs"),
    "init::run": ("init",),
    "terms::run": ("terms", "list"),
    "compact_log::run": ("compact-log",),
    "install_command::run": ("install-command",),
    "protocol::run": ("protocol",),
    "report::run": ("diagnostics",),
    "passages::run": ("passages", "x", "y"),
    "related::run": ("related", "x"),
    "review::run": ("review",),
    "search_eval::run": ("search-eval",),
    "topics::run": ("topics",),
}
# class (b): the sandbox reaches the command below its own refusal gate. `ENGINE_REACH` names where, and a guard checks
# it in the command's source tree (`test_sandbox_scope_cli.py` compares what these print and write over a store with
# links, parents and children): `hook` has one handler reading the sandbox itself (`session_start_sync`: a sandboxed
# session starts no sync), the other events differ only through the scope resolution of `mem-core`'s session start;
# `session-index` calls that session start directly; `signal` reads its folders in `mem_core::session::signal`.
ENGINE = {
    "hook::run": ("hook", "offload-policy"),
    "session_index::run": ("session-index",),
    "signal::run": ("signal",),
}
ENGINE_REACH = {
    "hook::run": r"sandbox::active\(",
    "session_index::run": r"mem_core::session::\{[^}]*session_start",
    "signal::run": r"mem_core::session::signal::",
}
# class (b), read-only: the sandbox narrows the read scope (no links, parents or children), which the resolution takes
# as `sandboxed`
SCOPED = {
    "memories::run": ("memories",),
    "rules::run": ("rules",),
    "show::run": ("show", "x"),
    "lifetimes::run": ("lifetimes",),
    "search::run": ("search", "x"),
    "stats::run": ("stats",),
    "projects::run": ("projects", "list"),
}
# class (b), writing handle commands: the same, and no registry write in a sandbox
SCOPED |= {
    "confirm::run": ("confirm", "x"),
    "mark::run": ("forget", "x"),
    "moves::run": ("move", "x"),
    "promote::run": ("promote", "--no", "x"),
    "pairs::run": ("merge", "a", "b"),
    "triage::run": ("triage", "hold", "x"),
    "memory::edit::run": ("memory", "edit", "x"),
    "curate::run": ("curate",),
    "remember::run": ("remember", "a note"),
    "settle::run": ("settle", "log"),
}


def text_mode(text: bytes) -> bytes:
    """What Python's text-mode standard error writes for `text`: CRLF for each newline on Windows."""
    return text.replace(b"\n", os.linesep.encode())


def knowledge(*more: str) -> list[str]:
    return [
        *("new", "knowledge", "--slug", "queues-need-limits"),
        *("--claim", "A queue without a limit grows until the host fails"),
        *("--topics", "queue", "--confidence", "medium", "--level", "basic"),
        *("--origin", "experience", *more),
    ]


def literature(*more: str) -> list[str]:
    return [
        *("new", "literature", "--title", "A paper on caches", "--author", "Ada Lovelace"),
        *("--year", "2021", "--slug", "cache-paper", "--topics", "cache", "--kind", "paper"),
        *("--level", "basic", *more),
    ]


def synthesis_new(*more: str) -> list[str]:
    return ["synthesis", "new", "--title", "Cache design", "--topics", "cache", *more]


# one argv per command that takes a file; `{}` is the path under test
FILE_COMMANDS: dict[str, Callable[[str], list[str]]] = {
    "new": lambda path: knowledge("--body-file", path),
    "synthesis-new": lambda path: synthesis_new("--slug", "cache-design", "--summary-file", path),
    "synthesis-add": lambda path: [
        *("synthesis", "add", "s:queues", "--section", "Hot path", "--body-file", path)
    ],
    "synthesis-append": lambda path: [
        "synthesis",
        "append",
        "s:queues#basics",
        "--body-file",
        path,
    ],
    "synthesis-integrate": lambda path: ["synthesis", "integrate", path],
    "unify": lambda path: ["unify", "queues", "caches", "--body-file", path],
    "project-synthesis": lambda path: [
        *("project-synthesis", "add", "plans", "The plan", "--paths", "src/a.py"),
        *("--body-file", path),
    ],
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    (store / "templates").mkdir(parents=True)
    source = Path(memory_cli.__file__).parent / "templates"
    for name in ("literature", "knowledge", "research"):
        (store / "templates" / f"{name}.md").write_bytes((source / f"{name}.md").read_bytes())
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for folder in ("syntheses", "knowledge", "literature", "research"):
        (store / folder).mkdir()
    (store / "syntheses" / "queues.md").write_text(SYNTHESIS, encoding="utf-8", newline="\n")
    machine.data.mkdir()
    home = machine.root / "home"
    for folder in ("proj", "elsewhere", "elsewhere2", "elsewhere/sub"):
        (home / folder).mkdir(exist_ok=True)
        (home / folder / "body.md").write_text(BODY, encoding="utf-8", newline="\n")
    (home / "proj" / "src").mkdir()  # the path `project-synthesis add` points at
    (home / "proj" / "src" / "a.py").write_text("x = 1\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("sandbox-cli"))


@pytest.fixture(scope="module")
def native(lone) -> tuple[list[str], list[str]]:
    """Python and the lone binary: a call the binary hands over fails."""
    return ([str(LAUNCHER)], lone)


@pytest.fixture(scope="module")
def handed(beside) -> tuple[list[str], list[str]]:
    """Python and the binary with `mem-py` beside it, for the calls whose answer is Python's."""
    return ([str(LAUNCHER)], beside)


def without_data(work: Path) -> None:
    remove_tree(work / "home" / "data")


def linked(work: Path) -> None:
    """Symlinks of the project: one that leaves it, one that stays, one folder that leads out."""
    project = work / "home" / "proj"
    (project / "escape.md").symlink_to(Path("..") / "elsewhere" / "body.md")
    (project / "stay.md").symlink_to("body.md")
    (project / "outdir").symlink_to(Path("..") / "elsewhere", target_is_directory=True)


def same(  # ruff: ignore[too-many-arguments] - the call under test
    pair: tuple[list[str], list[str]],
    machine: Machine,
    tmp_path: Path,
    args: Sequence[str],
    env: dict[str, str] | None = None,
    *,
    setup: Callable[[Path], None] | None = None,
    stdin: bytes | None = None,
    spell_path: Callable[[str], str] | None = None,
    spell_roots: Callable[[str], str] | None = None,
) -> tuple[int, bytes, bytes]:
    """Python and the binary end alike, byte for byte, and leave the same files and folders; Python's result.

    `spell_path` rewrites each argument that names the working copy and `spell_roots` the root list, after the
    machine's folder became the copy's: a spelling applied before that would no longer name the copy.
    """
    results = []
    argv: list[str] = []
    for command in pair:
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        before = snapshot(work)
        argv = [word.replace(str(machine.root), str(work)) for word in args]
        if spell_path is not None:
            argv = [spell_path(word) if word.startswith(str(work)) else word for word in argv]
        session = environment(machine, work, env or {})
        if spell_roots is not None:
            session["MEM_SANDBOX_ROOTS"] = spell_roots(session["MEM_SANDBOX_ROOTS"])
        done = subprocess.run(
            [*command, *argv],
            input=stdin,
            stdin=subprocess.DEVNULL if stdin is None else None,
            capture_output=True,
            env=session,
            cwd=work / "home" / "proj",
            check=False,
            timeout=120,
        )
        mask = str(work).encode()
        results.append((
            (
                done.returncode,
                done.stdout.replace(mask, b"WORK"),
                done.stderr.replace(mask, b"WORK"),
            ),
            snapshot(work),
            raw(work),
            before,
        ))
    (expected, py_files, py_raw, before), (actual, rs_files, rs_raw, _) = results
    assert_same_outcome(argv, actual, expected)
    assert rs_files == py_files
    assert rs_raw == py_raw
    if expected[0] == 2:
        assert py_files == before  # a refusal writes nothing
    return expected


def roots_of(machine: Machine, *names: str) -> dict[str, str]:
    home = machine.root / "home"
    return {**SANDBOX, "MEM_SANDBOX_ROOTS": os.pathsep.join(str(home / n) for n in names)}


def outside(machine: Machine, name: str = "elsewhere/body.md") -> str:
    return str(machine.root / "home" / name)


OPTION_OF = {
    "new": "body-file",
    "synthesis-new": "summary-file",
    "synthesis-add": "body-file",
    "synthesis-append": "body-file",
    "synthesis-integrate": "file",
    "unify": "body-file",
    "project-synthesis": "body-file",
}
COMMAND = pytest.mark.parametrize("name", FILE_COMMANDS)


# --- a file option: inside the working folder, outside it, under a root -----------------------------------------------


@COMMAND
@pytest.mark.parametrize(
    "path", ["body.md", "./body.md", "../proj/body.md", "../proj/../proj/./body.md"]
)
def test_a_file_inside_the_working_folder_is_allowed(tmp_path, native, machine, name, path):
    done = same(native, machine, tmp_path, FILE_COMMANDS[name](path), SANDBOX)
    assert b"outside the folders" not in done[2]


@COMMAND
def test_an_absolute_path_inside_the_working_folder_is_allowed(tmp_path, native, machine, name):
    path = outside(machine, "proj/body.md")
    done = same(native, machine, tmp_path, FILE_COMMANDS[name](path), SANDBOX)
    assert b"outside the folders" not in done[2]


@pytest.mark.parametrize("name", [name for name in FILE_COMMANDS if name != "synthesis-integrate"])
def test_standard_input_is_always_allowed(tmp_path, native, machine, name):
    """`synthesis integrate` reads a rows file, never standard input, so it is not a case here."""
    done = same(native, machine, tmp_path, FILE_COMMANDS[name]("-"), SANDBOX, stdin=BODY.encode())
    assert b"outside the folders" not in done[2]


OUTSIDE = [
    "../elsewhere/body.md",
    "../elsewhere/nowhere.md",
    "../proj/../elsewhere/body.md",
    "../proj/../../home/../home/elsewhere/body.md",
    "{abs}",
    "{abs}/../body.md",
    "{abs2}",
]


def spelled(machine: Machine, path: str) -> str:
    return (
        path
        .replace("{abs}", outside(machine))
        .replace("{abs2}", outside(machine, "elsewhere2/body.md"))
        .replace("{abs}/../body.md", outside(machine))
    )


@COMMAND
@pytest.mark.parametrize("path", OUTSIDE)
def test_a_file_outside_every_root_is_refused_with_pythons_words(
    tmp_path, native, machine, name, path
):
    given = spelled(machine, path)
    code, out, err = same(native, machine, tmp_path, FILE_COMMANDS[name](given), SANDBOX)
    assert (code, out) == (2, b"")
    expected = f"mem: --{OPTION_OF[name]} is outside the folders this session may read: "
    assert err.decode().startswith(expected.replace(str(machine.root), "WORK"))


@COMMAND
@pytest.mark.parametrize("path", ["../elsewhere/body.md", "{abs}", "../elsewhere/sub/body.md"])
def test_a_file_under_a_root_of_the_session_is_allowed(tmp_path, native, machine, name, path):
    done = same(
        native,
        machine,
        tmp_path,
        FILE_COMMANDS[name](spelled(machine, path)),
        roots_of(machine, "elsewhere"),
    )
    assert b"outside the folders" not in done[2]


@COMMAND
@pytest.mark.parametrize(
    "names",
    [
        ("nowhere", "elsewhere"),
        ("elsewhere", "nowhere"),
        ("elsewhere", "elsewhere2"),
        ("", "elsewhere"),
        ("elsewhere/", "elsewhere/../elsewhere2"),
    ],
    ids=str,
)
@pytest.mark.parametrize("path", ["{abs}", "{abs2}"])
def test_two_roots_joined_with_the_platform_separator(  # ruff: ignore[too-many-arguments, too-many-positional-arguments] - one fixture each
    tmp_path, native, machine, name, names, path
):
    env = roots_of(machine, *names)
    same(native, machine, tmp_path, FILE_COMMANDS[name](spelled(machine, path)), env)


@COMMAND
@pytest.mark.parametrize("root", ["../elsewhere", "../elsewhere/", "../elsewhere/sub/.."])
def test_a_relative_root_is_read_from_the_working_folder(tmp_path, native, machine, name, root):
    env = {**SANDBOX, "MEM_SANDBOX_ROOTS": root}
    same(native, machine, tmp_path, FILE_COMMANDS[name]("../elsewhere/body.md"), env)


@COMMAND
def test_a_root_is_a_folder_not_a_name_prefix(tmp_path, native, machine, name):
    code, _, err = same(
        native,
        machine,
        tmp_path,
        FILE_COMMANDS[name](outside(machine, "elsewhere2/body.md")),
        roots_of(machine, "elsewhere"),
    )
    assert code == 2
    assert b"outside the folders this session may read" in err


@COMMAND
@pytest.mark.parametrize("flag", ["0", "", "true", "yes", " 1"])
def test_only_the_value_1_sandboxes(tmp_path, native, machine, name, flag):
    args = FILE_COMMANDS[name](outside(machine))
    same(native, machine, tmp_path, args, {"MEM_SANDBOX": flag})


@COMMAND
def test_a_session_that_is_not_sandboxed_reads_any_file(tmp_path, native, machine, name):
    same(native, machine, tmp_path, FILE_COMMANDS[name](outside(machine)), {})


@POSIX_ONLY
@COMMAND
@pytest.mark.parametrize("path", ["escape.md", "outdir/body.md", "stay.md", "./outdir/../body.md"])
def test_a_symlink_is_resolved_before_the_folders_are_compared(
    tmp_path, native, machine, name, path
):
    same(native, machine, tmp_path, FILE_COMMANDS[name](path), SANDBOX, setup=linked)


@POSIX_ONLY
@COMMAND
@pytest.mark.parametrize("path", ["escape.md", "outdir/body.md"])
def test_a_symlink_that_leaves_the_folder_is_refused_unless_its_target_is_a_root(
    tmp_path, native, machine, name, path
):
    refused = same(native, machine, tmp_path, FILE_COMMANDS[name](path), SANDBOX, setup=linked)
    assert refused[0] == 2
    allowed = same(
        native,
        machine,
        tmp_path / "root",
        FILE_COMMANDS[name](path),
        roots_of(machine, "elsewhere"),
        setup=linked,
    )
    assert b"outside the folders" not in allowed[2]
    # a root that holds the target leaves the file to the command: the same exit as the target's own path gives
    direct = same(
        native,
        machine,
        tmp_path / "direct",
        FILE_COMMANDS[name](outside(machine)),
        roots_of(machine, "elsewhere"),
    )
    assert allowed == direct


# Another case, the other separator, doubled separators: Python judges them (on Windows as `PureWindowsPath` does)
WINDOWS_SPELLINGS = {
    "upper-path": lambda path: path.upper(),
    "lower-path": lambda path: path.lower(),
    "slashes": lambda path: path.replace("\\", "/"),
    "doubled-separators": lambda path: path.replace("\\", "\\\\"),
}


@COMMAND
@pytest.mark.parametrize("spelling", WINDOWS_SPELLINGS)
def test_a_root_and_a_path_spelled_differently(tmp_path, native, machine, name, spelling):
    """Python decides what another case or separator means on this platform; the binary says the same."""
    same(
        native,
        machine,
        tmp_path,
        FILE_COMMANDS[name](outside(machine)),
        roots_of(machine, "elsewhere"),
        spell_path=WINDOWS_SPELLINGS[spelling],
    )


@COMMAND
@pytest.mark.parametrize("spelling", WINDOWS_SPELLINGS)
def test_a_root_listed_in_another_spelling_is_judged_as_python_does(
    tmp_path, native, machine, name, spelling
):
    same(
        native,
        machine,
        tmp_path,
        FILE_COMMANDS[name](outside(machine)),
        roots_of(machine, "elsewhere"),
        spell_roots=WINDOWS_SPELLINGS[spelling],
    )


@WINDOWS_ONLY
@COMMAND
def test_two_roots_joined_with_a_semicolon_hold_a_path_under_the_second(
    tmp_path, native, machine, name
):
    env = roots_of(machine, "nowhere", "elsewhere")
    assert ";" in env["MEM_SANDBOX_ROOTS"]
    _, _, err = same(native, machine, tmp_path, FILE_COMMANDS[name](outside(machine)), env)
    assert b"outside the folders" not in err


# --- `new --url`, `--project`, `--all-projects` -----------------------------------------------------------------------


def test_new_with_a_url_is_off(tmp_path, native, machine):
    code, out, err = same(
        native, machine, tmp_path, literature("--url", "https://example.org/a"), SANDBOX
    )
    assert (code, out, err) == (2, b"", text_mode(b"mem: --url is off in this session\n"))


def test_the_url_is_refused_before_a_file_outside(tmp_path, native, machine):
    args = literature("--url", "https://example.org/a", "--body-file", outside(machine))
    code, _, err = same(native, machine, tmp_path, args, SANDBOX)
    assert (code, err) == (2, text_mode(b"mem: --url is off in this session\n"))


def test_a_note_without_a_url_is_not_a_url_refusal(tmp_path, native, machine):
    code, _, err = same(native, machine, tmp_path, knowledge(), SANDBOX)
    assert code == 0
    assert b"is off in this session" not in err


def test_a_url_is_free_in_a_session_that_is_not_sandboxed(tmp_path, native, machine):
    code, _, _ = same(native, machine, tmp_path, literature("--url", "https://example.org/a"))
    assert code == 0


@pytest.mark.parametrize("flag", ["--project", "--all-projects"])
@pytest.mark.parametrize("name", [*FILE_COMMANDS, *UNCHANGED])
def test_a_project_scope_is_a_parse_error_where_the_command_has_none(
    tmp_path, handed, machine, name, flag
):
    """No class (a) command takes `--project` or `--all-projects`: Python's parser answers, sandbox or not."""
    base = FILE_COMMANDS[name]("body.md") if name in FILE_COMMANDS else list(UNCHANGED[name])
    args = [*base, flag] if flag == "--all-projects" else [*base, flag, "other"]
    code, out, err = same(handed, machine, tmp_path, args, SANDBOX)
    assert (code, out) == (2, b"")
    assert b"is off in this session" not in err


@pytest.mark.parametrize(
    "args",
    [
        ["search", "x", "--project", "p"],
        ["search", "x", "--all-projects"],
        ["show", "x", "--project", "p"],
    ],
    ids=" ".join,
)
def test_the_commands_that_take_a_project_scope_refuse_through_python(
    tmp_path, handed, machine, args
):
    code, out, err = same(handed, machine, tmp_path, args, SANDBOX)
    assert (code, out) == (2, b"")
    assert err.startswith(b"mem: --") and err.endswith(text_mode(b" is off in this session\n"))


# --- projects link and unlink -------------------------------------------------------------------------------------------

PROJECTS_LINE = text_mode(
    b"mem: MEM_SANDBOX=1: a sandboxed session neither links nor unlinks a project.\n"
)


@pytest.mark.parametrize("verb", ["link", "unlink"])
@pytest.mark.parametrize("named", [False, True], ids=["bare", "option"])
def test_projects_link_and_unlink_refuse_when_a_data_folder_exists(
    tmp_path, native, machine, verb, named
):
    option = {"link": ["--name", "acme-app"], "unlink": ["--drop", "acme-app"]}[verb]
    args = ["projects", verb, *(option if named else [])]
    code, out, err = same(native, machine, tmp_path, args, SANDBOX)
    assert (code, out, err) == (2, b"", PROJECTS_LINE)


@pytest.mark.parametrize("verb", ["link", "unlink"])
def test_projects_link_and_unlink_without_a_data_folder_are_pythons(
    tmp_path, handed, machine, verb
):
    """Whatever Python says (`unlink` refuses at once, `link` names the missing folder), the binary hands it over."""
    same(handed, machine, tmp_path, ["projects", verb], SANDBOX, setup=without_data)


@pytest.mark.parametrize("verb", ["link", "unlink"])
def test_projects_link_and_unlink_are_free_in_a_session_that_is_not_sandboxed(
    tmp_path, handed, machine, verb
):
    _, _, err = same(handed, machine, tmp_path, ["projects", verb], {})
    assert err != PROJECTS_LINE


@pytest.mark.parametrize("verb", ["link", "unlink"])
def test_projects_link_and_unlink_refuse_whatever_the_root_list_says(
    tmp_path, native, machine, verb
):
    code, _, err = same(
        native,
        machine,
        tmp_path,
        ["projects", verb],
        roots_of(machine, "elsewhere", "proj"),
    )
    assert (code, err) == (2, PROJECTS_LINE)


# --- Python parses first --------------------------------------------------------------------------------------------------

PARSE_FIRST = {
    "unknown option and an outside file": lambda machine: [
        *knowledge("--body-file", outside(machine)),
        "--bogus",
    ],
    "unknown option and a url": lambda machine: [
        *literature("--url", "https://e.org/a"),
        "--bogus",
    ],
    "missing field and an outside file": lambda machine: [
        *("new", "knowledge", "--body-file", outside(machine)),
    ],
    "missing field and a url": lambda machine: ["new", "literature", "--url", "https://e.org/a"],
    "bad choice and an outside file": lambda machine: [
        *knowledge("--body-file", outside(machine)),
        *("--confidence", "enormous"),
    ],
    "synthesis new without a title": lambda machine: [
        *("synthesis", "new", "--summary-file", outside(machine)),
    ],
    "synthesis add without a section": lambda machine: [
        *("synthesis", "add", "s:queues", "--body-file", outside(machine)),
    ],
    "synthesis append with a bogus option": lambda machine: [
        *("synthesis", "append", "s:queues", "--body-file", outside(machine), "--bogus"),
    ],
    "synthesis integrate with a bogus option": lambda machine: [
        *("synthesis", "integrate", outside(machine), "--bogus"),
    ],
    "projects link with a bogus option": lambda machine: ["projects", "link", "--bogus"],
    "projects unlink with a bogus option": lambda machine: ["projects", "unlink", "--bogus"],
}


@pytest.mark.parametrize("case", PARSE_FIRST)
def test_a_bad_command_line_gives_the_parse_error_not_the_refusal(tmp_path, handed, machine, case):
    code, out, err = same(handed, machine, tmp_path, PARSE_FIRST[case](machine), SANDBOX)
    assert (code, out) == (2, b"")
    assert err.startswith(b"usage: ") or b"usage:" in err
    assert b"is off in this session" not in err
    assert b"outside the folders" not in err


# --- the commands the sandbox does not change -----------------------------------------------------------------------------


def three_records(work: Path) -> None:
    """Equal sides, so the merge has nothing to word."""
    for name in ("base", "ours", "theirs"):
        (work / "home" / "proj" / name).write_text("x\n", encoding="utf-8", newline="\n")


@pytest.mark.parametrize("name", UNCHANGED)
def test_a_command_with_nothing_to_refuse_answers_as_python_does(tmp_path, handed, machine, name):
    setup = three_records if name == "history_merge_file::run" else None
    same(handed, machine, tmp_path, list(UNCHANGED[name]), SANDBOX, setup=setup)


@pytest.mark.parametrize("name", ["hook::run"])
def test_a_command_whose_engine_reads_the_sandbox_answers_as_python_does(
    tmp_path, native, machine, name
):
    """On the lone binary: a call it hands over to Python fails. `session-index` is left out: it reads the counts
    Python cached at a first start, so `test_sandbox_scope_cli.py` warms and then runs it on the lone binary."""
    same(native, machine, tmp_path, list(ENGINE[name]), SANDBOX)


@pytest.mark.parametrize("name", SCOPED)
def test_a_command_that_reads_the_sandbox_scope_answers_as_python_does_here_too(
    tmp_path, handed, machine, name
):
    """The calls are bare: `show x` and `stats` need a note or an installation. `test_sandbox_scope_cli.py` runs each
    of these natively over a store with links, parents and children."""
    same(handed, machine, tmp_path, list(SCOPED[name]), SANDBOX)


# --- guards -----------------------------------------------------------------------------------------------------------------


def commands_of_main() -> list[str]:
    text = (RUST_SRC / "main.rs").read_text(encoding="utf-8")
    listed = re.search(r"const COMMANDS: &\[Command\] = &\[(.*?)\];", text, re.DOTALL)
    assert listed, "the COMMANDS table of main.rs moved"
    return re.findall(r"^\s*([\w:]+),$", listed.group(1), re.MULTILINE)


def source_of(command: str) -> str:
    stem = command.split("::")[-2]
    found = [
        path
        for path in RUST_SRC.rglob(f"{stem}.rs")
        if path.parent.parent == RUST_SRC and path.parent.name != "driver"
    ]
    assert len(found) == 1, (command, found)
    return found[0].read_text(encoding="utf-8")


def source_with_submodules(command: str) -> str:
    """The module of `command` and the folder of the same name beside it (`foo.rs`, `foo/*.rs`)."""
    stem = command.split("::")[-2]
    folders = [
        path
        for path in RUST_SRC.rglob(stem)
        if path.is_dir() and path.parent.parent == RUST_SRC and path.parent.name != "driver"
    ]
    parts = [source_of(command)]
    parts += [
        file.read_text(encoding="utf-8")
        for folder in folders
        for file in sorted(folder.rglob("*.rs"))
        if file.name != "tests.rs"
    ]
    return "\n".join(parts)


def test_every_command_of_main_is_in_one_class_of_this_module():
    names = commands_of_main()
    classes = [REFUSING, UNCHANGED, SCOPED, ENGINE]
    assert sorted(names) == sorted(name for table in classes for name in table)
    assert len(names) == len(set(names))


def test_each_class_names_what_its_source_does_about_the_sandbox():
    """A refusing command calls its gate, a scoped one passes `sandboxed: sandbox::active(..)`, an unchanged one or one
    whose engine reads the sandbox none of them (the sandbox reaches it through `ENGINE_REACH`)."""
    for command in commands_of_main():
        text = source_of(command)
        if command in REFUSING:
            assert f"cli::{REFUSING[command]}(" in text, command
        elif command in SCOPED:
            assert re.search(r"sandboxed:\s*sandbox::active\(", source_with_submodules(command)), (
                command
            )
            assert "defers_for_sandbox(" not in text, command
        elif command in ENGINE:
            assert re.search(ENGINE_REACH[command], source_with_submodules(command)), command
            assert "defers_for_sandbox(" not in text, command
            assert "sandbox_gate(" not in text, command
        else:  # unchanged
            assert "defers_for_sandbox(" not in text and "sandbox::active(" not in text, command
            assert "sandbox_gate(" not in text, command


def test_a_note_edit_body_file_outside_the_session_is_refused_before_the_note_is_looked_up(
    tmp_path, native, machine
):
    """`note edit` is not in the file-option table: its refusal of a missing note writes the forbidden-terms list (as
    Python does), which that table's "a refusal writes nothing" check would read as a write."""
    args = ["note", "edit", "queues", "--section", "Body", "--body-file", outside(machine)]
    code, out, err = same(native, machine, tmp_path, args, SANDBOX)
    assert (code, out) == (2, b"")
    assert b"--body-file is outside the folders this session may read" in err
