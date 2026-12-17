"""Machines, comparisons and sync fixtures shared by the history-commit and curate-commit parity tests."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
from typing import TYPE_CHECKING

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
)
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

KNOW = "knowledge/computing/attention-replaces-recurrence.md"


MINUTE = re.compile(
    r"\d{4}-\d\d-\d\d \d\d:\d\d"
)  # the default message names the real minute, which no pin sets


ID = re.compile(r"^[0-9a-f]{7,}\n")  # the id of a commit carries the second it was made in


COMMIT_ID = re.compile(r"\b[0-9a-f]{40}\b")  # the same in the merge marker, which names two commits


IDENTITY = ["-c", "user.name=t", "-c", "user.email=t@t"]


def git(store: Path, *args: str, env: dict[str, str] | None = None, check: bool = True) -> str:
    done = subprocess.run(
        ["git", "-C", str(store), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=check,
        env=env,
    )
    return done.stdout if check else f"{done.returncode}:{done.stdout}"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    shutil.copytree(FIXTURE, store)
    shutil.copytree(PACKAGE / "templates", store / "templates")
    (store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    (store / ".gitignore").write_text(".curation-log\n.*.tmp\n", encoding="utf-8")
    git(store, "init", "-q", "-b", "main")
    # No background auto-maintenance after this or a case's commit: its transient `maintenance.lock` races the
    # per-case copy of the machine. `.git` is outside every snapshot, so both sides still see the same store.
    git(store, "config", "maintenance.auto", "false")
    git(store, "config", "gc.auto", "0")
    # The engine's own `core.autocrlf=false`: under Git for Windows' system `autocrlf` the first commit would store LF
    # blobs for CRLF files, which the engine then sees as changed whenever git rehashes them (racily).
    git(store, "config", "core.autocrlf", "false")
    git(store, "add", "-A")
    git(store, *IDENTITY, "commit", "-q", "-m", "first")
    return machine


def repository(machine: Machine, work: Path) -> dict[str, object]:
    """What a run left in the repository: commits and trees, the index, the status, `mem`'s files under `.git`."""
    store = work / "home" / "store"
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"HOME": str(work / "home"), "XDG_CONFIG_HOME": str(work / "home" / "config")}
    log = git(store, "log", "--format=%s|%T", env=env, check=False)
    folder = store / ".git"
    marks = sorted(
        p.name
        for p in (folder.iterdir() if folder.is_dir() else [])
        if p.name.startswith("mem-") or p.name == "index.lock"
    )
    return {
        "log": MINUTE.sub("<minute>", log),
        "index": git(store, "ls-files", "-s", env=env, check=False),
        "status": git(store, "status", "--porcelain", "-uall", env=env, check=False),
        "marks": {
            name: COMMIT_ID.sub("<commit>", (store / ".git" / name).read_text(encoding="utf-8"))
            for name in marks
            # a held lock cannot be read on Windows (the lock is mandatory there): its existence is compared instead
            if name not in {"mem-commit.lock", "mem-push.lock"}
        },
        "lock_exists": (folder / "mem-commit.lock").exists(),
        "push_lock_exists": (folder / "mem-push.lock").exists(),
    }


HOOK_LOG = "home/data/hooks/log.jsonl"  # in the snapshotted work folder, like the usage log (which is compared whole)


HOOK_MS = re.compile(
    rb'"(ms|t)": ("[^"]*"|\d+)'
)  # the hook log stamps each call with the real clock; the usage log is pinned by `MEM_TEST_NOW`


def masked(files: dict[str, object]) -> dict[str, object]:
    log = files.get(HOOK_LOG)
    if isinstance(log, bytes):
        files = {**files, HOOK_LOG: HOOK_MS.sub(rb'"\1": 0', log)}
    return files


HELD: list[int] = []


def release_held() -> None:
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    while HELD:
        locks.release(HELD.pop())


def outcome(command, machine, tmp_path, calls, setup):
    release_held()
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = (masked(snapshot(work)), repository(machine, work))
    results = [
        (code, ID.sub("<id>\n", out), err)
        for code, out, err in execute(command, machine, work, calls)
    ]
    return results, masked(snapshot(work)), repository(machine, work), before


def compare(lone, machine, tmp_path, calls, setup=None):
    py = outcome([str(LAUNCHER)], machine, tmp_path, calls, setup)
    rs = outcome(lone, machine, tmp_path, calls, setup)
    assert_same_outcomes([c.args for c in calls], rs[0], py[0])
    assert rs[1] == py[1]
    assert rs[2] == py[2]
    return py[0]


def write(path: Path, text: str | bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(text, bytes):
        path.write_bytes(text)
    else:
        path.write_text(text, encoding="utf-8", newline="\n")


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def edit(rel: str, old: str, new: str) -> Callable[[Path], None]:
    def apply(work: Path) -> None:
        path = store_of(work) / rel
        text = path.read_text(encoding="utf-8")
        assert old in text, (rel, old)
        path.write_text(text.replace(old, new), encoding="utf-8", newline="\n")

    return apply


def chain(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def apply(work: Path) -> None:
        for step in steps:
            step(work)

    return apply


def touch_note(work: Path) -> None:
    edit(KNOW, "## Claim\n", "## Claim\n\nAlso true.\n")(work)


def break_note(work: Path) -> None:
    write(store_of(work) / "knowledge/computing/broken.md", "no frontmatter here\n")


def hold_curation_lock() -> Callable[[Path], None]:
    """An automatic curation run holds the store's lock while the call runs (the setup runs after each reset)."""
    from memory_cli.core import auto_state, jobs  # ruff: ignore[import-outside-top-level] - only these cases need the engine
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    def hold(work: Path) -> None:
        folder = auto_state.auto_dir(work / "home" / "data", store_of(work))
        folder.mkdir(parents=True)
        fd = locks.open_lock(folder / jobs.LOCK_NAME, 0o600)
        HELD.append(fd)
        locks.try_lock(fd)  # raises when it cannot
        assert locks.is_held(folder / jobs.LOCK_NAME), "the curation lock is not held"

    return hold


def defers(rig, args, *, setup=None, oracle=True, **options):
    """Python answers: the binary leaves the machine and the repository as they were and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = (snapshot(work), repository(machine, work))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert (masked(snapshot(work)), repository(machine, work)) == before, (
        "the binary changed things before it deferred"
    )
    assert handed_over(args, code, err)


def list_for_push(work: Path) -> None:
    write(work / "home" / "config" / "agent-memory" / "push", f"{store_of(work)}\n")


def odd_name(work: Path) -> None:
    write(store_of(work).joinpath(os.fsdecode(b"knowledge/odd-\xff.txt")), "x")


def unjudged(work: Path) -> None:
    (store_of(work) / "syntheses").mkdir()
    write(store_of(work) / "syntheses" / "x.md", "---\nbroken: [\n---\n")


def remote_of(work: Path) -> Path:
    return work / "home" / "remote" / ".git"


def work_git(work: Path, *args: str, cwd: Path | None = None) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"HOME": str(work / "home"), "XDG_CONFIG_HOME": str(work / "home" / "config")}
    done = subprocess.run(
        ["git", *IDENTITY, *args],
        cwd=cwd or store_of(work),
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
        env=env,
    )
    return done.stdout


def upstream(work: Path) -> None:
    """The store is listed, has a bare remote it is level with, and an identity (a merge commit needs one)."""
    list_for_push(work)
    remote = remote_of(work)
    remote.parent.mkdir(parents=True)
    work_git(work, "init", "-q", "--bare", "-b", "main", str(remote))
    work_git(work, "remote", "add", "origin", str(remote))
    work_git(work, "push", "-q", "-u", "origin", "main")
    work_git(work, "config", "user.name", "t")
    work_git(work, "config", "user.email", "t@t")


def ahead(work: Path) -> None:
    upstream(work)
    touch_note(work)


def remote_log(work: Path) -> str:
    remote = remote_of(work)
    if not remote.is_dir():
        return ""
    done = subprocess.run(
        ["git", "--git-dir", str(remote), "log", "--format=%s|%T", "main"],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    return MINUTE.sub("<minute>", done.stdout)


def git_value(work: Path, *args: str) -> str | None:
    try:
        return work_git(work, *args).strip()
    except subprocess.CalledProcessError:
        return None


def sync_config(work: Path) -> dict[str, str | None]:
    """What a sync registers: the attributes and the driver name exactly, the driver down to the call it names (it
    holds the running binary's path, the interpreter's for Python: owner decision 2026-12-13)."""
    attributes = store_of(work) / ".git" / "info" / "attributes"
    driver = git_value(work, "config", "--get", "merge.mem-memory.driver")
    tail = None if driver is None else driver[driver.find("history merge-file") :]
    return {
        "attributes": attributes.read_text(encoding="utf-8") if attributes.is_file() else None,
        "name": git_value(work, "config", "--get", "merge.mem-memory.name"),
        "driver": tail,
    }


def merge_marker(work: Path) -> str | None:
    """The `mem-merging` marker unmasked: `<old head> <new commit>` must be HEAD and the merge of HEAD and the upstream."""
    path = store_of(work) / ".git" / "mem-merging"
    if not path.is_file():
        return None
    text = path.read_text(encoding="utf-8")
    old, _, new = text.strip().partition(" ")
    head = git_value(work, "rev-parse", "HEAD")
    upstream = git_value(work, "rev-parse", "@{u}")
    parents = git_value(work, "rev-list", "--parents", "-n", "1", new)
    if old == head and parents == f"{new} {head} {upstream}":
        return "<head> <merge of head and upstream>"
    return text


def sync_outcome(command, machine, tmp_path, calls, setup):
    results, files, repo, _ = outcome(command, machine, tmp_path, calls, setup)
    work = tmp_path / "m"
    return results, files, repo, remote_log(work), sync_config(work), merge_marker(work)


def sync_compare(lone, machine, tmp_path, calls, setup=None):
    python = sync_outcome([str(LAUNCHER)], machine, tmp_path, calls, setup)
    rust = sync_outcome(lone, machine, tmp_path, calls, setup)
    assert rust == python
    return python


def merge_head(work: Path) -> None:
    write(store_of(work) / ".git" / "MERGE_HEAD", "0" * 40 + "\n")
