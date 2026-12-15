"""The native `mem install-command` against Python's (Task 12 of the Rust port plan).

Each case builds the same small world (a home and a bin folder) in one folder per implementation, runs Python's
`mem-py` in the first and the lone binary (no `mem-py` beside it, so a hand-over fails) in the second, and compares exit
code, stdout, stderr and the tree left behind, with the world's folder masked in what is printed. The calls the binary
leaves to Python (`--help`, `=` forms, abbreviations, a `~user` folder, ...) run beside `mem-py` equal to Python, and
alone they print nothing and write nothing.
"""

from __future__ import annotations

import os
import subprocess
from collections.abc import Callable
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import LAUNCHER

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow
MARKER = "# agent-memory launcher (mem install-command)"
LAUNCHERS = ("mem", "mem-research", "mem-synthesize")
POSIX = pytest.mark.skipif(os.name == "nt", reason="symlinks and file modes of a POSIX machine")
IS_ROOT = hasattr(os, "geteuid") and os.geteuid() == 0
Tree = dict[str, object]
Setup = Callable[["Path"], None]


def launcher_text(newline: str = "\n") -> bytes:
    return newline.join(["#!/usr/bin/env bash", MARKER, "exit 127", ""]).encode()


def put(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def ours(*names: str) -> Setup:
    def setup(world: Path) -> None:
        for name in names:
            put(world / "bin" / name, launcher_text())

    return setup


def tree(world: Path) -> Tree:
    """Every file, folder and link under the world, with its bytes or its link target."""
    found: Tree = {}
    for path in sorted(world.rglob("*")):
        key = path.relative_to(world).as_posix()
        if path.is_symlink():
            found[key] = ("link", os.readlink(path).replace(str(world), "<world>"))
        elif path.is_dir():
            found[key] = "dir"
        else:
            found[key] = path.read_bytes()
    return found


def run(
    command: list[str], world: Path, argv: list[str], setup: Setup, times: int = 1
) -> tuple[int, str, str, Tree]:
    """The last of `times` runs of the command in one world."""
    (world / "home").mkdir(parents=True)
    (world / "bin").mkdir()
    setup(world)
    env = {"HOME": str(world / "home"), "PYTHONUTF8": "1", "PATH": str(world / "home")}  # no `mem-py` on it
    if os.name == "nt":  # Python and the binary cannot start without them
        env |= {"USERPROFILE": str(world / "home"), "SYSTEMROOT": os.environ.get("SYSTEMROOT", "")}
        env["PATH"] = os.environ.get("PATH", "")
    for _ in range(times):
        done = subprocess.run(  # noqa: S603 - the binary under test
            [*command, "install-command", *argv],
            cwd=world,
            env=env,
            capture_output=True,
            check=False,
            timeout=60,
        )
    mask = str(world).encode()

    def masked(data: bytes) -> str:
        return data.replace(mask, b"<world>").decode("utf-8", "replace")

    return done.returncode, masked(done.stdout), masked(done.stderr), tree(world)


def both(
    lone: list[str], tmp_path: Path, argv: list[str], setup: Setup = lambda _w: None, times: int = 1
) -> tuple[int, str, str, Tree]:
    """Python's answer, with the lone binary's equal to it; the answer."""
    python = run([str(LAUNCHER)], tmp_path / "python", argv, setup, times)
    native = run(lone, tmp_path / "native", argv, setup, times)
    assert native == python
    return python


def test_without_remove_it_refuses(tmp_path, lone):
    code, out, err, _ = both(lone, tmp_path, [])
    assert (code, out) == (2, "")
    assert err.startswith("mem: install-command no longer creates launchers")


def test_a_bin_dir_alone_still_refuses_and_touches_nothing(tmp_path, lone):
    code, _, _, files = both(lone, tmp_path, ["--bin-dir", "bin"], ours("mem"))
    assert code == 2
    assert files["bin/mem"] == launcher_text()


def test_it_removes_every_launcher_of_an_older_plugin(tmp_path, lone):
    code, out, err, files = both(
        lone, tmp_path, ["--remove", "--bin-dir", "bin"], ours(*LAUNCHERS)
    )
    assert (code, err) == (0, "")
    assert out.count("removed ") == 3
    assert not any(key.startswith("bin/") for key in files)


def test_the_option_order_does_not_matter(tmp_path, lone):
    code, out, _, _ = both(lone, tmp_path, ["--bin-dir", "bin", "--remove"], ours("mem"))
    assert code == 0
    assert "removed" in out


def test_a_file_that_is_not_ours_is_left_with_a_note(tmp_path, lone):
    def setup(world: Path) -> None:
        put(world / "bin" / "mem", b"#!/bin/sh\necho mine\n")
        put(world / "bin" / "mem-research", launcher_text())

    code, out, err, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert code == 0
    assert "not an agent-memory launcher; left untouched" in err
    assert "bin/mem" in files
    assert "bin/mem-research" not in files
    assert "nothing to remove" in out


@POSIX
def test_a_symlink_is_never_ours(tmp_path, lone):
    def setup(world: Path) -> None:
        put(world / "real", launcher_text())
        (world / "bin" / "mem").symlink_to(world / "real")
        (world / "bin" / "mem-research").symlink_to(world / "missing")

    code, _, err, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert code == 0
    assert err.count("left untouched") == 2
    assert files["real"] == launcher_text()
    assert "bin/mem" in files


def test_nothing_to_remove_is_said_for_each_launcher(tmp_path, lone):
    code, out, err, _ = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"])
    assert (code, err) == (0, "")
    assert out.count("nothing to remove at") == 3


def test_removing_twice_is_idempotent(tmp_path, lone):
    code, out, _, _ = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], ours(*LAUNCHERS), 2)
    assert code == 0
    assert out.count("nothing to remove at") == 3


def test_a_folder_that_does_not_exist_has_nothing_to_remove(tmp_path, lone):
    code, out, _, files = both(lone, tmp_path, ["--remove", "--bin-dir", "nowhere/at/all"])
    assert code == 0
    assert out.count("nothing to remove at") == 3
    assert "nowhere" not in files


@pytest.mark.parametrize("newline", ["\r\n", "\r"])
def test_a_launcher_with_other_line_ends_is_still_ours(tmp_path, lone, newline):
    def setup(world: Path) -> None:
        put(world / "bin" / "mem", launcher_text(newline))

    _, out, _, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert "bin/mem" not in files
    assert "removed" in out


@pytest.mark.parametrize(
    "text",
    [
        MARKER + "\n",
        "#!/bin/sh\n\n" + MARKER + "\n",
        "#!/bin/sh\n" + MARKER + " \n",
        "#!/bin/sh " + MARKER + "\n",
        "",
    ],
    ids=["first-line", "third-line", "trailing-space", "unicode-separator", "empty"],
)
def test_the_marker_counts_only_on_the_second_line(tmp_path, lone, text):
    def setup(world: Path) -> None:
        put(world / "bin" / "mem", text.encode())

    _, out, _, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert ("bin/mem" in files) == ("removed" not in out.splitlines()[0])


def test_a_file_that_is_not_utf8_is_left(tmp_path, lone):
    def setup(world: Path) -> None:
        put(world / "bin" / "mem", b"#!/bin/sh\n" + MARKER.encode() + b"\n\xff\xfe\n")

    _, _, err, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert "left untouched" in err
    assert "bin/mem" in files


def test_a_folder_in_place_of_a_launcher_is_left(tmp_path, lone):
    def setup(world: Path) -> None:
        (world / "bin" / "mem").mkdir()

    _, _, err, files = both(lone, tmp_path, ["--remove", "--bin-dir", "bin"], setup)
    assert "left untouched" in err
    assert files["bin/mem"] == "dir"


@pytest.mark.parametrize("bin_dir", ["~/.local/bin", "~", "~/", "~/a//b/./c"])
def test_a_home_relative_bin_dir_is_expanded(tmp_path, lone, bin_dir):
    def setup(world: Path) -> None:
        for name in LAUNCHERS:
            put(world / "home" / bin_dir.removeprefix("~").lstrip("/") / name, launcher_text())

    _, out, _, files = both(lone, tmp_path, ["--remove", "--bin-dir", bin_dir], setup)
    assert out.count("removed") == 3
    assert not any(key.endswith(LAUNCHERS) for key in files)


def test_the_default_folder_is_the_local_bin_of_the_home(tmp_path, lone):
    def setup(world: Path) -> None:
        put(world / "home" / ".local" / "bin" / "mem-synthesize", launcher_text())

    _, out, _, files = both(lone, tmp_path, ["--remove"], setup)
    assert "removed <world>/home/.local/bin/mem-synthesize" in out
    assert "home/.local/bin/mem-synthesize" not in files


@pytest.mark.parametrize("bin_dir", ["", "./bin/", "bin/../bin", "bin//"])
def test_a_folder_pathlib_spells_differently_is_printed_as_it_does(tmp_path, lone, bin_dir):
    both(lone, tmp_path, ["--remove", "--bin-dir", bin_dir], ours("mem"))


@pytest.mark.skipif(os.name == "nt" or IS_ROOT, reason="needs a folder the owner cannot write to")
def test_an_unremovable_launcher_is_reported_and_the_others_still_go(tmp_path, lone):
    def setup(world: Path) -> None:
        put(world / "bin" / "mem", launcher_text())
        put(world / "bin" / "mem-synthesize", launcher_text())
        # a read-only folder refuses every removal; the missing `mem-research` is still reported as absent
        (world / "bin").chmod(0o555)

    world = tmp_path / "python"
    try:
        python = run([str(LAUNCHER)], world, ["--remove", "--bin-dir", "bin"], setup)
        native = run(lone, tmp_path / "native", ["--remove", "--bin-dir", "bin"], setup)
    finally:
        for name in ("python", "native"):
            (tmp_path / name / "bin").chmod(0o755)
    assert native == python
    code, out, err, files = python
    assert code == 1
    assert err.count("could not remove bin/") == 2
    assert err.splitlines()[0].endswith("Permission denied")
    assert "bin/mem" in files
    assert out.count("nothing to remove") == 1


# spellings argparse accepts that `main` writes in full before the command reads them (`cli/canonical.rs`)
@pytest.mark.parametrize(
    "argv",
    [
        ["--bin-dir=bin", "--remove"],
        ["--rem", "--bin-dir", "bin"],
        ["--remove", "--bin-dir", "a", "--bin-dir", "bin"],
        ["--remove", "--bin-d", "bin"],
    ],
    ids=lambda a: " ".join(a),
)
def test_the_spellings_argparse_accepts_are_answered_natively(tmp_path, lone, argv):
    _, out, _, files = both(lone, tmp_path, argv, ours(*LAUNCHERS))
    assert out.count("removed") == 3
    assert not any(key.startswith("bin/") for key in files)


HANDED_OVER = [
    ["--help"],
    ["-h"],
    ["--remove", "--help"],
    ["--remove=1"],
    ["--remove", "--bin"],
    ["--remove", "--bin-dir", "-x"],
    ["--remove", "--remove"],
    ["--remove", "stray"],
    ["--remove", "--"],
    ["--remove", "--unknown"],
    ["--remove", "--bin-dir"],
    ["--remove", "--bin-dir", "~nobody/bin"],
]


@pytest.mark.parametrize("argv", HANDED_OVER, ids=lambda a: " ".join(a))
def test_what_the_binary_leaves_to_python_writes_nothing_alone(tmp_path, lone, argv):
    _, out, _, files = run(lone, tmp_path / "alone", argv, ours(*LAUNCHERS))
    assert "removed" not in out
    assert files["bin/mem"] == launcher_text()
    assert files["bin/mem-research"] == launcher_text()
    assert files["bin/mem-synthesize"] == launcher_text()
    assert set(files) == {"bin", "home", *(f"bin/{name}" for name in LAUNCHERS)}


@pytest.mark.parametrize("argv", HANDED_OVER, ids=lambda a: " ".join(a))
def test_what_the_binary_leaves_to_python_is_python_beside_mem_py(tmp_path, beside, argv):
    python = run([str(LAUNCHER)], tmp_path / "python", argv, ours(*LAUNCHERS))
    handed = run(beside, tmp_path / "beside", argv, ours(*LAUNCHERS))
    assert handed == python
