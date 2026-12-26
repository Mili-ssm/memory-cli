"""Differential test of the native `mem projects unlink` against the Python launcher (Task 12m of the Rust port plan).

One machine (a git project with an `origin`, a store, a data folder) is built once; each case resets a copy, runs the
command through `mem-py`, resets again and runs the Rust binary. Compared: exit code, stdout, stderr and every file and
folder of the machine (the `mem-project.yaml` files as the canonical form of what they load to, because the YAML
emitter is not byte-for-byte PyYAML's; `projects.json` as bytes). The native cases run a binary with no `mem-py` beside
it, so a deferral fails them; the deferral cases show the binary changes nothing and hands the call over. Not native:
a registry flag the repository no longer fits, a link the store lacks, settings in the store beyond the link, a symlink
or special file in either folder, a held run lock, `--root`, `=` forms, abbreviations, `--help`, and every refusal of
Python's except `not linked` and the two of `--drop`.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity import yaml_canon
from parity.usage_parity import assert_same_outcomes, handed_over
from parity.write_cli_answers import answered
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

pytestmark = [pytest.mark.slow, pytest.mark.skipif(shutil.which("git") is None, reason="needs git")]

UNLINK = ["projects", "unlink"]
DROP = [*UNLINK, "--drop"]
ORIGIN = "https://github.com/acme/app.git"
MEMORY = "---\nkind: lesson\nclaim: {}\ncreated: '2026-12-01'\nobserved: 1\nstatus: active\n---\n"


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
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("projects-unlink-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def project_of(work: Path) -> Path:
    return work / "home" / "proj"


def put(path: Path, content: str | bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, bytes):
        path.write_bytes(content)
    else:
        path.write_text(content, encoding="utf-8", newline="\n")


def local(**files: str) -> Callable[[Path], None]:
    """Setup: files of the project's `.memory/` (`__` in a name stands for a folder separator)."""

    def setup(work: Path) -> None:
        for name, text in files.items():
            put(project_of(work) / ".memory" / name.replace("__", "/"), text)

    return setup


def in_store(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        put(store_of(work) / rel, text)

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def link_file(remotes: list[str], extra: str = "", name: str | None = None) -> str:
    named = f"  name: {name}\n" if name else ""
    items = "".join(f"  - {r}\n" for r in remotes)
    return f"{extra}link:\n  remotes:\n{items}  aliases: []\n{named}"


def seen(work: Path) -> dict[str, object]:
    """The machine as the comparison sees it: settings files as what they load to."""
    files = snapshot(work)
    for rel, content in files.items():
        if rel.endswith("mem-project.yaml") and isinstance(content, bytes):
            files[rel] = yaml_canon.load(content.decode("utf-8"), "safe")
    return files


def outcome(command, machine, tmp_path, calls, setup):
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    results = execute(command, machine, work, calls)
    return results, seen(work)


def run(lone, machine, tmp_path, args, setup=None, **options):
    calls = (
        [Call(args, **options)] if args and isinstance(args[0], str) else [Call(a) for a in args]
    )
    python = outcome([str(LAUNCHER)], machine, tmp_path / "m", calls, setup)
    native = outcome(lone, machine, tmp_path / "m", calls, setup)
    assert native == python
    return python[0]


def flagged(slug: str) -> Callable[[Path], None]:
    """Setup: this machine's registry says the project is linked to `slug`."""

    def setup(work: Path) -> None:
        entry = f'{{\n  "mine": {{\n    "path": {json.dumps(str(project_of(work)))},\n    "seen": "2026-11-01",\n    "link": "{slug}"\n  }}\n}}\n'
        put(work / "home" / "data" / "projects.json", entry)

    return setup


def linked(slug: str = "acme-app", unlinked: str | None = None, **files: str):
    """Setup: the store holds the project's link (and `files`, `__` standing for a folder separator) and this
    machine's registry flags the project."""
    extra = f"  unlinked: {unlinked}\n" if unlinked else ""
    folder = f"projects/{slug}/"
    return together(
        in_store(folder + "mem-project.yaml", link_file(["github.com/acme/app"]) + extra),
        *(in_store(folder + name.replace("__", "/"), text) for name, text in files.items()),
        flagged(slug),
    )


def exclude_file(work: Path) -> Path:
    return project_of(work) / ".git" / "info" / "exclude"


def excluded(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        put(exclude_file(work), text)

    return setup


STORED = {
    "a.md": MEMORY.format("A"),
    "b.md": MEMORY.format("B"),
    "syntheses__s.md": "synthesis\n",
    "workspace.toml": "parents = false\n",
    ".curation-log": "{}\n",
}

# --- what the unlink writes ----------------------------------------------------------------------------------------


def test_the_files_of_the_store_are_copied_back_and_the_link_is_marked(lone, machine, tmp_path):
    [(code, out, err)] = run(lone, machine, tmp_path, UNLINK, linked(**STORED))
    assert code == 0, err
    assert out.replace("\\", "/").startswith(  # Windows prints its own separator
        "unlinked acme-app\tWORK/home/proj/.memory\ncopied back 5, identical 0, renamed 0, left behind 0"
    )


def test_a_store_folder_without_files_leaves_an_empty_memory_folder(lone, machine, tmp_path):
    [(code, out, _)] = run(lone, machine, tmp_path, UNLINK, linked())
    assert code == 0 and "copied back 0, identical 0" in out


def test_files_the_project_holds_are_skipped_renamed_or_left(lone, machine, tmp_path):
    setup = together(
        linked(**{
            "same.md": "same\n",
            "clash.md": "theirs\n",
            "clash-2.md": "theirs 2\n",
            "workspace.toml": "theirs = 1\n",
            "notes.txt": "not a store file\n",
            ".gitignore": "x\n",
            "big.md": "x" * (1024 * 1024 + 1),
            "syntheses__deep__t.md": "deep\n",
        }),
        local(**{
            "same.md": "same\n",
            "clash.md": "mine\n",
            "clash-2.md": "mine 2\n",
            "workspace.toml": "mine = 1\n",
        }),
    )
    [(code, out, err)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0, err
    assert "renamed\tclash.md\tclash-3.md" in out
    assert "left behind: workspace.toml differs" in err and "notes.txt is not a file" in err
    assert "is larger than 1024 KiB" in err


def test_a_link_with_no_flag_is_found_by_the_remote_of_the_project(lone, machine, tmp_path):
    setup = in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"]))
    [(code, out, _)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0 and out.startswith("unlinked acme-app\t")


def test_a_link_already_marked_is_not_written_again(lone, machine, tmp_path):
    setup = linked(unlinked="2026-11-01", **{"a.md": "a\n"})
    [(code, out, _)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0 and "copied back 1" in out


def test_unlinking_twice_finds_the_marked_link_by_its_remote(lone, machine, tmp_path):
    results = run(lone, machine, tmp_path, [UNLINK, UNLINK], linked(**{"a.md": "a\n"}))
    assert [code for code, _, _ in results] == [0, 0]
    assert "identical 1" in results[1][1]


@pytest.mark.parametrize("marked", [None, "2026-11-01"], ids=["live", "already-marked"])
@pytest.mark.parametrize(
    "extra",
    [
        "lifetimes: {forget_after: 12}\n",
        "notes: x\nlifetimes: {forget_after: 12}\nzed: true\n",
        "lifetimes: {forget_after: 12, keep_for: 1.5, flag: yes, nothing: ~, text: '1'}\n",
    ],
    ids=["lifetimes", "several-keys", "scalar-kinds"],
)
def test_a_store_file_with_settings_keeps_them_and_their_order(
    extra, marked, lone, machine, tmp_path
):
    setup = together(
        in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"], extra)),
        in_store("projects/acme-app/a.md", "a\n"),
        flagged("acme-app"),
    )
    if marked:
        setup = together(
            setup,
            in_store(
                "projects/acme-app/mem-project.yaml",
                link_file(["github.com/acme/app"], extra) + f"  unlinked: {marked}\n",
            ),
        )
    [(code, _, err)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0, err


def test_a_store_file_with_the_link_between_its_settings_keeps_its_place(lone, machine, tmp_path):
    text = "a_key: 1\nlink:\n  remotes:\n  - github.com/acme/app\n  aliases: []\nlifetimes: {forget_after: 3}\n"
    setup = together(in_store("projects/acme-app/mem-project.yaml", text), flagged("acme-app"))
    [(code, _, err)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0, err


def test_an_unlinked_project_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    [(code, out, err)] = run(lone, machine, tmp_path, UNLINK)
    assert (code, out, err) == (2, "", "mem: this project is not linked.\n")


@pytest.mark.parametrize(
    "setup",
    [
        None,
        local(**{"x.md": "x\n"}),
        excluded(".memory/\n"),
        excluded("/.memory\n"),
        excluded("other\n"),
        excluded("other"),
        excluded(""),
        excluded("# .memory/\n  .memory  \n"),
    ],
    ids=[
        "no-exclude-line",
        "memory-folder-exists",
        "line-there",
        "rooted-line-there",
        "line-added",
        "line-added-after-no-newline",
        "empty-file",
        "indented-line-there",
    ],
)
def test_the_exclude_line_is_added_as_python_does(setup, lone, machine, tmp_path):
    steps = [linked(**{"a.md": "a\n"}), *([setup] if setup else [])]
    [(code, _, err)] = run(lone, machine, tmp_path, UNLINK, together(*steps))
    assert code == 0, err


REGISTRIES = {
    "flag-and-more-keys": '{\n  "mine": {\n    "path": "WORK/home/proj",\n    "seen": "2026-11-01",\n    "link": "acme-app",\n    "n": 3\n  },\n  "other": {\n    "path": "/x",\n    "link": "y"\n  }\n}\n',
    "link-in-front": '{\n  "mine": {\n    "link": "acme-app",\n    "path": "WORK/home/proj"\n  }\n}\n',
    "null-link": '{\n  "mine": {\n    "path": "WORK/home/proj",\n    "link": null\n  }\n}\n',
    "no-entry": "{}\n",
}


@pytest.mark.parametrize("case", sorted(REGISTRIES))
def test_the_registry_flag_is_cleared_as_python_does(case, lone, machine, tmp_path):
    def registry(work: Path) -> None:
        put(
            work / "home" / "data" / "projects.json",
            REGISTRIES[case].replace("WORK", json.dumps(str(work))[1:-1]),
        )

    setup = together(
        in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"])),
        registry,
    )
    [(code, _, err)] = run(lone, machine, tmp_path, UNLINK, setup)
    assert code == 0, err


# --- --drop --------------------------------------------------------------------------------------------------------


def test_a_marked_folder_is_dropped(lone, machine, tmp_path):
    setup = linked(unlinked="2026-11-01", **{"a.md": "a\n", "syntheses__s.md": "s\n"})
    [(code, out, _)] = run(lone, machine, tmp_path, [*DROP, "acme-app"], setup)
    assert (code, out) == (0, "dropped acme-app\n")


def test_drop_works_outside_a_project(lone, machine, tmp_path):
    setup = linked(unlinked="2026-11-01")
    [(code, out, _)] = run(lone, machine, tmp_path, [*DROP, "acme-app"], setup, where="elsewhere")
    assert (code, out) == (0, "dropped acme-app\n")


def test_drop_refuses_a_link_not_marked_in_the_words_of_python(lone, machine, tmp_path):
    [(code, out, err)] = run(lone, machine, tmp_path, [*DROP, "acme-app"], linked())
    assert (code, out) == (2, "")
    assert (
        err
        == "mem: acme-app is not marked unlinked; run mem projects unlink in its project first.\n"
    )


@pytest.mark.parametrize("slug", ["nothing", ""])
def test_drop_refuses_a_slug_the_store_lacks_in_the_words_of_python(slug, lone, machine, tmp_path):
    [(code, out, err)] = run(lone, machine, tmp_path, [*DROP, slug], linked())
    assert (code, out) == (2, "")
    assert err == f"mem: the store holds no linked project {slug}.\n"


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, setup=None, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    python = outcome([str(LAUNCHER)], machine, tmp_path / "m", calls, setup)
    relayed = outcome(beside, machine, tmp_path / "m", calls, setup)
    assert_same_outcomes([args], relayed[0], python[0])
    assert relayed[1:] == python[1:]
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = seen(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert seen(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def symlinked_file(work: Path) -> None:
    put(project_of(work) / ".memory" / "real.md", "x\n")
    (project_of(work) / ".memory" / "link.md").symlink_to("real.md")


def symlinked_memory_folder(work: Path) -> None:
    put(work / "home" / "elsewhere" / "x.md", "x\n")
    (project_of(work) / ".memory").symlink_to(work / "home" / "elsewhere", target_is_directory=True)


def memory_is_a_file(work: Path) -> None:
    put(project_of(work) / ".memory", "not a folder\n")


def symlink_in_store_folder(work: Path) -> None:
    put(work / "home" / "elsewhere" / "x.md", "x\n")
    (store_of(work) / "projects" / "acme-app" / "link.md").symlink_to(
        work / "home" / "elsewhere" / "x.md"
    )


def symlinked_folder(unlinked: bool) -> Callable[[Path], None]:
    """Setup: the store's folder of the project is a symlink to a real one."""
    extra = "  unlinked: 2026-11-01\n" if unlinked else ""

    def setup(work: Path) -> None:
        put(
            work / "home" / "elsewhere" / "mem-project.yaml",
            link_file(["github.com/acme/app"]) + extra,
        )
        (store_of(work) / "projects").mkdir(exist_ok=True)
        (store_of(work) / "projects" / "acme-app").symlink_to(
            work / "home" / "elsewhere", target_is_directory=True
        )

    return setup


def broken_link(work: Path) -> None:
    put(store_of(work) / "projects" / "bad" / "mem-project.yaml", "link: [1\n")


def no_marker(work: Path) -> None:
    (store_of(work) / "mem-store.yaml").unlink()


def other_remote(work: Path) -> None:
    subprocess.run(
        [
            "git",
            "-C",
            str(project_of(work)),
            "remote",
            "set-url",
            "origin",
            "https://github.com/else/where.git",
        ],
        check=True,
        capture_output=True,
    )


def unreadable_remotes(work: Path) -> None:
    """A repository configuration git cannot read: the remotes are unknown."""
    with (project_of(work) / ".git" / "config").open("a", encoding="utf-8", newline="\n") as handle:
        handle.write("[remote\n")


MARKED = "2026-11-01"
DEFERRED_ON_WINDOWS: dict = {}
NATIVE_REFUSALS = {
    "root-before-projects": (["--root", "nothing-here", *UNLINK], linked(), {}),
    "symlink-in-memory": (UNLINK, together(linked(), symlinked_file), {}),
    "memory-folder-is-a-symlink": (UNLINK, together(linked(), symlinked_memory_folder), {}),
    "symlink-in-store-folder": (UNLINK, together(linked(), symlink_in_store_folder), {}),
    "store-folder-is-a-symlink": (UNLINK, symlinked_folder(False), {}),
    "read-only-store": (UNLINK, together(linked(), no_marker), {}),
    "read-only-store-drop": (
        [*DROP, "acme-app"],
        together(linked(unlinked=MARKED), no_marker),
        {},
    ),
    "outside-a-project": (UNLINK, linked(), {"where": "elsewhere"}),
    "no-store": (UNLINK, None, {"env": {"MEM_STORE": "/nonexistent/store"}}),
    "remotes-git-cannot-read": (UNLINK, together(linked(), unreadable_remotes), {}),
    "registry-link-to-a-missing-folder": (UNLINK, flagged("old"), {}),
}
# Windows words the failed `mkdir` as a Win32 error: Python answers there
(DEFERRED_ON_WINDOWS if sys.platform == "win32" else NATIVE_REFUSALS)["memory-is-a-file"] = (
    UNLINK,
    together(linked(), memory_is_a_file),
    {},
)


DEFERRED = {
    **DEFERRED_ON_WINDOWS,
    "flag-the-repository-no-longer-fits": (UNLINK, together(linked(), other_remote), {}),
    "help": ([*UNLINK, "--help"], None, {}),
    "drop-without-value": (DROP, None, {}),
    "dash-value": ([*DROP, "-a"], None, {}),
    "extra-word": ([*UNLINK, "extra"], None, {}),
    "dropped-folder-is-a-symlink": ([*DROP, "acme-app"], symlinked_folder(True), {}),
    "unreadable-store-project": (UNLINK, together(linked(), broken_link), {}),
    "unreadable-store-project-drop": (
        [*DROP, "acme-app"],
        together(linked(unlinked=MARKED), broken_link),
        {},
    ),
}


@pytest.mark.parametrize(
    ("args", "setup"),
    [(UNLINK, linked()), ([*DROP, "acme-app"], linked(unlinked=MARKED))],
    ids=["unlink", "drop"],
)
def test_a_sandboxed_unlink_is_answered_as_python_answers(args, setup, lone, machine, tmp_path):
    run(lone, machine, tmp_path, args, setup, env={"MEM_SANDBOX": "1"})


def rooted(setup: Callable[[Path], None]) -> Callable[[Path], None]:
    """Setup: `--root ../other` names a second store holding the link; MEM_STORE names a first one that does not."""

    def prepare(work: Path) -> None:
        put(work / "home" / "other" / "mem-store.yaml", "format: 1\n")
        setup(work)
        shutil.copytree(store_of(work) / "projects", work / "home" / "other" / "projects")
        shutil.rmtree(store_of(work) / "projects")

    return prepare


@pytest.mark.parametrize(
    ("args", "setup"),
    [
        (["--root", "../other", *UNLINK], linked(**STORED)),
        (["--root", "../other", *DROP, "acme-app"], linked(unlinked=MARKED, **STORED)),
    ],
    ids=["unlink", "drop"],
)
def test_a_root_names_the_store_that_is_read_and_written(args, setup, lone, machine, tmp_path):
    [(code, _, err)] = run(lone, machine, tmp_path, args, rooted(setup))
    assert code == 0, err


@pytest.mark.parametrize(
    "args",
    [[*UNLINK, "--drop=acme-app"], [*UNLINK, "--dro", "x"], [*DROP, "a", "--drop", "acme-app"]],
    ids=["equals-form", "abbreviation", "repeated-drop"],
)
def test_an_abbreviated_option_or_an_equals_form_is_answered_as_python_answers(
    args, lone, machine, tmp_path
):
    run(lone, machine, tmp_path, args, linked(unlinked=MARKED))


@pytest.mark.parametrize("case", sorted(NATIVE_REFUSALS))
def test_a_refusal_of_python_is_answered_by_the_binary_alone(case, lone, machine, tmp_path):
    args, setup, options = NATIVE_REFUSALS[case]
    if case == "memory-is-a-file":
        call = Call(args, **options)
        answered(lone, machine, tmp_path, call, setup, 2, ".memory is not a folder")
        return
    run(lone, machine, tmp_path, args, setup, **options)


ANSWERED = {
    "memory-is-a-file": (2, ".memory is not a folder"),
    "dropped-folder-is-a-symlink": (2, "projects/acme-app is a symlink"),
    "flag-the-repository-no-longer-fits": (2, "no longer the linked project acme-app"),
    "unreadable-store-project-drop": (2, "mem-project.yaml under"),
    "unreadable-store-project": (2, "projects/bad/mem-project.yaml"),
}


@pytest.mark.parametrize("case", sorted(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, setup, options = DEFERRED[case]
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args, **options), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, setup, **options)
