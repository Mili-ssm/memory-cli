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
from typing import TYPE_CHECKING, NamedTuple

import memory_cli
import pytest
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = [
    pytest.mark.slow,
    # native `init` defers every Windows call (`installation::install` answers None there): nothing native to compare
    pytest.mark.skipif(os.name == "nt", reason="native init is POSIX-only"),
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
    launcher = root / "bin" / "mem-py"
    launcher.write_text(f"#!{python}\nexit 97\n")
    launcher.chmod(0o755)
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
    return {
        path.relative_to(work).as_posix(): stat.S_IMODE(path.lstat().st_mode)
        for path in sorted(work.rglob("*"))
        if ".git" not in path.relative_to(work).parts
    }


def times(work: Path) -> dict[str, int]:
    """The modification times of what `copytree` copies: the templates and their folder."""
    return {
        path.relative_to(work).as_posix(): path.stat().st_mtime_ns
        for path in sorted(work.rglob("*"))
        if path.name in TEMPLATES or (path.name == "templates" and (path / TEMPLATES[0]).exists())
    }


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
        outcomes.append((results, snapshot(work), modes(work), times(work), work))
    (py_results, *py_state, _), (rs_results, *rs_state, work) = outcomes
    assert rs_results == py_results
    assert rs_state == py_state  # files, modes, times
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


def test_the_templates_keep_the_modes_and_times_of_the_installed_ones(
    installed, native, machine, tmp_path
):
    files = [installed.templates / name for name in TEMPLATES]
    saved = [(path, path.stat()) for path in [*files, installed.templates]]
    for path in files:
        path.chmod(0o664)
        os.utime(path, ns=(1_500_000_000_123_456_789, 1_600_000_000_987_654_321))
    installed.templates.chmod(0o775)
    os.utime(installed.templates, ns=(1_500_000_000_000_000_001, 1_600_000_000_000_000_002))
    try:
        (code, _, _), work = run_both(native, machine, tmp_path, ["init", "~/fresh"])
    finally:
        for path, before in saved:
            path.chmod(stat.S_IMODE(before.st_mode))
            os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
    assert code == 0
    made = home(work) / "fresh" / "templates"
    assert stat.S_IMODE((made / "knowledge.md").stat().st_mode) == 0o664
    assert (made / "knowledge.md").stat().st_mtime_ns == 1_600_000_000_987_654_321
    assert stat.S_IMODE(made.stat().st_mode) == 0o775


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


@pytest.mark.skipif(os.name == "nt", reason="modes are POSIX")
def test_a_template_that_cannot_be_read_ends_as_the_copy_of_python_does(
    installed, native, machine, tmp_path
):
    broken = installed.templates / "research.md"
    mode = stat.S_IMODE(broken.stat().st_mode)
    broken.chmod(0)
    try:
        (code, out, err), work = run_both(native, machine, tmp_path, ["init", "~/fresh"])
    finally:
        broken.chmod(mode)
    assert (code, out) == (2, "")
    assert err.startswith("mem: [('") and "Permission denied" in err
    assert not (home(work) / "fresh" / "mem-store.yaml").exists()


def test_templates_that_cannot_be_found_exactly_are_left_to_python_before_any_write(
    mem_binary, machine, tmp_path
):
    """An installation with no `site-packages` (an editable one): `mem-py` here exits 97."""
    bare = build_install(tmp_path / "bare", mem_binary, package=False)
    work = reset(machine, tmp_path / "m")
    before = (snapshot(work), modes(work))
    [(code, _, _)] = execute(bare.mem, machine, work, [Call(["init", "~/fresh"])])
    assert code == 97
    assert (snapshot(work), modes(work)) == before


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
    "root": (["--root", "x", "init", "~/fresh"], {}),
    "root-equals": (["--root=x", "init", "~/fresh"], {}),
    "help": (["init", "--help"], {}),
    "option": (["init", "-x"], {}),
    "double-dash": (["init", "--", "~/fresh"], {}),
    "two-folders": (["init", "~/a", "~/b"], {}),
    "empty-folder": (["init", ""], {}),
    "other-user": (["init", "~root/x"], {}),
    "abbreviated-help": (["init", "--he"], {}),
    "no-folder-to-default-to": (["init"], {"HOME": "", "XDG_DATA_HOME": ""}),
    "sandbox": (["init", "~/fresh"], {"MEM_SANDBOX": "1"}),
    "protocol": (["init", "~/fresh"], {"MEM_REQUIRE_PROTOCOL": "1"}),
    "bad-clock-pin": (["init", "~/fresh"], {"MEM_TODAY": "not-a-day"}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    # Python ends `other-user` in a traceback whose frames depend on how it was launched: no output oracle.
    if case != "other-user":
        run_both(beside, machine, tmp_path / "beside", args, **env)
    work = reset(machine, tmp_path / "lone")
    before = (snapshot(work), modes(work))
    [(code, _, err)] = execute(lone, machine, work, [Call(args, env=env)])
    assert (snapshot(work), modes(work)) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
