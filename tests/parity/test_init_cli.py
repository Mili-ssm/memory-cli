"""Differential test of the native `mem init` against the Python launcher (Task 12g of the Rust port plan).

One machine (a project, a home, no store) is built once; each case resets a copy, runs the command through `mem-py`,
resets again and runs the Rust binary. Compared: exit code, stdout, stderr, and every file and folder of the machine
with its mode and bytes. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral
cases show that the binary writes nothing and hands the call over. Not native: `--root`, any option or second word,
an empty folder, `~user`, no folder to default to, the sandbox, protocol and clock environments.
"""

from __future__ import annotations

import os
import shutil
import stat
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import memory_cli
import pytest
from parity.usage_parity import assert_same_outcomes, handed_over
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
    write_launcher,
)

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = [
    pytest.mark.slow,
    # the installation is made of symlinks and `sh`; Windows is compared in `test_init_portable_cli.py`
    pytest.mark.skipif(os.name == "nt", reason="the installation of these cases is POSIX-only"),
]

TOPICS = "notes: {description: General notes}\n"
TEMPLATES = ("knowledge.md", "literature.md", "research.md", "synthesis.md")


class Install(NamedTuple):
    """A wheel-style installation: `bin/{mem,mem-py,python}` over `lib/python3.99/site-packages/memory_cli`."""

    mem: list[str]
    site: Path
    templates: Path


def build_install(root: Path, binary: Path, *, package: bool, editable: bool = False) -> Install:
    """`mem-py` exits 97, so a call the binary hands over shows as that exit code.

    `python` is `sh` under another name and `mem-py` holds the body: macOS does not chain a script to an interpreter
    that is itself a script (the call would silently run as an empty `sh` script and exit 0).

    `editable`: no package in `site-packages`; a plain `.pth` there names `root/src`, which holds it (hatchling's form)."""
    (root / "bin").mkdir(parents=True)
    python = root / "bin" / "python"
    python.symlink_to("/bin/sh")
    write_launcher(root / "bin" / "mem-py", f"#!{python}\nexit 97\n")
    shutil.copy2(binary, root / "bin" / "mem")
    site = root / "lib" / "python3.99" / "site-packages"
    if package:
        source = os.path.dirname(memory_cli.__file__)
        shutil.copytree(source, site / "memory_cli", ignore=shutil.ignore_patterns("__pycache__"))
    if editable:
        src = root / "src"
        source = os.path.dirname(memory_cli.__file__)
        shutil.copytree(source, src / "memory_cli", ignore=shutil.ignore_patterns("__pycache__"))
        site.mkdir(parents=True)
        (site / "_editable_impl_memory_cli.pth").write_text(f"{src}\n", encoding="utf-8")
        return Install([str(root / "bin" / "mem")], src, src / "memory_cli" / "templates")
    return Install([str(root / "bin" / "mem")], site, site / "memory_cli" / "templates")


@pytest.fixture(scope="module")
def installed(mem_binary, tmp_path_factory) -> Install:
    return build_install(tmp_path_factory.mktemp("init-install"), mem_binary, package=True)


@pytest.fixture(scope="module")
def native(installed) -> list[str]:
    """The binary of an installation Python also runs from (`PYTHONPATH`): a call it defers exits 97."""
    return installed.mem


@pytest.fixture(scope="module")
def machine(installed, tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("init-cli"))
    machine.env = pinned_env(machine) | {"PYTHONPATH": str(installed.site)}
    init_project(machine)
    return machine


def modes(work: Path) -> dict[str, int]:
    """The modes of the work tree, but the made templates: the binary embeds them and sets no `copytree` modes."""
    return {
        path.relative_to(work).as_posix(): stat.S_IMODE(path.lstat().st_mode)
        for path in sorted(work.rglob("*"))
        if ".git" not in path.relative_to(work).parts and not is_made_template(path)
    }


def is_made_template(path: Path) -> bool:
    """A made template or its folder: content and names are compared, not modes or times (owner ruling 2026-12-11)."""
    return path.name in TEMPLATES or (path.name == "templates" and (path / TEMPLATES[0]).exists())


def unlock(work: Path) -> None:
    for path in work.rglob("*"):
        if path.is_dir() and not path.is_symlink() and not path.stat().st_mode & 0o200:
            path.chmod(0o755)


def run_both(command, machine, tmp_path, args, setup=None, **env):
    """The (code, stdout, stderr) of Python and of `command`, which must be equal, with the files they leave."""
    outcomes = []
    for launcher in ([str(LAUNCHER)], command):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        results = execute(launcher, machine, work, [Call(args, env=env)])
        unlock(work)
        outcomes.append((results, snapshot(work), modes(work), work))
    (py_results, *py_state, _), (rs_results, *rs_state, work) = outcomes
    assert_same_outcomes([args], rs_results, py_results)
    assert rs_state == py_state  # files and content, modes (the made templates aside)
    return py_results[0], work


def home(work: Path) -> Path:
    return work / "home"


def with_files(**files: str) -> Callable[[Path], None]:
    """Makes each `name` (a path under the home) with its text; a name ending in `/` is a folder."""

    def setup(work: Path) -> None:
        for name, text in files.items():
            path = home(work) / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if name.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.write_text(text, encoding="utf-8", newline="\n")

    return setup


# --- what is made -------------------------------------------------------------------------------------------------


def test_a_folder_after_dashes_becomes_a_store(native, machine, tmp_path):
    (code, out, err), work = run_both(native, machine, tmp_path, ["init", "--", "~/fresh"])
    assert (code, out, err) == (0, "WORK/home/fresh\n", "")
    assert (home(work) / "fresh" / "mem-store.yaml").is_file()


def test_a_new_folder_becomes_a_store(native, machine, tmp_path):
    (code, out, err), work = run_both(native, machine, tmp_path, ["init", "~/fresh"])
    assert (code, out, err) == (0, "WORK/home/fresh\n", "")
    store = home(work) / "fresh"
    assert (store / "mem-store.yaml").read_text() == "format: 1\n"
    assert (store / "topics.yaml").read_text() == TOPICS
    assert sorted(p.name for p in (store / "templates").iterdir()) == [
        "knowledge.md",
        "literature.md",
        "research.md",
        "synthesis.md",
    ]
    assert (home(work) / "config" / "agent-memory" / "forbidden-terms").is_file()


@pytest.mark.skipif(os.name == "nt", reason="modes are POSIX")
@pytest.mark.parametrize("umask", [0o077, 0o002])
def test_the_modes_follow_the_umask_as_python_does(umask, native, machine, tmp_path):
    before = os.umask(umask)
    try:
        (code, _, _), work = run_both(native, machine, tmp_path, ["init", "~/private/store"])
    finally:
        os.umask(before)
    assert code == 0
    store = home(work) / "private" / "store"
    assert stat.S_IMODE(store.stat().st_mode) == 0o777 & ~umask
    assert stat.S_IMODE((store / "topics.yaml").stat().st_mode) == 0o666 & ~umask


def test_the_default_store_is_made_without_a_folder(native, machine, tmp_path):
    (code, out, _), _ = run_both(
        native, machine, tmp_path, ["init"], XDG_DATA_HOME=f"{machine.root}/home/xdg"
    )
    assert (code, out) == (0, "WORK/home/xdg/agent-memory/store\n")


def test_the_default_store_under_home_when_there_is_no_data_home(native, machine, tmp_path):
    (code, out, _), _ = run_both(native, machine, tmp_path, ["init"], XDG_DATA_HOME="")
    assert (code, out) == (0, "WORK/home/.local/share/agent-memory/store\n")


@pytest.mark.parametrize(
    "folder",
    ["rel", "a//b/./c/", "x/../y", "./", ".", "~", "~/deep/er/store", "~//x/"],
)
def test_a_folder_is_printed_as_pathlib_prints_it(folder, native, machine, tmp_path):
    def setup(work: Path) -> None:
        (home(work) / "proj" / "x").mkdir()

    (code, _, err), _ = run_both(native, machine, tmp_path, ["init", folder], setup)
    assert code in {0, 2}, err


def test_what_exists_stays_when_the_folder_is_partly_made(native, machine, tmp_path):
    setup = with_files(**{
        "new/memories/": "",
        "new/templates/x.md": "mine\n",
        "new/README.md": "readme\n",
        "new/.gitignore": "x\n",
    })
    (code, out, _), work = run_both(native, machine, tmp_path, ["init", "~/new"], setup)
    assert (code, out) == (0, "WORK/home/new\n")
    assert (home(work) / "new" / "README.md").read_text() == "readme\n"
    assert not (home(work) / "new" / "templates" / "knowledge.md").exists()


def test_an_empty_existing_folder_becomes_a_store(native, machine, tmp_path):
    (code, _, _), _ = run_both(
        native, machine, tmp_path, ["init", "~/empty"], with_files(**{"empty/": ""})
    )
    assert code == 0


def test_a_store_that_has_its_marker_is_only_named(native, machine, tmp_path):
    setup = with_files(**{"s/mem-store.yaml": "{}\n", "s/knowledge/": ""})
    (code, out, _), work = run_both(native, machine, tmp_path, ["init", "~/s"], setup)
    assert (code, out) == (0, "WORK/home/s\n")
    assert not (home(work) / "s" / "templates").exists()


def test_an_existing_terms_list_is_kept(native, machine, tmp_path):
    setup = with_files(**{"config/agent-memory/forbidden-terms": "mine\n"})
    _, work = run_both(native, machine, tmp_path, ["init", "~/fresh"], setup)
    assert (home(work) / "config" / "agent-memory" / "forbidden-terms").read_text() == "mine\n"


def test_no_config_folder_means_no_terms_list(native, machine, tmp_path):
    (code, _, _), _ = run_both(native, machine, tmp_path, ["init", "~/fresh"], XDG_CONFIG_HOME="")
    assert code == 0


def test_a_terms_list_that_cannot_be_made_does_not_fail_the_call(native, machine, tmp_path):
    setup = with_files(config="a file where the folder should be\n")
    (code, _, err), _ = run_both(native, machine, tmp_path, ["init", "~/fresh"], setup)
    assert (code, err) == (0, "")


@pytest.mark.parametrize(
    "args",
    [["--root", "x", "init", "~/fresh"], ["--root=x", "init", "~/fresh"], ["init", ""]],
    ids=["root", "root-equals", "empty-folder"],
)
def test_a_root_before_init_and_an_empty_folder_are_answered_as_python_answers(
    args, native, machine, tmp_path
):
    (code, _, err), _ = run_both(native, machine, tmp_path, args)
    assert code == 0, err


# --- what is refused ----------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("folder", "files"),
    [
        ("f", {"f": "text\n"}),
        ("s", {"s/stray.txt": "x\n"}),
        ("s", {"s/stray.txt": "x\n", "s/mem-store.yaml": "{}\n"}),
        ("s", {"s/knowledge/": ""}),
        ("s", {"s/research/": ""}),
        ("s", {"s/literature/": ""}),
        ("s", {"s/topics.yaml": "a: {}\n"}),
    ],
    ids=["file", "stray", "stray-with-marker", "knowledge", "research", "literature", "topics"],
)
def test_a_folder_that_cannot_be_a_store_is_refused_before_any_write(
    folder, files, native, machine, tmp_path
):
    (code, out, err), _ = run_both(
        native, machine, tmp_path, ["init", f"~/{folder}"], with_files(**files)
    )
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: WORK/home/{folder} ")


# --- a write that fails -------------------------------------------------------------------------------------------
# Python refuses a folder that holds part of a store, so the binary never hands a half-made one over: it ends as
# Python does at the same step.


def link_nowhere(work: Path) -> None:
    (home(work) / "new").mkdir()
    (home(work) / "new" / "templates").symlink_to(home(work) / "nowhere")


def read_only(work: Path) -> None:
    (home(work) / "new").mkdir()
    (home(work) / "new").chmod(0o555)


@pytest.mark.skipif(os.name == "nt", reason="modes are POSIX")
@pytest.mark.parametrize(
    ("setup", "left"),
    [
        (with_files(**{"new/memories": "a file"}), ["knowledge", "literature", "research"]),
        (read_only, []),
        (link_nowhere, ["knowledge", "literature", "memories", "research", "syntheses"]),
    ],
    ids=["a-file-where-a-folder-goes", "read-only-folder", "dangling-templates-link"],
)
def test_a_failing_write_ends_as_python_does_after_the_same_writes(
    setup, left, native, machine, tmp_path
):
    (code, out, err), work = run_both(native, machine, tmp_path, ["init", "~/new"], setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: [Errno ")
    names = sorted(p.name for p in (home(work) / "new").iterdir() if p.is_dir())
    assert [n for n in names if n != "templates"] == left


def test_the_templates_come_from_the_binary_without_the_installation(mem_binary, machine, tmp_path):
    """An installation with no `site-packages` (`mem-py` here exits 97): the call is answered natively."""
    bare = build_install(tmp_path / "bare", mem_binary, package=False)
    work = reset(machine, tmp_path / "m")
    [(code, _, _)] = execute(bare.mem, machine, work, [Call(["init", "~/fresh"])])
    assert code == 0
    made = home(work) / "fresh" / "templates"
    for name in TEMPLATES:
        assert (made / name).read_bytes() == (
            Path(memory_cli.__file__).parent / "templates" / name
        ).read_bytes()


def test_an_editable_install_gives_its_templates_as_a_wheel_does(mem_binary, machine, tmp_path):
    """The source folder a plain `.pth` names is where Python imports `memory_cli` from: same result, no deferral."""
    editable = build_install(tmp_path / "editable", mem_binary, package=False, editable=True)
    saved = machine.env
    machine.env = saved | {"PYTHONPATH": str(editable.site)}
    try:
        (code, _, _), work = run_both(editable.mem, machine, tmp_path, ["init", "~/fresh"])
    finally:
        machine.env = saved
    assert code == 0  # a deferral would have exited 97
    assert (home(work) / "fresh" / "templates").is_dir()


def test_no_templates_are_needed_where_the_folder_has_them(mem_binary, machine, tmp_path):
    """A folder with its own `templates` is completed without learning the installation."""
    bare = build_install(tmp_path / "bare", mem_binary, package=False)
    work = reset(machine, tmp_path / "m")
    with_files(**{"s/templates/": ""})(work)
    [(code, out, _)] = execute(bare.mem, machine, work, [Call(["init", "~/s"])])
    assert (code, out) == (0, "WORK/home/s\n")


# --- what Python answers ------------------------------------------------------------------------------------------

DEFERRED = {
    "help": (["init", "--help"], {}),
    "option": (["init", "-x"], {}),
    "two-folders": (["init", "~/a", "~/b"], {}),
    "abbreviated-help": (["init", "--he"], {}),
}


def test_the_sandbox_no_longer_needs_the_installation_to_make_the_templates(
    native, machine, tmp_path
):
    """Python does not refuse `init` in the sandbox (`safe_io._SANDBOX_COMMANDS`), so the binary answers it too."""
    (code, _, _), work = run_both(native, machine, tmp_path, ["init", "~/fresh"], MEM_SANDBOX="1")
    assert code == 0
    assert (home(work) / "fresh" / "templates" / "knowledge.md").is_file()


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    run_both(beside, machine, tmp_path / "beside", args, **env)
    work = reset(machine, tmp_path / "lone")
    before = (snapshot(work), modes(work))
    [(code, _, err)] = execute(lone, machine, work, [Call(args, env=env)])
    assert (snapshot(work), modes(work)) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


NO_FOLDER = {
    "other-user": (["init", "~root/x"], {}),
    "no-folder-to-default-to": (["init"], {"HOME": "", "XDG_DATA_HOME": ""}),
}


@pytest.mark.parametrize("case", list(NO_FOLDER))
def test_init_without_a_folder_it_can_name_is_refused(case, lone, machine, tmp_path):
    args, env = NO_FOLDER[case]
    work = reset(machine, tmp_path / "lone")
    before = (snapshot(work), modes(work))
    [(code, out, err)] = execute(lone, machine, work, [Call(args, env=env)])
    assert (code, out) == (2, "") and "full path" in err, (code, err)
    assert (snapshot(work), modes(work)) == before
