"""Differential test of the automatic link of a first `mem remember` against the Python launcher.

When the owner's `link-remotes` file consents (every remote of the project matches), a typed `mem remember` in a
project links it to the store first (`mem projects link`) and writes the memory in the linked folder. One machine (a
git project with an `origin`, a store, a data folder, a `link-remotes` file) is built once; each case resets a copy,
runs the call through `mem-py`, resets again and runs the Rust binary with no `mem-py` beside it, so a deferral fails
the case. Compared: exit code, stdout, stderr and every file of the machine, as in `test_remember_cli.py`. Still
Python's: a `.memory/` that holds a `mem-project.yaml` or other files the native link does not move.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import Call, Machine, compare, init_project, pinned_env

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = [pytest.mark.slow, pytest.mark.skipif(shutil.which("git") is None, reason="needs git")]

REMEMBER = ["remember", "--kind", "lesson", "--claim", "Auto link keeps the folder"]
ORIGIN = "https://github.com/acme/app.git"
LINKED = (
    "mem: linked this project to the store as acme-app (its remote matches link-remotes); "
    "undo with mem projects unlink"
)


def git(work: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-C", str(work / "home" / "proj"), *args], check=True, capture_output=True
    )


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    subprocess.run(
        ["git", "-C", str(machine.project), "remote", "add", "origin", ORIGIN],
        check=True,
        capture_output=True,
    )
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8", newline="\n")
    patterns = machine.root / "home" / "config" / "agent-memory"
    patterns.mkdir(parents=True)
    (patterns / "link-remotes").write_text("github.com/acme/*\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("remember-auto-link-cli"))


def patterns(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "config" / "agent-memory" / "link-remotes").write_text(
            text, encoding="utf-8", newline="\n"
        )

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def remote(name: str, url: str) -> Callable[[Path], None]:
    return lambda work: git(work, "remote", "add", name, url)


def local_memory(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    folder.mkdir()
    (folder / "old-one.md").write_text(
        "---\nkind: lesson\nclaim: Old one\ncreated: 2026-11-20\nobserved: 3\nstatus: active\n---\nBody.\n",
        encoding="utf-8",
    )


def run(lone, machine, tmp_path, setup=None, args=REMEMBER, **call):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **call)], setup)
    return code, out, err


def test_a_matching_remote_links_the_project_and_writes_in_the_linked_folder(
    lone, machine, tmp_path
):
    code, out, err = run(lone, machine, tmp_path)
    assert code == 0, err
    assert "projects/acme-app/auto-link-keeps-the-folder.md" in out
    assert err.startswith(LINKED)


def test_the_memories_of_the_project_move_with_it(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, local_memory)
    assert code == 0 and LINKED in err


def test_a_remote_that_does_not_match_writes_locally(lone, machine, tmp_path):
    code, out, err = run(lone, machine, tmp_path, patterns("github.com/other/*\n"))
    assert code == 0 and ".memory/" in out and "linked this project" not in err


def test_a_project_with_no_remote_writes_locally(lone, machine, tmp_path):
    code, out, err = run(
        lone, machine, tmp_path, lambda work: git(work, "remote", "remove", "origin")
    )
    assert code == 0 and ".memory/" in out and "linked this project" not in err


def test_an_excluded_remote_writes_locally(lone, machine, tmp_path):
    setup = patterns("github.com/acme/*\n!github.com/acme/app\n")
    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and "linked this project" not in err


def test_every_remote_must_match(lone, machine, tmp_path):
    setup = remote("fork", "https://github.com/me/app.git")
    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and "linked this project" not in err


def test_several_matching_remotes_link(lone, machine, tmp_path):
    setup = remote("fork", "git@github.com:acme/other.git")
    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and LINKED in err


def test_a_remote_that_is_no_url_writes_locally(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, remote("disk", "/srv/repo.git"))
    assert code == 0 and "linked this project" not in err


def test_a_folder_the_store_already_has_gets_the_notice(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "projects" / "acme-app").mkdir(parents=True)

    code, out, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and ".memory/" in out
    assert "the store already has a project folder named acme-app" in err


def test_a_mark_left_by_an_unlinked_project_keeps_it_local(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        folder = work / "home" / "store" / "projects" / "old"
        folder.mkdir(parents=True)
        (folder / "mem-project.yaml").write_text(
            "link:\n  remotes: [github.com/acme/app]\n  aliases: []\n  unlinked: 2026-11-01\n",
            encoding="utf-8",
        )

    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and "linked this project" not in err


def test_a_sandboxed_session_links_nothing(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, env={"MEM_SANDBOX": "1"})
    assert code == 0 and "linked this project" not in err


def test_a_call_that_names_an_origin_links_nothing(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, args=[*REMEMBER, "--origin", "web"])
    assert code == 0 and "linked this project" not in err


def test_a_project_named_by_the_environment_links_nothing(lone, machine, tmp_path):
    code, _, err = run(
        lone, machine, tmp_path, env={"MEM_PROJECT": "WORK/home/proj"}, where="elsewhere"
    )
    assert "linked this project" not in err and code in {0, 2}


def test_a_memory_folder_the_repository_tracks_stays_local(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        local_memory(work)
        git(work, "add", "-f", ".memory/old-one.md")

    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and "linked this project" not in err


def test_an_untracked_empty_memory_folder_still_links(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, lambda work: (work / "home/proj/.memory").mkdir())
    assert code == 0 and LINKED in err


def many_remotes(work: Path) -> None:
    """Remotes that all match the patterns and make the link text pass the 4 KiB limit of a settings file."""
    config = work / "home" / "proj" / ".git" / "config"
    lines = "".join(
        f'[remote "r{n:03d}"]\n\turl = https://github.com/acme/repository-number-{n:03d}.git\n'
        for n in range(150)
    )
    with config.open("a", encoding="utf-8", newline="\n") as handle:
        handle.write(lines)


def symlink_in_memory(work: Path) -> None:
    local_memory(work)
    (work / "home" / "proj" / ".memory" / "alias.md").symlink_to("old-one.md")


def long_name(work: Path) -> None:
    local_memory(work)
    long = work / "home" / "proj" / ".memory" / ("x" * 201 + ".md")
    long.write_text("x\n", encoding="utf-8", newline="\n")


def store_folder_is_a_symlink(work: Path) -> None:
    (work / "home" / "elsewhere").mkdir(exist_ok=True)
    (work / "home" / "store" / "projects").mkdir()
    (work / "home" / "store" / "projects" / "acme-app").symlink_to(
        work / "home" / "elsewhere", target_is_directory=True
    )


# Python's `_link_now` swallows each refusal of the linker: the memory stays local, the exit is 0 and nothing
# is announced. Not reachable here: a busy write lock (the call takes the same lock to write its memory, so a
# holder stops the whole `remember`, which `test_remember_cli.py` covers).
@pytest.mark.parametrize(
    "setup",
    [symlink_in_memory, long_name, many_remotes, store_folder_is_a_symlink],
    ids=[
        "symlink-in-memory",
        "name-over-200-bytes",
        "settings-too-large",
        "store-folder-is-a-symlink",
    ],
)
@pytest.mark.skipif(sys.platform == "win32", reason="a symlink needs a privilege on Windows")
def test_a_refusal_of_the_linker_keeps_the_memory_local(setup, lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, setup)
    assert code == 0 and "linked this project" not in err


def test_a_store_that_is_gone_writes_locally(lone, machine, tmp_path):
    _, _, err = run(lone, machine, tmp_path, lambda work: shutil.rmtree(work / "home" / "store"))
    assert "linked this project" not in err


def test_a_store_with_no_marker_writes_locally(lone, machine, tmp_path):
    code, _, err = run(
        lone, machine, tmp_path, lambda work: (work / "home/store/mem-store.yaml").unlink()
    )
    assert "linked this project" not in err and code in {0, 2}


def test_an_empty_patterns_file_links_nothing(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, patterns(""))
    assert code == 0 and "linked this project" not in err


def test_a_refusal_after_the_link_still_carries_the_announcement(lone, machine, tmp_path):
    """The duplicate check runs in the linked folder, after Python printed the link line."""
    args = ["remember", "--kind", "lesson", "--claim", "Old one"]
    code, out, err = run(lone, machine, tmp_path, local_memory, args=args)
    assert code != 0 or "Old one" in out + err
    assert err.startswith(LINKED), err


def test_an_empty_project_variable_links_like_an_unset_one(lone, machine, tmp_path):
    code, _, err = run(lone, machine, tmp_path, env={"MEM_PROJECT": ""})
    assert code == 0 and LINKED in err


def test_two_end_flags_link_first_and_are_refused_after(lone, machine, tmp_path):
    """Python checks the end after the link: the refusal follows the announcement."""
    args = [*REMEMBER, "--until", "2027-01-01", "--valid-until", "2027-01-02"]
    code, _, err = run(lone, machine, tmp_path, args=args)
    assert code == 2 and err.startswith(LINKED) and "give only one" in err


def test_an_end_date_with_a_span_links_first_and_is_refused_after(lone, machine, tmp_path):
    args = [*REMEMBER, "--until", "2027-01-01", "--for", "3d"]
    code, _, err = run(lone, machine, tmp_path, args=args)
    assert code == 2 and err.startswith(LINKED) and "cannot be used together" in err


def test_a_span_is_written_in_the_linked_folder(lone, machine, tmp_path):
    code, out, err = run(lone, machine, tmp_path, args=[*REMEMBER, "--for", "3d"])
    assert code == 0 and "projects/acme-app/" in out and err.startswith(LINKED)


def test_a_project_linked_already_is_not_linked_again(lone, machine, tmp_path):
    calls = [Call(REMEMBER), Call([*REMEMBER[:-1], "A second claim"])]
    results = compare(lone, machine, tmp_path, calls)
    assert LINKED in results[0][2] and "linked this project" not in results[1][2]
