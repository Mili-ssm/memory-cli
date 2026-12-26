"""Differential test of the native `mem projects link` against the Python launcher (Task 12k of the Rust port plan).

One machine (a git project with an `origin`, a store, a data folder) is built once; each case resets a copy, runs the
command through `mem-py`, resets again and runs the Rust binary. Compared: exit code, stdout, stderr and every file and
folder of the machine (the `mem-project.yaml` files as the canonical form of what they load to, because the YAML
emitter is not byte-for-byte PyYAML's; `projects.json` as bytes). The native cases run a binary with no `mem-py` beside
it, so a deferral fails them; the deferral cases show the binary changes nothing and hands the call over. The settings
file of the project (`mem-project.yaml`) is merged natively when it brings only whole-number `lifetimes`; its cases
compare the file as bytes. Not native: settings Python writes that this port does not (another value, text
it cannot parse), settings in the store, a link Python resolves by writing, a name that is not printable ASCII, unreadable store projects, `=` forms, abbreviations and `--help`.
Refusals of Python's (a store it refuses, no project, a symlink, a tracked `.memory/`, a name or link too large) are
answered natively.
"""

from __future__ import annotations

import json
import shutil
import subprocess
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

LINK = ["projects", "link"]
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
    return build(tmp_path_factory.mktemp("projects-link-cli"))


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


# --- what the link writes ------------------------------------------------------------------------------------------


def test_a_project_without_memories_is_linked_by_its_remote(lone, machine, tmp_path):
    [(code, out, err)] = run(lone, machine, tmp_path, LINK)
    assert code == 0, err
    assert out.replace("\\", "/").startswith(  # Windows prints its own separator
        "linked acme-app\tWORK/home/store/projects/acme-app\nmoved 0, identical 0"
    )


def test_the_files_of_the_project_move_into_the_store(lone, machine, tmp_path):
    setup = local(**{
        "a.md": MEMORY.format("A"),
        "b.md": MEMORY.format("B"),
        "syntheses__s.md": "synthesis\n",
        "workspace.toml": "parents = false\n",
        ".curation-log": "{}\n",
    })
    [(code, out, _)] = run(lone, machine, tmp_path, LINK, setup)
    assert code == 0 and "moved 5, identical 0, renamed 0, left behind 0" in out


def test_files_the_store_holds_are_skipped_renamed_or_left(lone, machine, tmp_path):
    setup = together(
        local(**{
            "same.md": "same\n",
            "clash.md": "mine\n",
            "workspace.toml": "mine = 1\n",
            "notes.txt": "not a store file\n",
            ".gitignore": "x\n",
            "syntheses__deep__t.md": "deep\n",
        }),
        in_store("projects/acme-app/same.md", "same\n"),
        in_store("projects/acme-app/clash.md", "theirs\n"),
        in_store("projects/acme-app/clash-2.md", "theirs 2\n"),
        in_store("projects/acme-app/workspace.toml", "theirs = 1\n"),
        in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"])),
        flagged("acme-app"),
    )
    [(code, out, err)] = run(lone, machine, tmp_path, LINK, setup)
    assert code == 0, err
    assert out.startswith("updated acme-app") and "renamed\tclash.md\tclash-3.md" in out
    assert "left behind: workspace.toml differs" in err and "notes.txt is not a file" in err


def test_a_large_file_is_left_behind(lone, machine, tmp_path):
    setup = local(**{"big.md": "x" * (1024 * 1024 + 1), "small.md": "y\n"})
    [(code, out, err)] = run(lone, machine, tmp_path, LINK, setup)
    assert code == 0 and "left behind 1" in out and "is larger than 1024 KiB" in err


@pytest.mark.parametrize(
    "extra",
    [
        ["--name", "Big_App 2"],
        ["--name", "plain"],
        ["--alias", "Foo", "--alias", "foo", "--alias", "Bar"],
        ["--add-remote", "git@github.com:acme/extra.git"],
        [
            "--add-remote",
            "https://user:tok@gitlab.com/o/r.git",
            "--add-remote",
            "https://github.com/acme/app",
        ],
        ["--name", "n", "--alias", "a b", "--add-remote", "https://example.org/x/y"],
        ["--alias", "yes", "--alias", "123", "--alias", "a: b", "--name", "null"],
        ["--name=x"],
        ["--nam", "x"],
        ["--name", "a", "--name", "b"],
    ],
    ids=[
        "name-dashed",
        "name",
        "aliases",
        "remote",
        "remotes",
        "all",
        "quoted-text",
        "equals-form",
        "abbreviation",
        "repeated-name",
    ],
)
def test_every_option_is_written_as_python_does(extra, lone, machine, tmp_path):
    [(code, _, err)] = run(lone, machine, tmp_path, [*LINK, *extra], local(**{"a.md": "a\n"}))
    assert code == 0, err


def test_a_link_with_the_next_free_slug_when_another_project_holds_the_first(
    lone, machine, tmp_path
):
    taken = in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/other/thing"]))
    [(code, out, _)] = run(lone, machine, tmp_path, LINK, taken)
    assert code == 0 and out.startswith("linked acme-app-2\t")


def test_a_second_run_updates_the_link(lone, machine, tmp_path):
    calls = [
        LINK,
        [*LINK, "--alias", "x"],
        [*LINK, "--name", "renamed", "--add-remote", "https://a.io/b/c"],
    ]
    results = run(lone, machine, tmp_path, calls, local(**{"a.md": "a\n"}))
    assert [out.split()[0] for _, out, _ in results] == ["linked", "updated", "updated"]


def test_a_link_marked_unlinked_is_taken_up_again(lone, machine, tmp_path):
    old = link_file(["github.com/acme/app"]) + "  unlinked: 2026-11-01\n"
    [(code, out, _)] = run(
        lone, machine, tmp_path, LINK, in_store("projects/old-name/mem-project.yaml", old)
    )
    assert code == 0 and out.startswith("linked old-name\t")


def test_a_project_without_a_remote_is_named_after_its_folder(lone, machine, tmp_path):
    def no_remote(work: Path) -> None:
        subprocess.run(
            ["git", "-C", str(project_of(work)), "remote", "remove", "origin"],
            check=True,
            capture_output=True,
        )

    [(code, out, _)] = run(lone, machine, tmp_path, LINK, no_remote)
    assert code == 0 and out.startswith("linked proj\t")


def flagged(slug: str) -> Callable[[Path], None]:
    """Setup: this machine's registry says the project is linked to `slug`."""

    def setup(work: Path) -> None:
        entry = f'{{\n  "mine": {{\n    "path": {json.dumps(str(project_of(work)))},\n    "seen": "2026-11-01",\n    "link": "{slug}"\n  }}\n}}\n'
        put(work / "home" / "data" / "projects.json", entry)

    return setup


REGISTRIES = {
    "other-project": '{\n  "elsewhere": {\n    "path": "/nowhere",\n    "seen": "2026-11-01"\n  }\n}\n',
    "registered": '{\n  "mine": {\n    "path": "WORK/home/proj",\n    "seen": "2026-11-01"\n  }\n}\n',
    "empty": "{}\n",
}


@pytest.mark.parametrize("case", sorted(REGISTRIES))
def test_the_registry_is_written_as_python_does(case, lone, machine, tmp_path):
    def registry(work: Path) -> None:
        put(
            work / "home" / "data" / "projects.json",
            REGISTRIES[case].replace("WORK", json.dumps(str(work))[1:-1]),
        )

    run(lone, machine, tmp_path, LINK, registry)


FOUND = in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"]))


REGISTERED = {
    "registry-without-the-project": REGISTRIES["other-project"],
    "project-registered-without-a-link": REGISTRIES["registered"],
    "empty-registry": REGISTRIES["empty"],
    "nested-values-kept": '{\n  "elsewhere": {\n    "path": "/nowhere",\n    "seen": "2026-11-01",\n    "n": [1, {"a": null}],\n    "f": -0.0\n  }\n}\n',
}


@pytest.mark.parametrize("case", sorted(REGISTERED))
def test_a_link_found_by_remote_is_recorded_in_the_registry_as_python_records_it(
    case, lone, machine, tmp_path
):
    """Python flags the project in the registry while it resolves the link, before the move."""

    def registry(work: Path) -> None:
        FOUND(work)
        put(
            work / "home" / "data" / "projects.json",
            REGISTERED[case].replace("WORK", json.dumps(str(work))[1:-1]),
        )

    [(code, out, _)] = run(lone, machine, tmp_path, LINK, registry)
    assert code == 0 and out.startswith("updated acme-app\t")


def test_a_link_found_by_remote_with_no_registry_is_recorded(lone, machine, tmp_path):
    [(code, out, _)] = run(lone, machine, tmp_path, LINK, FOUND)
    assert code == 0 and out.startswith("updated acme-app\t")


def test_the_flag_is_written_before_a_refusal_that_follows_it(lone, machine, tmp_path):
    """A name over 200 bytes is refused after the resolution: the registry already holds the flag."""
    setup = together(FOUND, local(**{"x" * 201 + ".md": "x\n"}))
    [(code, _, err)] = run(lone, machine, tmp_path, LINK, setup)
    assert code == 2 and "longer than" in err


def test_tracked_memories_of_a_project_found_by_remote_move_as_a_linked_project_does(
    lone, machine, tmp_path
):
    """The guard asks where the memories are, which records the link: they are in the store, not the repository."""
    setup = together(FOUND, tracked_memory)
    [(code, out, _)] = run(lone, machine, tmp_path, LINK, setup)
    assert code == 0 and out.startswith("updated acme-app\t")


def test_a_registry_flag_naming_a_folder_the_store_lacks_is_refused_as_python_refuses(
    lone, machine, tmp_path
):
    [(code, _, err)] = run(lone, machine, tmp_path, LINK, flagged("old"))
    assert code == 1 and "linked to old (the registry) but the store holds no folder" in err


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
    before, routing = seen(work), routing_of(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert seen(work) == before, "the binary wrote before it deferred"
    assert routing_of(work) == routing, (
        "the binary changed the clone of the store before it deferred"
    )
    assert handed_over(args, code, err)


def git_store(work: Path) -> None:
    subprocess.run(
        ["git", "-C", str(store_of(work)), "init", "-q"], check=True, capture_output=True
    )


def config_locked(work: Path) -> None:
    put(store_of(work) / ".git" / "config.lock", "")


def non_utf8_attributes(work: Path) -> None:
    git_store(work)
    put(store_of(work) / ".git" / "info" / "attributes", b"\xff\xfe\n")


def symlinked_file(work: Path) -> None:
    put(project_of(work) / ".memory" / "real.md", "x\n")
    (project_of(work) / ".memory" / "link.md").symlink_to("real.md")


def tracked_memory(work: Path) -> None:
    put(project_of(work) / ".memory" / "t.md", "x\n")
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-C", str(project_of(work))]
    subprocess.run([*git, "add", "-f", ".memory/t.md"], check=True, capture_output=True)
    subprocess.run([*git, "commit", "-q", "-m", "t"], check=True, capture_output=True)


def symlinked_memory_folder(work: Path) -> None:
    put(work / "home" / "elsewhere" / "x.md", "x\n")
    (project_of(work) / ".memory").symlink_to(work / "home" / "elsewhere", target_is_directory=True)


def symlinked_store_folder(work: Path) -> None:
    put(project_of(work) / ".memory" / "a.md", "x\n")
    put(work / "home" / "elsewhere" / "x.md", "x\n")
    (store_of(work) / "projects").mkdir(exist_ok=True)
    (store_of(work) / "projects" / "acme-app").symlink_to(
        work / "home" / "elsewhere", target_is_directory=True
    )


def deleted_tracked_memory(work: Path) -> None:
    tracked_memory(work)
    (project_of(work) / ".memory" / "t.md").unlink()


def broken_link(work: Path) -> None:
    put(store_of(work) / "projects" / "bad" / "mem-project.yaml", "link: [1\n")


def unreadable_remotes(work: Path) -> None:
    """A repository configuration git cannot read: the remotes are unknown."""
    with (project_of(work) / ".git" / "config").open("a", encoding="utf-8", newline="\n") as handle:
        handle.write("[remote\n")


def no_marker(work: Path) -> None:
    (store_of(work) / "mem-store.yaml").unlink()


NATIVE_REFUSALS = {
    "root-before-projects": (["--root", "nothing-here", *LINK], None, {}),
    "name-over-200-bytes": (LINK, local(**{"x" * 201 + ".md": "x\n"}), {}),
    "link-too-large": (
        [*LINK, *[a for n in range(300) for a in ("--alias", f"alias-number-{n:04d}")]],
        None,
        {},
    ),
    "not-a-remote": ([*LINK, "--add-remote", "/local/path"], None, {}),
    "symlink-in-memory": (LINK, symlinked_file, {}),
    "tracked-memory": (LINK, tracked_memory, {}),
    "empty-memory-with-deleted-tracked-file": (LINK, deleted_tracked_memory, {}),
    "memory-folder-is-a-symlink": (LINK, symlinked_memory_folder, {}),
    "store-folder-is-a-symlink": (LINK, symlinked_store_folder, {}),
    "read-only-store": (LINK, no_marker, {}),
    "outside-a-project": (LINK, None, {"where": "elsewhere"}),
    "no-store": (LINK, None, {"env": {"MEM_STORE": "/nonexistent/store"}}),
    "temporary-file-of-a-killed-move": (LINK, None, {}),
    "remotes-git-cannot-read": (LINK, unreadable_remotes, {}),
}


DEFERRED = {
    "help": ([*LINK, "--help"], None, {}),
    "dash-value": ([*LINK, "--name", "-a"], None, {}),
    "extra-word": ([*LINK, "extra"], None, {}),
    "unicode-name": ([*LINK, "--name", "café"], None, {}),
    "empty-alias": ([*LINK, "--alias", ""], None, {}),
    # `1 == 1.0` in Python: the port does not compare numbers of different types
    "store-and-project-settings-of-different-number-types": (
        LINK,
        together(
            in_store(
                "projects/acme-app/mem-project.yaml",
                link_file(["github.com/acme/app"], "lifetimes: {a: 1}\n"),
            ),
            local(**{"mem-project.yaml": "lifetimes: {a: 1.0}\n"}),
        ),
        {},
    ),
    "store-settings-with-a-list": (
        LINK,
        in_store(
            "projects/acme-app/mem-project.yaml",
            link_file(["github.com/acme/app"], "lifetimes: {a: [1]}\n"),
        ),
        {},
    ),
    "unreadable-store-project": (LINK, broken_link, {}),
    # Python's `read_text` raises on the attributes: its answer is its own
    "git-store-with-attributes-that-are-not-utf8": (LINK, non_utf8_attributes, {}),
    # nothing tells the port whether Python could register the driver
    "git-store-without-git-on-the-path": (
        LINK,
        git_store,
        {"env": {"MEM_PROJECT": "ROOT/home/proj", "PATH": "ROOT/nobin"}},
    ),
}


def raw_run(lone, machine, tmp_path, args, setup=None):
    """`run` comparing every file as bytes, the settings files included."""

    def outcome_bytes(command):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        return execute(command, machine, work, [Call(args)]), snapshot(work)

    python = outcome_bytes([str(LAUNCHER)])
    native = outcome_bytes(lone)
    assert native == python
    return python


STORE_LINK = in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"]))
FLAGGED = together(STORE_LINK, flagged("acme-app"))

SETTINGS = {
    "lifetimes": "lifetimes: {forget_after: 12}\n",
    "lifetimes-block-several": "lifetimes:\n  forget_after: 12\n  keep_for: -3\n  more: +4\n",
    "lifetimes-radix-and-underscores": "lifetimes: {a: 0x10, b: 1_0, c: 0b11, d: 012}\n",
    "lifetimes-duplicate-key": "lifetimes: {a: 1}\nlifetimes: {a: 2}\n",
    "lifetimes-comment": "# mine\nlifetimes: {forget_after: 7}  # days\n",
    "lifetimes-big-number": "lifetimes: {forget_after: 123456789012345678901234567890}\n",
    "other-keys-dropped": "notes: x\nlifetimes: {forget_after: 3}\nzed: [1, 2]\n",
    "link-key-dropped": "link: {remotes: [github.com/evil/x]}\nlifetimes: {forget_after: 3}\n",
    "only-other-keys": "notes: x\nzed: 1\n",
    "only-link": "link: {remotes: [x]}\n",
    "empty-mapping": "{}\n",
    "empty-file": "",
    "comment-only": "# nothing\n",
    "a-list": "- lifetimes\n",
    "a-scalar": "just text\n",
    "over-4-kib": "# " + "x" * 5000 + "\nlifetimes: {forget_after: 1}\n",
    "not-utf-8": b"lifetimes: {a: \xff}\n",
    "too-large-to-link": f"lifetimes: {{forget_after: {'1' * 4000}}}\n",
    # YAML 1.1 forms PyYAML reads as whole numbers (80 and 1)
    "lifetimes-float": "lifetimes: {forget_after: 1.5}\n",
    "lifetimes-text-value": "lifetimes: {a: 0o7}\n",
    "lifetimes-unparsed": "a: [1\n",
    # PyYAML reads these as a bool, None and text: not whole numbers
    "lifetimes-bool": "lifetimes: {a: yes}\n",
    "lifetimes-null": "lifetimes: {a: ~}\n",
    "lifetimes-quoted-number": 'lifetimes: {a: "1"}\n',
    "lifetimes-sexagesimal": "lifetimes: {a: 1:20}\n",
    "lifetimes-explicit-int-tag": "lifetimes: {a: !!int '1'}\n",
}


@pytest.mark.parametrize("settings", sorted(SETTINGS))
@pytest.mark.parametrize("store", [None, FLAGGED], ids=["new-folder", "store-link-exists"])
def test_the_settings_file_of_the_project_is_merged_as_python_merges_it(
    settings, store, lone, machine, tmp_path
):
    project = local(**{"a.md": "a\n"})
    project_file = SETTINGS[settings]

    def put_settings(work: Path) -> None:
        put(project_of(work) / ".memory" / "mem-project.yaml", project_file)

    setup = together(*([store] if store else []), project, put_settings)
    (call, _) = raw_run(lone, machine, tmp_path, LINK, setup)
    assert call[0][0] in {0, 2}, call


STORE_SETTINGS = {
    "store-only": ("lifetimes: {forget_after: 12}\n", ""),
    "same-value": ("lifetimes: {forget_after: 12}\n", "lifetimes: {forget_after: 12}\n"),
    "other-value": ("lifetimes: {forget_after: 12}\n", "lifetimes: {forget_after: 7}\n"),
    "other-keys-too": (
        "only_store: 1\nlifetimes: {forget_after: 30, keep: 2}\n",
        "# mine\nlifetimes: {forget_after: 7}\nonly_local: 2\n",
    ),
    "added-after-the-link": ("only_store: x\n", "lifetimes: {forget_after: 7}\n"),
    "scalar-kinds": (
        "lifetimes: {a: 1.5, b: yes, c: ~, d: '1'}\n",
        "lifetimes: {a: 1.5, b: no, c: ~, d: 1}\n",
    ),
    "link-between": ("", "lifetimes: {forget_after: 7}\n"),
}


@pytest.mark.parametrize("case", sorted(STORE_SETTINGS))
def test_a_store_file_with_settings_is_merged_and_kept_as_python_does(
    case, lone, machine, tmp_path
):
    held, brought = STORE_SETTINGS[case]
    text = link_file(["github.com/acme/app"], held)
    if case == "added-after-the-link":
        text = link_file(["github.com/acme/app"]) + held
    if case == "link-between":
        text = "a_key: 1\n" + link_file(["github.com/acme/app"]) + "lifetimes: {forget_after: 3}\n"
    setup = together(
        in_store("projects/acme-app/mem-project.yaml", text),
        flagged("acme-app"),
        local(**{"a.md": "a\n", "mem-project.yaml": brought}),
    )
    (call, _) = raw_run(lone, machine, tmp_path, LINK, setup)
    assert call[0][0] in {0, 2}, call


def attributes_of(lines: list[str]) -> Callable[[Path], None]:
    """Setup: the store clone's attributes file with these lines."""

    def setup(work: Path) -> None:
        put(store_of(work) / ".git" / "info" / "attributes", "".join(f"{ln}\n" for ln in lines))

    return setup


def routing_of(work: Path) -> dict[str, str | None]:
    """What the link registers in the store clone: the attributes and the driver name exactly, the driver down to
    the call it names (it holds the running binary's path, the interpreter's for Python)."""

    def value(*args: str) -> str | None:
        done = subprocess.run(
            ["git", "-C", str(store_of(work)), "config", "--local", "--get", *args],
            capture_output=True,
            text=True,
            check=False,
        )
        return done.stdout.strip() if done.returncode == 0 else None

    driver = value("merge.mem-memory.driver")
    attributes = store_of(work) / ".git" / "info" / "attributes"
    tail = None
    if driver is not None:
        # the prefix differs on purpose (Rust registers its own binary, Python its interpreter): compare the tail
        assert "history merge-file" in driver, driver
        tail = driver[driver.find("history merge-file") :]
    return {
        "attributes": attributes.read_bytes().decode("utf-8", "surrogateescape")
        if attributes.is_file()
        else None,
        "name": value("merge.mem-memory.name"),
        "driver": tail,
    }


MEMORIES = "memories/*.md merge=mem-memory"
PROJECTS = "projects/*/*.md merge=mem-memory"

GIT_STORES = {
    "plain": (git_store, None),
    "attributes-of-the-memories-only": (together(git_store, attributes_of([MEMORIES])), None),
    "attributes-with-other-lines": (
        together(git_store, attributes_of(["*.md text", PROJECTS])),
        None,
    ),
    "projects-already-routed": (together(git_store, attributes_of([MEMORIES, PROJECTS])), None),
    "files-move": (together(git_store, local(**{"a.md": MEMORY.format("A")})), None),
    "link-exists": (together(git_store, FLAGGED), None),
    # Python raises from `_linked_record` after the driver without `.memory/`, from the guard before it with
    # `.memory/`: either way the driver is registered first, and the refusal follows
    # git cannot lock the clone's configuration: the driver is not set, Python suppresses it and refuses
    "config-locked": (together(git_store, config_locked), 2),
    "unreachable-without-memories": (together(git_store, flagged("old")), 1),
    "unreachable-with-memories": (together(git_store, flagged("old"), local(**{"a.md": "a\n"})), 1),
}


@pytest.mark.parametrize("case", sorted(GIT_STORES))
def test_a_git_store_gets_its_merge_driver_as_python_sets_it(case, lone, machine, tmp_path):
    setup, code = GIT_STORES[case]
    calls = [Call(LINK)]
    work = tmp_path / "m"
    python = outcome([str(LAUNCHER)], machine, work, calls, setup)
    python_routing = routing_of(work)
    native = outcome(lone, machine, work, calls, setup)
    assert native == python
    assert routing_of(work) == python_routing
    if code is None:
        assert python[0][0][0] == 0, python[0]
    else:
        assert python[0][0][0] == code


def test_a_sandboxed_link_is_answered_as_python_answers(lone, machine, tmp_path):
    run(lone, machine, tmp_path, LINK, env={"MEM_SANDBOX": "1"})


def other_store(work: Path) -> None:
    """The store `--root ../other` names (MEM_STORE keeps naming the first)."""
    put(work / "home" / "other" / "mem-store.yaml", "format: 1\n")


def decoy_link(work: Path) -> None:
    """The first store holds a live link by remote: a read of it instead of the `--root` store answers 'updated'."""
    put(
        store_of(work) / "projects" / "acme-app" / "mem-project.yaml",
        link_file(["github.com/acme/app"]),
    )


ROOTED = ["--root", "../other", *LINK]


@pytest.mark.parametrize(
    "setup",
    [
        together(other_store, decoy_link),
        together(other_store, local(**{"a.md": MEMORY.format("A")})),
    ],
    ids=["link-read-from-the-root-store", "files-move-into-the-root-store"],
)
def test_a_root_names_the_store_the_link_is_read_from_and_written_to(
    setup, lone, machine, tmp_path
):
    [(code, out, err)] = run(lone, machine, tmp_path, ROOTED, setup)
    assert code == 0, err
    assert out.replace("\\", "/").startswith("linked acme-app\t../other/projects/acme-app")


@pytest.mark.parametrize("case", sorted(NATIVE_REFUSALS))
def test_a_refusal_of_python_is_answered_by_the_binary_alone(case, lone, machine, tmp_path):
    args, setup, options = NATIVE_REFUSALS[case]
    if case == "temporary-file-of-a-killed-move":
        setup = together(
            in_store("projects/acme-app/mem-project.yaml", link_file(["github.com/acme/app"])),
            in_store("projects/acme-app/x.md.mem-move.tmp", "x"),
            in_store("projects/acme-app/old.md", "old\n"),
            local(**{"a.md": "a\n"}),
            flagged("acme-app"),
        )
    run(lone, machine, tmp_path, args, setup, **options)


ANSWERED = {
    "empty-alias": (
        0,
        "linked acme-app",
        {"home/store/projects/acme-app/mem-project.yaml": "github.com/acme/app"},
    ),
    "git-store-with-attributes-that-are-not-utf8": (2, "is not UTF-8"),
    "git-store-without-git-on-the-path": (2, "the merge driver cannot be registered"),
    "store-and-project-settings-of-different-number-types": (2, "lifetimes"),
    "store-settings-with-a-list": (2, "mem-project.yaml holds settings that cannot be rewritten"),
    "unicode-name": (
        0,
        "linked caf",
        {"home/store/projects/caf/mem-project.yaml": "github.com/acme/app"},
    ),
    "unreadable-store-project": (2, "projects/bad/mem-project.yaml"),
}


@pytest.mark.parametrize("case", sorted(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, setup, options = DEFERRED[case]
    # `ROOT` is the machine's folder, which `environment` moves to each copy
    env = {k: v.replace("ROOT", str(machine.root)) for k, v in options.get("env", {}).items()}
    options = {**options, "env": env} if env else options
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args, **options), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, setup, **options)
