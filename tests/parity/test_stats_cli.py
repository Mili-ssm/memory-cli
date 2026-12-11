"""Differential test of the native `mem stats` against the Python launcher (Task 12st of the Rust port plan).

One machine (a project, a store with `mem-store.yaml`, a data folder) is built once; each case sets up a copy, runs the
command through `mem-py` and through the Rust binary, and compares exit code, stdout, stderr and every file. The
native cases run a binary whose installation stub (`mem-py`) exits 97, so a deferral shows as that exit code; the
deferral cases check that the binary wrote nothing (files and folders as before) and handed the call over.

Native: the default counts and `--orphans [PATH...]` (`--orphans` on POSIX only). Python's: `--help` (clap words it differently), `PATH` without `--orphans` (argparse prints
the usage of `mem`), abbreviations and `=` forms, the sandbox, protocol and clock environments, a store that is not a
folder or whose path pathlib would write differently (on Windows, any `/`), a synthesis or a topics file Python words an error for.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from typing import TYPE_CHECKING, NamedTuple

import memory_cli
import pytest
from parity.rules_store import day, write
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
from support.paths import FIXTURE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

DEFERRED = 97  # the exit code of the stub `mem-py` beside the binary
orphans_native = pytest.mark.skipif(
    os.name == "nt",
    reason="`stats --orphans` goes to Python on Windows, which words hub paths its own way",
)
STUB_SOURCE = f"fn main() {{ std::process::exit({DEFERRED}); }}\n"


class Install(NamedTuple):
    """A wheel-style installation: POSIX `bin/{mem,mem-py,python}` over `lib/python3.99/site-packages/memory_cli`,
    Windows a venv (`Scripts/{mem,mem-py,python}.exe`, `pyvenv.cfg`, `Lib/site-packages/memory_cli`)."""

    mem: list[str]
    site: Path


# in the platform's spelling: on Windows the binary hands a root written with `/` to Python, which prints it with `\`
RELATIVE_STORE = os.path.join("..", "store")


def build_install(root: Path, binary: Path) -> Install:
    """`mem-py` exits 97, so a call the binary hands over shows as that exit code."""
    if os.name == "nt":
        scripts, site = root / "Scripts", root / "Lib" / "site-packages"
        scripts.mkdir(parents=True)
        (root / "pyvenv.cfg").write_text("include-system-site-packages = false\n", encoding="utf-8")
        shutil.copy2(binary, scripts / "mem.exe")
        stub = compile_stub(root, scripts / "mem-py.exe")
        shutil.copy2(stub, scripts / "python.exe")  # the binary only needs the interpreter to exist
        mem = scripts / "mem.exe"
    else:
        (root / "bin").mkdir(parents=True)
        python = root / "bin" / "python"
        python.symlink_to("/bin/sh")
        launcher = root / "bin" / "mem-py"
        launcher.write_text(f"#!{python}\nexit {DEFERRED}\n")
        launcher.chmod(0o755)
        shutil.copy2(binary, root / "bin" / "mem")
        site = root / "lib" / "python3.99" / "site-packages"
        mem = root / "bin" / "mem"
    shutil.copytree(
        os.path.dirname(memory_cli.__file__),
        site / "memory_cli",
        ignore=shutil.ignore_patterns("__pycache__"),
    )
    return Install([str(mem)], site)


def compile_stub(work: Path, target: Path) -> Path:
    """A real executable that exits 97 (Windows cannot run a script as `mem-py.exe`), built with the `rustc` on `PATH`."""
    rustc = shutil.which("rustc")
    if rustc is None:
        pytest.skip("no rustc to build the stub mem-py.exe")
    source = work / "stub.rs"
    source.write_text(STUB_SOURCE, encoding="utf-8")
    subprocess.run([rustc, "-o", str(target), str(source)], check=True, capture_output=True)
    return target


@pytest.fixture(scope="module")
def installed(mem_binary, tmp_path_factory) -> Install:
    return build_install(tmp_path_factory.mktemp("stats-install"), mem_binary)


@pytest.fixture(scope="module")
def native(installed) -> list[str]:
    return installed.mem


@pytest.fixture(scope="module")
def machine(installed, tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("stats-cli"))
    machine.env = pinned_env(machine) | {"PYTHONPATH": str(installed.site)}
    init_project(machine)
    (machine.store / "memories").mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    return machine


def fields(claim: str, **extra: object) -> dict[str, object]:
    base: dict[str, object] = {"kind": "lesson", "claim": claim, "created": day(-5), "observed": 2}
    return base | {"status": "active"} | extra


def store(work: Path) -> Path:
    return work / "home" / "store"


def notes(work: Path) -> None:
    shutil.copytree(FIXTURE, store(work), dirs_exist_ok=True)


def memories(work: Path) -> None:
    project = work / "home" / "proj" / ".memory"
    write(project, "plain", **fields("A plain lesson"))
    write(project, "cold", **fields("Ended a month ago", valid_until=day(-30)))
    write(project, "refuted", **fields("A refuted claim", status="refuted", refuted=day(-4)))
    write(project, "unreadable", kind="lesson")
    memories_folder = store(work) / "memories"
    write(memories_folder, "g-plain", **fields("A global lesson"))
    write(memories_folder, "g-forgotten", **fields("A global one", status="forgotten"))
    write(
        memories_folder,
        "g-quarantined",
        **fields("Not corroborated", origin="transcript", sources=["session s9"]),
    )


def both(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def put(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def usage_log(content: bytes | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        log = work / "home" / "data" / "usage" / "log.jsonl"
        if content is None:
            log.mkdir(parents=True)  # a log that cannot be read counts none
        else:
            log.parent.mkdir(parents=True)
            log.write_bytes(content)

    return setup


NOTE = (
    "---\nclaim: A claim\ntopics: [computing]\nconfidence: low\nlevel: basic\norigin: experience\n"
    "updated: 2026-11-07\n---\n\n## Claim\n\nx {links}\n"
)
SYNTHESIS = (
    "---\ntitle: One\ntopics: [computing]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n"
    "## Summary\n\nShort.\n\n## Part A\n\nIt works. [N](../knowledge/computing/attention-replaces-recurrence.md)\n\n"
    "Sources: [N](../knowledge/computing/attention-replaces-recurrence.md)\n\n## Part B\n\nPlain.\n"
)

COUNTS = {
    "empty": None,
    "notes": notes,
    "memories": memories,
    "notes-and-memories": both(notes, memories),
    "an-orphan-and-a-linked-note": both(
        notes,
        put("knowledge/computing/loner.md", NOTE.format(links="")),
        put("knowledge/biology/linker.md", NOTE.format(links="[a](../computing/loner.md)")),
    ),
    "links-in-code-and-folders-and-self": both(
        notes,
        put(
            "knowledge/computing/a.md",
            NOTE.format(links="[self](a.md) `[b](b.md)` [dir](../../research)"),
        ),
        put("knowledge/computing/b.md", NOTE.format(links="[gone](nowhere.md) [c](<c d.md>)")),
        put("knowledge/computing/c d.md", NOTE.format(links="")),
        put("docs/page.md", "[b](../knowledge/computing/b.md)\n"),
    ),
    "syntheses": both(notes, put("syntheses/one.md", SYNTHESIS)),
    "unreadable-and-odd-notes": both(
        notes,
        put("knowledge/computing/no-frontmatter.md", "just text, ünïcode ✓\n"),
        put("knowledge/computing/crlf.md", NOTE.format(links="").replace("\n", "\r\n")),
    ),
    "topics-missing": both(notes, lambda work: (store(work) / "topics.yaml").unlink()),
    "topics-not-a-mapping": both(notes, put("topics.yaml", "- a\n- b\n")),
    "topics-not-utf8": both(notes, put("topics.yaml", b"a: \xff\n")),
    "usage-log": both(notes, usage_log(b'{"a": 1}\n{"b": 2}\n{"c": 3}')),
    "usage-log-empty": usage_log(b""),
    "usage-log-unreadable": usage_log(None),
}


@pytest.mark.parametrize("name", list(COUNTS))
def test_the_counts_are_what_python_prints(name, native, machine, tmp_path):
    [(code, out, err)] = compare(native, machine, tmp_path, [Call(["stats"])], COUNTS[name])
    assert (code, err) == (0, "")
    assert out.startswith(f"store: {os.path.join('WORK', 'home', 'store')} (from MEM_STORE)\n")


def test_the_memory_line_counts_live_dead_and_quarantined(native, machine, tmp_path):
    [(_, out, _)] = compare(native, machine, tmp_path, [Call(["stats"])], both(notes, memories))
    assert "memories: 1 live project, 1 live global (4 dead)\n" in out


@pytest.mark.parametrize(
    ("args", "where"),
    [
        (["--root", RELATIVE_STORE, "stats"], "project"),
        (["stats"], "elsewhere"),
        ([f"--root={RELATIVE_STORE}", "stats"], "project"),
    ],
    ids=["root-option", "outside-a-project", "root-joined"],
)
def test_where_the_call_comes_from_does_not_change_the_text(args, where, native, machine, tmp_path):
    calls = [Call(args, where=where)]
    [(code, out, _)] = compare(native, machine, tmp_path, calls, both(notes, memories))
    assert code == 0
    assert "(from --root)" in out or "(from MEM_STORE)" in out


ORPHAN_ARGS = {
    "all": ["stats", "--orphans"],
    "a-folder": ["stats", "--orphans", "knowledge"],
    "two-paths": ["stats", "--orphans", "knowledge/computing/loner.md", "literature"],
    "paths-before-the-flag": ["stats", "knowledge", "--orphans"],
    "the-store": ["stats", "--orphans", "."],
    "a-missing-path": ["stats", "--orphans", "nowhere"],
    "outside-the-hub": ["stats", "--orphans", "/"],
}


@orphans_native
@pytest.mark.parametrize("name", list(ORPHAN_ARGS))
def test_the_orphans_are_what_python_prints(name, native, machine, tmp_path):
    setup = both(
        *[COUNTS["links-in-code-and-folders-and-self"]],
        put("knowledge/computing/loner.md", NOTE.format(links="")),
    )
    [(code, out, err)] = compare(native, machine, tmp_path, [Call(ORPHAN_ARGS[name])], setup)
    assert code == (2 if name in {"a-missing-path", "outside-the-hub"} else 0)
    assert (code == 2) == err.startswith("mem: no such file or folder in the hub")
    assert code == 0 or not out


@pytest.mark.parametrize(
    "args",
    [pytest.param(["stats", "--orphans"], marks=orphans_native), ["stats"]],
    ids=["orphans", "counts"],
)
def test_a_relative_root_compares_links_as_python_does(args, native, machine, tmp_path):
    # from `docs/` the link climbs out of the store and back in: the unresolved root keeps the `..`, abspath would not
    setup = both(
        notes,
        put("docs/page.md", "[b](../../../home/store/knowledge/computing/b.md)\n"),
        put("knowledge/computing/b.md", NOTE.format(links="")),
    )
    calls = [Call(["--root", RELATIVE_STORE, *args], where="project")]
    [(code, out, err)] = compare(native, machine, tmp_path, calls, setup)
    assert (code, err) == (0, "")
    if "--orphans" in args:
        assert "knowledge/computing/b.md\n" in out


def lone_run(command, machine, tmp_path, args, setup=None, **env):
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    return execute(command, machine, work, [Call(args, env=env)])[0], work


DEFERRALS = {
    "help": (["stats", "--help"], {}, None),
    "short-help": (["stats", "-h"], {}, None),
    "path-without-orphans": (["stats", "a"], {}, None),
    "path-on-both-sides": (["stats", "a", "--orphans", "b"], {}, notes),
    "abbreviation": (["stats", "--orph"], {}, notes),
    "joined-value": (["stats", "--orphans=1"], {}, notes),
    "unknown-option": (["stats", "--bogus"], {}, notes),
    "sandbox": (["stats"], {"MEM_SANDBOX": "1"}, notes),
    "store-missing": (["stats"], {"MEM_STORE": "WORK/home/nothing"}, None),
    "store-with-a-trailing-slash": (["stats"], {"MEM_STORE": "WORK/home/store/"}, notes),
    "store-is-a-file": (["stats"], {"MEM_STORE": "WORK/home/proj/.git/HEAD"}, None),
    "broken-synthesis": (["stats"], {}, both(notes, put("syntheses/bad.md", "no frontmatter\n"))),
    "topics-with-a-yaml-error": (["stats"], {}, both(notes, put("topics.yaml", "a: [\n"))),
}
if os.name == "nt":
    DEFERRALS |= {
        # pathlib prints a `/` as `\`, which the binary leaves to Python
        "store-spelled-with-slashes": (["stats"], {"MEM_STORE": "WORK/home/store"}, notes),
        "orphans-on-windows": (["stats", "--orphans"], {}, notes),
    }


@pytest.mark.parametrize("name", list(DEFERRALS))
def test_a_call_python_must_answer_is_handed_over_before_anything_is_written(
    name, native, machine, tmp_path
):
    args, env, setup = DEFERRALS[name]
    env = {key: value.replace("WORK", str(tmp_path / "m")) for key, value in env.items()}
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, out, _)] = execute(native, machine, work, [Call(args, env=env)])
    assert (code, out) == (DEFERRED, "")
    assert snapshot(work) == before


def test_python_refuses_a_path_without_orphans(machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    [(code, _, err)] = execute([str(LAUNCHER)], machine, work, [Call(["stats", "a"])])
    assert code == 2
    assert err.rstrip().endswith("mem: error: PATH needs --orphans")
