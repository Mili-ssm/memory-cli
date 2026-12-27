"""Differential test of the native `mem lifetimes` (Task 12 `light-commands` of the Rust port plan).

One machine (a git project, a store, a config folder) is copied per case; each case runs through `mem-py` and the
lone Rust binary (no `mem-py` beside it, so an unexpected hand-over fails), and exit code, stdout, stderr and every
file are compared. The deferral cases show the binary prints and writes nothing before it hands the call over: a
a bad clock pin, a refused protocol, a settings file only Python can word, odd argv forms.
"""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

import pytest
from parity.refusals_w2a import refused_natively
from parity.usage_parity import handed_over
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

BAD = "lifetimes:\n  bogus: 1\n  state: 0\n  lapsed: none\n  finding: 2.5\n"


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("lifetimes"))
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir(parents=True)
    (machine.root / "home" / "config" / "agent-memory").mkdir(parents=True)
    return machine


def put(relative: str, text: str | bytes) -> Callable[[Path], None]:
    """A setup that writes `relative` (under the copy of the machine) exactly as given, newlines untouched."""

    def setup(work: Path) -> None:
        path = work / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


STORE = "home/store/mem-store.yaml"
USER = "home/config/agent-memory/settings.yaml"
PROJECT = "home/proj/.memory/mem-project.yaml"
GOOD = "lifetimes:\n  state: 7\n  pitfall: 5\n  unconfirmed: 12\n"


def without_store(work: Path) -> None:
    (work / "home" / "store").rmdir()


def a_folder_named_like_the_file(work: Path) -> None:
    (work / PROJECT).mkdir(parents=True)


def a_link_named_like_the_file(work: Path) -> None:
    (work / "home" / "proj" / ".memory").mkdir()
    (work / PROJECT).symlink_to(work / "home" / "store")


NATIVE: dict[str, tuple[Callable[[Path], None], str, list[str], dict[str, str]]] = {
    "no-settings": (lambda _w: None, "project", [], {}),
    "no-settings-outside-a-project": (lambda _w: None, "elsewhere", [], {}),
    "store-only": (put(STORE, GOOD), "project", [], {}),
    "user-over-store": (
        together(put(STORE, GOOD), put(USER, "lifetimes:\n  state: 9\n")),
        "project",
        [],
        {},
    ),
    "project-over-all": (
        together(
            put(STORE, GOOD),
            put(USER, "lifetimes:\n  state: 9\n"),
            put(PROJECT, "lifetimes:\n  state: 3\n  decision: none\n"),
        ),
        "project",
        [],
        {},
    ),
    "project-file-outside-a-project": (
        put(PROJECT, "lifetimes:\n  state: 3\n"),
        "elsewhere",
        [],
        {},
    ),
    "none-and-empty-files": (
        together(put(STORE, ""), put(USER, "lifetimes:\n"), put(PROJECT, "# nothing\n")),
        "project",
        [],
        {},
    ),
    "problems-repeat-across-scopes": (together(put(STORE, BAD), put(USER, BAD)), "project", [], {}),
    "problems-in-the-project-file": (put(PROJECT, BAD), "project", [], {}),
    "invalid-yaml": (put(STORE, "lifetimes: {state: 3\n"), "project", [], {}),
    "invalid-yaml-in-the-project": (put(PROJECT, "lifetimes: [\n"), "project", [], {}),
    "scanner-error": (put(USER, "lifetimes:\n  a: b: c\n"), "project", [], {}),
    "keys-that-are-not-text": (
        put(USER, "lifetimes:\n  1: 3\n  null: 2\n  false: 1\n  2.5: 1\n  2026-12-01: 1\n"),
        "project",
        [],
        {},
    ),
    "yaml-error-after-a-first-document": (put(STORE, "a: 1\n---\nb: [\n"), "project", [], {}),
    "a-key-that-is-a-list": (put(USER, "lifetimes:\n  ? [a]\n  : 3\n"), "project", [], {}),
    "lone-carriage-return": (put(USER, b"lifetimes:\r  state: 3\r"), "project", [], {}),
    "crlf-file": (put(USER, b"lifetimes:\r\n  state: 3\r\n"), "project", [], {}),
    "crlf-file-with-problems": (put(STORE, BAD.replace("\n", "\r\n").encode()), "project", [], {}),
    "crlf-invalid-yaml": (put(STORE, b"lifetimes: {state: 3\r\n"), "project", [], {}),
    "document-not-a-mapping": (put(STORE, "- a\n- b\n"), "project", [], {}),
    "lifetimes-not-a-mapping": (put(USER, "lifetimes: 4\n"), "project", [], {}),
    "forget-below-lapsed": (put(STORE, "lifetimes:\n  forget_after: 10\n"), "project", [], {}),
    "forget-none-lapsed": (put(STORE, "lifetimes:\n  forget_after: none\n"), "project", [], {}),
    "too-large": (put(USER, "lifetimes:\n  state: 3\n" + "# x\n" * 2000), "project", [], {}),
    "not-utf-8": (put(STORE, b"lifetimes:\n  state: 3\n# \xff\n"), "project", [], {}),
    "no-store": (together(without_store, put(USER, GOOD)), "project", [], {}),
    "no-store-outside-a-project": (without_store, "elsewhere", [], {}),
    "root-option": (put(STORE, GOOD), "elsewhere", ["--root", "WORK/home/store"], {}),
    "root-abbreviated": (put(STORE, GOOD), "elsewhere", ["--ro", "WORK/home/store"], {}),
    "root-equals-form": (put(STORE, GOOD), "elsewhere", ["--root=WORK/home/store"], {}),
    "root-option-missing-folder": (put(USER, GOOD), "project", ["--root", "WORK/home/absent"], {}),
    "project-from-the-environment": (
        put(PROJECT, GOOD),
        "elsewhere",
        [],
        {"MEM_PROJECT": "WORK/home/proj"},
    ),
    "project-folder-without-git": (
        put("home/elsewhere/.memory/mem-project.yaml", GOOD),
        "elsewhere",
        [],
        {"MEM_PROJECT": "WORK/home/elsewhere"},
    ),
    "a-valid-protocol": (put(STORE, GOOD), "project", [], {"MEM_REQUIRE_PROTOCOL": "2"}),
    "a-pinned-clock": (
        put(STORE, GOOD),
        "project",
        [],
        {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2026-12-06"},
    ),
}
if os.name != "nt":  # Windows opens a folder with another error, and a link needs a privilege
    NATIVE["a-folder-is-not-a-file"] = (a_folder_named_like_the_file, "project", [], {})
    NATIVE["a-link-is-not-a-file"] = (a_link_named_like_the_file, "project", [], {})


def spelled(args: list[str], env: dict[str, str], work: Path) -> list[Call]:
    """The call, with `WORK` in an argument or a value standing for the copy the case runs in."""

    def fix(text: str) -> str:
        return text.replace("WORK", str(work))

    return [Call([fix(a) for a in args], env={k: fix(v) for k, v in env.items()})]


@pytest.mark.parametrize("case", list(NATIVE))
def test_the_lifetimes_are_printed_as_python_prints_them(case, lone, machine, tmp_path):
    setup, where, args, env = NATIVE[case]
    [call] = spelled([*args, "lifetimes"], env, tmp_path / "m")
    call.where = where
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], setup)
    assert (code, err) == (0, "")
    assert out.count("global memories") == 1
    assert ("project memories (" in out) == (where == "project" or "MEM_PROJECT" in env)


def test_the_tables_show_the_layers_and_each_problem_once(lone, machine, tmp_path):
    """The cases above compare with Python; this one pins what the output holds, so they cannot test nothing."""
    setups = together(
        put(STORE, GOOD + "  bogus: 1\n"), put(USER, "lifetimes:\n  state: 9\n"), put(PROJECT, BAD)
    )
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(["lifetimes"])], setups)
    # the exact bytes, backslashes on Windows included, are compared with Python above; here only the content counts
    lines = out.replace("\\", "/").splitlines()
    assert lines[0] == "project memories (WORK/home/proj)"
    project, rest = lines[: lines.index("global memories")], lines[lines.index("global memories") :]
    assert f"state\t9\tWORK/{USER}" in project
    assert f"pitfall\t5\tWORK/{STORE}" in project
    assert "decision\tnone\tbuilt-in" in project
    assert f"state\t9\tWORK/{USER}" in rest
    problems = rest[rest.index("problems") + 1 :]
    assert len(problems) == 5 == len(set(problems))
    assert f"WORK/{STORE}: lifetimes.bogus: unknown key" in problems
    assert f"WORK/{PROJECT}: lifetimes.lapsed: needs a number of days" in problems


@pytest.mark.skipif(os.name == "nt", reason="the environment is text on Windows")
def test_a_variable_that_is_not_text_and_not_needed_is_ignored(lone, machine, tmp_path):
    compare(
        lone, machine, tmp_path, [Call(["lifetimes"], env={"MEM_JUNK": "\udcff"})], put(STORE, GOOD)
    )


# --- what stays with Python -------------------------------------------------------------------------------------

DEFERRED: dict[str, tuple[Callable[[Path], None], list[str], dict[str, str]]] = {
    "abbreviated-command-option": (put(STORE, GOOD), ["lifetimes", "--he"], {}),
    "stray-word": (put(STORE, GOOD), ["lifetimes", "now"], {}),
    "double-dash": (put(STORE, GOOD), ["lifetimes", "--"], {}),
    "help-twice": (put(STORE, GOOD), ["lifetimes", "-h", "-h"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_output(
    case, lone, beside, machine, tmp_path
):
    setup, args, env = DEFERRED[case]
    compare(
        beside, machine, tmp_path / "beside", spelled(args, env, tmp_path / "beside" / "m"), setup
    )
    here = reset(machine, tmp_path / "lone")
    setup(here)
    before = snapshot(here)
    [(code, out, err)] = execute(lone, machine, here, spelled(args, env, here))
    assert snapshot(here) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)
    assert code == 0 or not out


@pytest.mark.skipif(os.name == "nt", reason="Windows takes no argument that is not text")
def test_an_argument_that_is_not_text_is_refused_natively(lone, machine, tmp_path):
    calls = [Call(["lifetimes", "\udcff"])]
    refused_natively(lone, machine, tmp_path, calls, ["cannot be read"], put(STORE, GOOD))


@pytest.mark.skipif(os.name == "nt", reason="Windows cannot remove the folder a process stands in")
def test_a_deleted_working_folder_is_left_to_python(beside, machine, tmp_path):
    """The binary cannot name the working folder, so Python answers (it drops the project scope or refuses): same
    streams, code and files as Python run from the same place."""
    gone = 'rmdir "$PWD" && exec "$@"'
    runs = []
    for name, command in (("py", [str(LAUNCHER)]), ("rs", beside)):
        work = reset(machine, tmp_path / name)
        (work / "home" / "gone").mkdir()
        call = Call(["lifetimes"], where="gone")
        [result] = execute(["sh", "-c", gone, "sh", *command], machine, work, [call])
        runs.append((result, snapshot(work)))
    assert runs[0] == runs[1]
