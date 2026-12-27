"""Differential test of the session start notices against the engine's own (Task 10d3 of the Rust port plan).

The hidden `mem __session-notices` entry prints the notice lines `commands.hooks._session_text` builds from the
status files of the background jobs, the settled log, the project's leftovers, parents and children, and the lines
`session.notices.store_due_lines` adds for the store. The same lines come from those functions, called in this
process in the order `_session_text` calls them (without `register_project`, which writes). Both must agree on a
deterministic machine (`memory_search_store`) in every state the notices read.

The entry never writes: where the day's due-count cache is missing or stale it says `unsupported`. A value the notices
cannot carry leaves its line out, with one line that says so.
Time is pinned for both sides by `MEM_TEST_NOW` (gated by `MEM_TEST_CLOCK=1`).
Skipped when the Rust binary cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.capture import state as capture_state
from memory_cli.commands import common, hooks
from memory_cli.core import auto_state
from memory_cli.memories import records
from memory_cli.memories.locations import forget_resolution
from memory_cli.session import notices as session_notices
from memory_cli.settle import state as settle_state
from parity import matching_store, memory_search_store
from support import clock

if TYPE_CHECKING:
    import datetime
    from collections.abc import Iterator

    from parity.memory_search_store import Machine

pytestmark = pytest.mark.slow

TODAY = matching_store.TODAY
NOW = 1_800_000_000.0  # 2027-01-15 08:00 UTC
DAY = 86_400
ZONE = "UTC0"
JOBS = ("auto", "settle", "capture", "corroborate")
CLAUDE_ENV = (
    "MEM_PROJECT",
    "MEM_DATA",
    "MEM_SANDBOX",
    "MEM_PROJECT_ID",
    "MEM_MEMORIES",
    "MEM_STORE",
)
REMOTE = "github.com/acme/demo"


@pytest.fixture(autouse=True)
def zone() -> Iterator[None]:
    before = os.environ.get("TZ")
    clock.set_zone(ZONE)
    yield
    clock.set_zone(before)


@pytest.fixture(scope="module")
def shared(tmp_path_factory) -> Machine:
    """One machine for the cases that only add files; `clean` puts it back after each."""
    machine = memory_search_store.build(tmp_path_factory.mktemp("notices"), user_settings=False)
    matching_store.build_notes(machine.store)  # 3 notes to re-test and 2 to re-read on TODAY
    subprocess.run(
        [*memory_search_store.GIT, "-C", str(machine.store), "init", "-q"],
        check=True,
        capture_output=True,
    )
    return machine


def data_of(machine: Machine) -> Path:
    return machine.home / "state" / "agent-memory"


MUTABLE_GIT = (
    "mem-held-back",
    "mem-commit-failed",
    "mem-diverged",
    "mem-push-pending",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
)


def reset(shared: Machine) -> None:
    """Remove what a case added to the shared machine."""
    data = data_of(shared)
    for folder in [
        *(data / "auto").glob("*"),
        *(data / "settle").glob("*"),
        data / "capture",
        data / "corroborate",
    ]:
        for leftover in folder.glob("*"):
            leftover.unlink()
    (data / session_notices.DUE_CACHE_NAME).unlink(missing_ok=True)
    for name in (".settle-log", ".settle-state.json"):
        (shared.store / "memories" / name).unlink(missing_ok=True)
    git = shared.store / ".git"
    for name in MUTABLE_GIT:
        (git / name).unlink(missing_ok=True)
    for name in ("rebase-merge", "rebase-apply"):
        shutil.rmtree(git / name, ignore_errors=True)
    (shared.home / "config" / "agent-memory" / "push").unlink(missing_ok=True)


@pytest.fixture
def machine(shared) -> Iterator[Machine]:
    cache(
        shared, fresh(3, 2)
    )  # the day's count is kept, as after the first session start of the day
    yield shared
    reset(shared)


def put(path: Path, content: str | bytes) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, bytes):
        path.write_bytes(content)
    else:
        path.write_text(content, encoding="utf-8", newline="")
    return path


def snapshot(root: Path) -> dict[str, tuple[int, int]]:
    found = {}
    for folder, dirs, names in os.walk(root):
        for name in [*dirs, *names]:
            path = os.path.join(folder, name)
            info = os.lstat(path)
            found[path] = (info.st_size, info.st_mtime_ns)
    return found


def environment(machine: Machine, extra: dict[str, str | None] | None) -> dict[str, str]:
    env = {**machine.env, **{k: v for k, v in (extra or {}).items() if v is not None}}
    for name, value in (extra or {}).items():
        if value is None:
            env.pop(name, None)
    return env


def python_notices(
    env: dict[str, str], cwd: Path, store: Path | None, monkeypatch, day: datetime.date
) -> dict[str, Any]:
    """The lines `_session_text` builds, step by step, with the clock pinned."""
    with monkeypatch.context() as patch:
        for name in (*CLAUDE_ENV, "HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"):
            patch.delenv(name, raising=False)
        for name, value in env.items():
            patch.setenv(name, value)
        patch.chdir(cwd)
        patch.setenv(
            "MEM_TEST_CLOCK", "1"
        )  # the engine's own pin (`core.today.now`), as Rust reads it
        patch.setenv("MEM_TEST_NOW", str(NOW))
        # `_session_text` registers the project as a child of its parents first: a registry write, which Rust leaves
        # to Task 10d4a, so the oracle never runs it (the calls below are the rest of `_session_text`, in its order)
        patch.setattr(hooks, "register_project", lambda project: None)
        forget_resolution()
        try:
            project = records.project_root(cwd, os.environ)
        except OSError:
            project = None
        store_dir = store if store is not None and store.is_dir() else None
        memories = records.memories_root(os.environ, store_dir)
        notice = hooks._session_notices(store, memories)
        folder = hooks._session_project_folder(project)
        extra = [
            notice,
            hooks._leftovers_line(project, folder),
            *hooks._relatives_lines(project, cwd),
        ]
        found = "\n".join(x for x in extra if x) or None
        lines = (
            session_notices.store_due_lines(store_dir, day, common.data_dir(os.environ))
            if store_dir is not None
            else []
        )
        return {"unsupported": None, "notice": found, "store": lines}


def rust_notices(  # ruff: ignore[too-many-arguments]
    binary: Path,
    env: dict[str, str],
    cwd: Path,
    store: Path | None,
    day: datetime.date,
    *,
    records_a_link: bool = False,
) -> dict[str, Any]:
    args = ["__session-notices", "--today", day.isoformat()]
    if store is not None:
        args += ["--root", str(store)]
    home = env.get("HOME")
    before = snapshot(Path(home).parent) if home else {}
    done = subprocess.run(
        [str(binary), *args],
        cwd=cwd,
        env={
            "PATH": os.environ["PATH"],
            **env,
            "TZ": os.environ["TZ"],
            "MEM_TEST_CLOCK": "1",
            "MEM_TEST_NOW": str(NOW),
        },
        capture_output=True,
        check=False,
        timeout=120,
    )
    assert done.returncode == 0, done.stderr.decode()
    if home and not records_a_link:
        assert snapshot(Path(home).parent) == before  # Rust writes nothing
    return json.loads(done.stdout)


def outside(machine: Machine) -> Path:
    folder = machine.home / "plain"
    folder.mkdir(exist_ok=True)
    return folder


def both(binary, monkeypatch, machine: Machine, **given: Any) -> tuple[dict, dict]:
    """(Rust, Python) for the machine; `cwd`, `store` (False for none), `env`, `day` override the defaults."""
    cwd = given.get("cwd") or outside(machine)
    store = None if given.get("store") is False else given.get("store", machine.store)
    env = environment(machine, given.get("env"))
    day = given.get("day", TODAY)
    found = rust_notices(binary, env, cwd, store, day)
    return found, python_notices(env, cwd, store, monkeypatch, day)


def agree(binary, monkeypatch, machine: Machine, **given: Any) -> dict[str, Any]:
    found, expected = both(binary, monkeypatch, machine, **given)
    assert found["unsupported"] is None, found
    assert found == expected
    return found


def part_left_out(binary, monkeypatch, machine: Machine, **given: Any) -> dict[str, Any]:
    found, _ = both(binary, monkeypatch, machine, **given)
    assert found["unsupported"] is None, found
    assert "memory: left out " in found["notice"], found
    return found


def left_to_python(binary, monkeypatch, machine: Machine, **given: Any) -> dict[str, Any]:
    found, expected = both(binary, monkeypatch, machine, **given)
    assert found["unsupported"], found
    return expected


# --- the status files of the background jobs -----------------------------------------------------------------


def job_file(machine: Machine, job: str) -> Path:
    data = data_of(machine)
    folders = {
        "auto": auto_state.auto_dir(data, machine.store),
        "settle": settle_state.settle_dir(data, machine.store),
        "capture": capture_state.capture_dir(data),
        "corroborate": data / "corroborate",
    }
    return folders[job] / "status.json"


AT = NOW - 3 * DAY  # 2027-01-12
FAILED = {"reason": "boom  with\nspace", "log": "/x/y.log", "at": AT}
LONG = {"reason": "w " * 300, "at": AT}
HOUR_PAST = NOW - 7200
NAN = '{"failure": {"reason": "x", "at": NaN}}'
# (id, the status file, what each job shows: a line, nothing or "out" for a line left out with its reason)
LINE, NONE, OUT = "line", "none", "out"
STATUS_CASES: list[tuple[str, Any, dict[str, str]]] = [
    ("failed", {"failure": FAILED}, {}),
    ("no-log", {"failure": {"reason": "r", "at": AT}}, {}),
    ("at-zero-is-now", {"failure": {"reason": "r", "at": 0}}, {}),
    ("at-float", {"failure": {"reason": "r", "at": AT + 0.4}}, {}),
    ("at-true", {"failure": {"reason": "r", "at": True}}, {}),
    ("at-text", {"failure": {"reason": "r", "at": "123"}}, dict.fromkeys(JOBS[:3], OUT)),
    ("at-list", {"failure": {"reason": "r", "at": [1]}}, {"auto": NONE, "settle": NONE}),
    ("at-negative", {"failure": {"reason": "r", "at": -5}}, dict.fromkeys(JOBS[:3], OUT)),
    ("at-far", {"failure": {"reason": "r", "at": 1e12}}, dict.fromkeys(JOBS[:3], OUT)),
    ("long-reason", {"failure": LONG}, {}),
    ("reason-int", {"failure": {"reason": 42, "at": AT}}, {}),
    ("reason-bool", {"failure": {"reason": True, "at": AT}}, {}),
    ("reason-float", {"failure": {"reason": 1.5, "at": AT}}, dict.fromkeys(JOBS, OUT)),
    (
        "log-list",
        {"failure": {"reason": "r", "at": AT, "log": [1]}},
        dict.fromkeys(JOBS[:3], OUT),
    ),
    ("empty-reason", {"failure": {"reason": "", "at": AT}}, dict.fromkeys(JOBS, NONE)),
    ("running-stale", {"state": "running", "started": HOUR_PAST - 10}, {}),
    ("running-stale-log", {"state": "running", "started": HOUR_PAST - 10, "log": "/r.log"}, {}),
    ("running-fresh", {"state": "running", "started": NOW - 100}, dict.fromkeys(JOBS, NONE)),
    ("running-edge", {"state": "running", "started": NOW - 3600}, dict.fromkeys(JOBS, NONE)),
    ("running-true", {"state": "running", "started": True}, {}),
    ("failed-state", {"state": "failed", "started": 1}, dict.fromkeys(JOBS, NONE)),
    ("not-json", "{not json", dict.fromkeys(JOBS, NONE)),
    ("not-object", "[1, 2]", dict.fromkeys(JOBS, NONE)),
    ("nan", NAN, dict.fromkeys(JOBS, OUT)),
    ("bom", "﻿" + json.dumps({"failure": FAILED}), dict.fromkeys(JOBS, NONE)),
    ("not-utf8", b'{"failure": {"reason": "\xff"}}', dict.fromkeys(JOBS, NONE)),
]


@pytest.mark.parametrize("job", JOBS)
@pytest.mark.parametrize("case", STATUS_CASES, ids=[c[0] for c in STATUS_CASES])
def test_job_failure_lines_agree(mem_binary, machine, monkeypatch, job, case):
    _, status, expects = case
    text = status if isinstance(status, str | bytes) else json.dumps(status)
    put(job_file(machine, job), text)
    # `corroborate` reads no date and no log, so a bad `at` or `log` still shows its line
    default = LINE if job == "corroborate" and expects.get(job) is None else expects.get(job, LINE)
    if job == "corroborate" and case[0] in {"at-text", "at-negative", "at-far", "log-list"}:
        default = LINE
    if default == OUT:
        part_left_out(mem_binary, monkeypatch, machine)
        return
    if job == "capture" and case[0] in {"not-json", "bom", "not-utf8"}:
        # the binary says that the file stops the capture, where Python shows nothing
        found, expected = both(mem_binary, monkeypatch, machine)
        assert "Automatic capture is stopped:" in found["notice"] and expected["notice"] is None
        return
    found = agree(mem_binary, monkeypatch, machine)
    assert (found["notice"] is not None) == (default == LINE), found


def test_a_job_without_a_status_file_shows_nothing(mem_binary, machine, monkeypatch):
    assert agree(mem_binary, monkeypatch, machine)["notice"] is None


def test_a_failure_date_is_the_local_day(mem_binary, machine, monkeypatch):
    clock.set_zone("KIT-14")  # 14 hours ahead: 2027-01-12 20:00 UTC is already the 13th there
    put(
        job_file(machine, "auto"),
        json.dumps({"failure": {"reason": "r", "at": NOW - 3 * DAY + 12 * 3600}}),
    )
    found = agree(mem_binary, monkeypatch, machine)
    assert "failed on 2027-01-13:" in found["notice"]


def test_every_job_shows_in_the_order_python_prints_them(mem_binary, machine, monkeypatch):
    for job in JOBS:
        put(job_file(machine, job), json.dumps({"failure": FAILED}))
    found = agree(mem_binary, monkeypatch, machine)
    assert [
        line.split(" failed")[0].split(" the last")[0] for line in found["notice"].split("\n")
    ] == [
        "Automatic curation",
        "Automatic settling",
        "Automatic capture",
        "memory:",
    ]


def test_a_store_that_is_not_a_folder_still_names_its_job_folder(mem_binary, machine, monkeypatch):
    missing = machine.home / "no-such-store"
    put(
        auto_state.auto_dir(data_of(machine), missing) / "status.json",
        json.dumps({"failure": FAILED}),
    )
    found = agree(mem_binary, monkeypatch, machine, store=missing)
    assert found["notice"].startswith("Automatic curation failed")
    assert found["store"] == []


@pytest.mark.parametrize("name", ["no-such-store", "gone/../no-such-store", "./no-such-store"])
def test_a_missing_relative_store_resolves_against_the_working_folder(
    mem_binary, machine, monkeypatch, name
):
    folder = outside(machine)
    put(
        auto_state.auto_dir(data_of(machine), (folder / "no-such-store").resolve()) / "status.json",
        json.dumps({"failure": FAILED}),
    )
    found = agree(mem_binary, monkeypatch, machine, cwd=folder, store=Path(name))
    assert found["notice"].startswith("Automatic curation failed")


# --- the settled line ----------------------------------------------------------------------------------------


def settle_log(machine: Machine, entries: list[Any] | str | bytes, state: Any = None) -> None:
    folder = machine.store / "memories"
    if isinstance(entries, list):
        entries = "".join(json.dumps(e) + "\n" for e in entries)
    put(folder / ".settle-log", entries)
    if state is not None:
        put(folder / ".settle-state.json", json.dumps(state))


def e(seq: Any, decision: Any = "merge", date: Any = "2026-12-01", **more: Any) -> dict[str, Any]:
    return {"seq": seq, "decision": decision, "date": date, **more}


SETTLED_CASES: list[tuple[str, Any, Any, bool]] = [
    ("both-kinds", [e(1), e(2, "supersede", "2026-11-20"), e(3)], None, True),
    ("one", [e(1)], None, True),
    ("undone", [e(1), e(2), {"undo": 1, "date": "2026-12-02"}], None, True),
    ("all-undone", [e(1), {"undo": 1, "date": "2026-12-02"}], None, False),
    ("undone-falsy-date", [e(1), {"undo": 1, "date": ""}], None, True),
    ("acked", [e(1), e(2), e(3)], {"acked": 2}, True),
    ("all-acked", [e(1), e(2)], {"acked": 2}, False),
    ("acked-true", [e(1), e(2)], {"acked": True}, True),
    ("acked-text", [e(1)], {"acked": "9"}, True),
    ("left-only", [e(1, "keep"), e(2, "left")], None, False),
    ("decision-list", [e(1), e(2, ["merge"])], None, False),
    ("decision-number", [e(1), e(2, 5)], None, True),
    ("missing-date", [e(1), {"seq": 2, "decision": "merge"}], None, False),
    ("date-number", [e(1, date=20261201)], None, True),
    ("seq-float", [e(1.0), e(2.5)], None, False),
    ("seq-bool", [e(True)], None, True),
    (
        "junk",
        '{"seq": 1, "decision": "merge", "date": "2026-12-01"}\n\nnot json\n[1]\n"x"\n',
        None,
        True,
    ),
    (
        "crlf",
        '{"seq": 1, "decision": "merge", "date": "2026-12-01"}\r\n{"seq": 2, "decision": "supersede", "date": "2026-12-03"}\r\n',
        None,
        True,
    ),
    ("empty", "", None, False),
    ("not-utf8", b'{"seq": 1}\n\xff\n', None, False),
]


@pytest.mark.parametrize("case", SETTLED_CASES, ids=[c[0] for c in SETTLED_CASES])
def test_the_settled_line_agrees(mem_binary, machine, monkeypatch, case):
    _, entries, state, shows = case
    settle_log(machine, entries, state)
    found = agree(mem_binary, monkeypatch, machine)
    assert (found["notice"] is not None) == shows, found


def test_a_date_that_is_not_text_leaves_the_settled_line_out(mem_binary, machine, monkeypatch):
    settle_log(machine, [e(1, date=[1])])
    part_left_out(mem_binary, monkeypatch, machine)


def test_a_store_without_memories_has_no_settled_line(mem_binary, machine, monkeypatch):
    settle_log(machine, [e(1)])
    env = {"MEM_MEMORIES": str(machine.home / "elsewhere")}
    assert agree(mem_binary, monkeypatch, machine, env=env)["notice"] is None


# --- the store's lines ---------------------------------------------------------------------------------------


def git_file(machine: Machine, name: str, content: str = "") -> None:
    put(machine.store / ".git" / name, content)


def listed(machine: Machine, *lines: str) -> None:
    put(machine.home / "config" / "agent-memory" / "push", "\n".join(lines) + "\n")


def cache(machine: Machine, entry: Any, key: str | None = None) -> None:
    key = key or str(machine.store.resolve())
    put(data_of(machine) / session_notices.DUE_CACHE_NAME, json.dumps({key: entry}))


def fresh(retests: Any, rereads: Any, date: str | None = None) -> dict[str, Any]:
    return {"date": date or TODAY.isoformat(), "retests": retests, "rereads": rereads}


def old(machine: Machine, name: str, seconds: float) -> None:
    git_file(machine, name)
    path = machine.store / ".git" / name
    os.utime(path, (NOW - seconds, NOW - seconds))


def due_cached(machine: Machine) -> None:
    cache(machine, fresh(3, 2))


def test_the_due_line_counts_from_the_cache(mem_binary, machine, monkeypatch):
    due_cached(machine)
    found = agree(mem_binary, monkeypatch, machine)
    assert found["store"] == ["Re-read due: 5 notes are past their review date: mem review."]


@pytest.mark.parametrize(
    ("counts", "line"),
    [
        ((1, 0), "Re-read due: 1 note is past its review date: mem review."),
        ((0, 1), "Re-read due: 1 note is past its review date: mem review."),
        ((0, 0), None),
    ],
)
def test_the_due_line_words(mem_binary, machine, monkeypatch, counts, line):
    cache(machine, fresh(*counts))
    found = agree(mem_binary, monkeypatch, machine)
    assert (found["store"] or [None])[0] == line


@pytest.mark.parametrize(
    "entry",
    [
        fresh(True, 2),
        fresh(3, False),
        fresh(1.0, 2),
        fresh(3, None),
        fresh(3, 2, "2026-12-04"),
        {"retests": 3, "rereads": 2},
        [3, 2],
        "text",
    ],
    ids=["bool", "bool-second", "float", "null", "stale-day", "no-date", "list", "text"],
)
def test_a_cache_that_is_no_hit_is_left_to_python_which_writes_it(
    mem_binary, machine, monkeypatch, entry
):
    cache(machine, entry)
    left_to_python(mem_binary, monkeypatch, machine)
    written = json.loads((data_of(machine) / session_notices.DUE_CACHE_NAME).read_text("utf-8"))
    assert written[str(machine.store.resolve())] == fresh(3, 2)


@pytest.mark.parametrize(
    "content",
    [None, "{not json", "[1]", '{"other": {}}'],
    ids=["missing", "broken", "list", "other-key"],
)
def test_a_missing_or_unreadable_cache_is_left_to_python(mem_binary, machine, monkeypatch, content):
    (data_of(machine) / session_notices.DUE_CACHE_NAME).unlink()
    if content is not None:
        put(data_of(machine) / session_notices.DUE_CACHE_NAME, content)
    left_to_python(mem_binary, monkeypatch, machine)
    assert (data_of(machine) / session_notices.DUE_CACHE_NAME).exists()


def test_without_a_data_folder_the_count_is_made_here_and_nothing_is_kept(
    mem_binary, machine, monkeypatch
):
    env = dict.fromkeys(("HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "MEM_DATA"))
    (data_of(machine) / session_notices.DUE_CACHE_NAME).unlink()
    found = agree(mem_binary, monkeypatch, machine, env=env)
    assert found["store"] == ["Re-read due: 5 notes are past their review date: mem review."]
    assert not (data_of(machine) / session_notices.DUE_CACHE_NAME).exists()


def test_a_data_folder_named_by_mem_data_holds_the_cache(mem_binary, machine, monkeypatch):
    other = machine.home / "other-data"
    put(
        other / session_notices.DUE_CACHE_NAME,
        json.dumps({str(machine.store.resolve()): fresh(1, 1)}),
    )
    found = agree(mem_binary, monkeypatch, machine, env={"MEM_DATA": str(other)})
    assert found["store"] == ["Re-read due: 2 notes are past their review date: mem review."]


HELD = "History: {n} changed {w} held back from the last commit: run mem check."
FAILED_COMMIT = (
    "History: the last automatic commit failed ({why}): run mem history commit to see more."
)


@pytest.mark.parametrize(
    "case",
    [
        ("mem-held-back", "a.md\n", HELD.format(n=1, w="file")),
        ("mem-held-back", "a.md\nb.md\n\n\nc.md", HELD.format(n=3, w="files")),
        ("mem-held-back", "a.md\r\nb.md\r\n", HELD.format(n=2, w="files")),
        ("mem-held-back", "\n\n", None),
        ("mem-held-back", "", None),
        ("mem-commit-failed", "git  timed\nout", FAILED_COMMIT.format(why="git timed out")),
        ("mem-commit-failed", "  \n", FAILED_COMMIT.format(why="unknown")),
        ("mem-commit-failed", "x" * 500, FAILED_COMMIT.format(why="x" * 200)),
    ],
)
def test_history_lines(mem_binary, machine, monkeypatch, case):
    name, text, expected = case
    due_cached(machine)
    git_file(machine, name, text)
    found = agree(mem_binary, monkeypatch, machine)
    assert (found["store"][0] if expected else None) == expected


def test_history_files_that_are_not_text_say_nothing(mem_binary, machine, monkeypatch):
    due_cached(machine)
    put(machine.store / ".git" / "mem-held-back", b"\xff\xfe\n")
    put(machine.store / ".git" / "mem-commit-failed", b"\xff")
    assert agree(mem_binary, monkeypatch, machine)["store"] == [
        "Re-read due: 5 notes are past their review date: mem review."
    ]


@pytest.mark.parametrize("marker", ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"])
def test_a_stopped_integration_is_shown_for_any_store(mem_binary, machine, monkeypatch, marker):
    due_cached(machine)
    git_file(machine, marker)
    assert agree(mem_binary, monkeypatch, machine)["store"][0] == session_notices.STOPPED_LINE


@pytest.mark.parametrize("folder", ["rebase-merge", "rebase-apply"])
def test_a_stopped_rebase_is_shown(mem_binary, machine, monkeypatch, folder):
    due_cached(machine)
    (machine.store / ".git" / folder).mkdir()
    assert agree(mem_binary, monkeypatch, machine)["store"][0] == session_notices.STOPPED_LINE


def test_a_stopped_integration_comes_after_the_history_lines_and_hides_the_sync_ones(
    mem_binary, machine, monkeypatch
):
    due_cached(machine)
    git_file(machine, "mem-held-back", "a.md\n")
    git_file(machine, "MERGE_HEAD")
    git_file(machine, "mem-diverged")
    listed(machine, str(machine.store.resolve()))
    found = agree(mem_binary, monkeypatch, machine)
    assert found["store"][1] == session_notices.STOPPED_LINE
    assert session_notices.DIVERGED_LINE not in found["store"]


@pytest.mark.parametrize("is_listed", [True, False])
@pytest.mark.parametrize(
    "write",
    [
        lambda m: str(m.store.resolve()),
        lambda m: f"  {m.store.resolve()}  ",
        lambda m: f"other\n{m.store.resolve()}",
        lambda m: f"{m.store.resolve()}/",
        lambda m: "~/store",
        lambda m: str(m.store),
    ],
    ids=["exact", "padded", "second-line", "slash", "tilde", "unresolved"],
)
def test_diverged_shows_only_for_a_listed_store(mem_binary, machine, monkeypatch, write, is_listed):
    due_cached(machine)
    git_file(machine, "mem-diverged")
    if is_listed:
        listed(machine, write(machine))
    found = agree(mem_binary, monkeypatch, machine)
    shows = session_notices.DIVERGED_LINE in found["store"]
    assert shows == (
        is_listed and write(machine).strip().split("\n")[-1].strip() == str(machine.store.resolve())
    )


def test_the_push_file_is_read_with_any_line_ending(mem_binary, machine, monkeypatch):
    due_cached(machine)
    git_file(machine, "mem-diverged")
    put(machine.home / "config" / "agent-memory" / "push", f"x\r\n{machine.store.resolve()}\r\n")
    assert session_notices.DIVERGED_LINE in agree(mem_binary, monkeypatch, machine)["store"]


@pytest.mark.parametrize("age", [30, 59, 61, 3600])
@pytest.mark.parametrize("is_listed", [True, False])
def test_an_old_push_marker_shows_for_a_listed_store(
    mem_binary, machine, monkeypatch, age, is_listed
):
    due_cached(machine)
    old(machine, "mem-push-pending", age)
    if is_listed:
        listed(machine, str(machine.store.resolve()))
    found = agree(mem_binary, monkeypatch, machine)
    assert (session_notices.UNPUSHED_LINE in found["store"]) == (is_listed and age > 60)


def test_diverged_wins_over_pending(mem_binary, machine, monkeypatch):
    due_cached(machine)
    git_file(machine, "mem-diverged")
    old(machine, "mem-push-pending", 3600)
    listed(machine, str(machine.store.resolve()))
    found = agree(mem_binary, monkeypatch, machine)
    assert found["store"][0] == session_notices.DIVERGED_LINE
    assert session_notices.UNPUSHED_LINE not in found["store"]


def test_a_sandbox_lists_nothing(mem_binary, machine, monkeypatch):
    due_cached(machine)
    git_file(machine, "mem-diverged")
    listed(machine, str(machine.store.resolve()))
    found = agree(mem_binary, monkeypatch, machine, env={"MEM_SANDBOX": "1"})
    assert session_notices.DIVERGED_LINE not in found["store"]


def test_a_store_that_is_not_a_repository_has_only_the_due_line(mem_binary, tmp_path, monkeypatch):
    machine = memory_search_store.build(tmp_path, user_settings=False)
    matching_store.build_notes(machine.store)
    cache(machine, fresh(3, 2))
    found = agree(mem_binary, monkeypatch, machine)
    assert len(found["store"]) == 1


def test_no_store_has_no_store_lines_and_no_job_lines(mem_binary, machine, monkeypatch):
    put(job_file(machine, "auto"), json.dumps({"failure": FAILED}))
    put(job_file(machine, "capture"), json.dumps({"failure": FAILED}))
    found = agree(mem_binary, monkeypatch, machine, store=False)
    assert found["store"] == []
    assert found["notice"].startswith("Automatic capture failed")


# --- the project's lines -------------------------------------------------------------------------------------


def alone(tmp_path: Path) -> Machine:
    machine = memory_search_store.build(tmp_path, user_settings=False)
    matching_store.build_notes(machine.store)
    cache(machine, fresh(3, 2))
    return machine


def test_a_project_names_its_parents_and_children(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    parents, children = found["notice"].split("\n")
    assert parents.startswith("Parent projects: tree/ws (")
    assert "main-repo (" in parents
    assert children.startswith("Child projects: kid-a (")
    assert "kid-b (" in children
    assert "no-folder" not in children


def test_a_subfolder_and_a_child_resolve_to_their_projects(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    for relative in ("src/deep", "libs/kid-a"):
        cwd = machine.project / relative
        cwd.mkdir(parents=True, exist_ok=True)
        assert agree(mem_binary, monkeypatch, machine, cwd=cwd)["notice"]


def test_more_than_five_children_are_one_count(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    registry = data_of(machine) / "projects.json"
    entries = json.loads(registry.read_text("utf-8"))
    for n in range(5):
        kid = machine.children / f"extra-{n}"
        put(kid / ".memory" / "a.md", "x")
        put(kid / ".memory" / ".hidden.md", "x")
        (kid / ".git").mkdir(exist_ok=True)
        entries[f"extra-{n}"] = {"path": str(kid), "seen": "2026-12-01"}
    registry.write_text(json.dumps(entries), encoding="utf-8")
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert "7 child projects with" in found["notice"]


def test_parents_stop_where_a_workspace_file_says(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    put(machine.project / ".memory" / "workspace.toml", "parents = false\n")
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert found["notice"].startswith("Child projects")


@pytest.mark.parametrize("text", ["parents = [\n", "parents = 3\n"])
def test_a_broken_workspace_file_leaves_the_parents_out(mem_binary, tmp_path, monkeypatch, text):
    machine = alone(tmp_path)
    put(machine.project / ".memory" / "workspace.toml", text)
    part_left_out(mem_binary, monkeypatch, machine, cwd=machine.project)


@pytest.mark.parametrize(
    "env", [{"MEM_SANDBOX": "1"}, {"MEM_PROJECT": "SELF"}], ids=["sandbox", "override"]
)
def test_a_sandbox_and_an_override(mem_binary, tmp_path, monkeypatch, env):
    machine = alone(tmp_path)
    env = {k: str(machine.project) if v == "SELF" else v for k, v in env.items()}
    agree(mem_binary, monkeypatch, machine, cwd=machine.project, env=env)


def test_a_folder_outside_any_project_has_no_project_lines(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    assert agree(mem_binary, monkeypatch, machine)["notice"] is None


def linked(machine: Machine, *, remotes: list[str] | None = None) -> Path:
    folder = memory_search_store.link_folder(machine.store, "demo", remotes or [])
    memory_search_store.flag(machine, machine.project, "demo")
    return folder


def test_a_linked_project_with_files_in_its_own_folder_says_so(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    linked(machine)
    local = machine.project / ".memory"
    count = sum(1 for p in local.rglob("*") if p.is_file())
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert found["notice"].split("\n")[0] == (
        f"{count} files are left behind in this project's .memory/; mem projects link brings them in."
    )


def test_what_the_leftover_count_leaves_out(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    linked(machine)
    local = machine.project / ".memory"
    for path in local.rglob("*"):
        if path.is_file():
            path.unlink()
    put(local / "keep-1.md", "x")
    put(local / "deep" / "er" / "keep-2.md", "x")
    put(local / "a.mem-move.tmp", "x")
    put(local / "deep" / ".hidden", "x")
    (local / "empty").mkdir()
    os.symlink(local / "keep-1.md", local / "link.md")
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert found["notice"].startswith("3 files are left behind")


def test_a_linked_project_with_no_files_of_its_own_says_nothing_of_leftovers(
    mem_binary, tmp_path, monkeypatch
):
    machine = alone(tmp_path)
    linked(machine)
    for path in sorted((machine.project / ".memory").rglob("*"), reverse=True):
        path.unlink() if path.is_file() else path.rmdir()
    found = agree(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert "left behind" not in found["notice"]
    (machine.project / ".memory").rmdir()
    agree(mem_binary, monkeypatch, machine, cwd=machine.project)


def test_a_symlinked_folder_in_the_leftovers_is_not_counted(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    linked(machine)
    os.symlink(machine.home / "ws", machine.project / ".memory" / "ws-link")
    agree(mem_binary, monkeypatch, machine, cwd=machine.project)


def test_an_unreachable_link_leaves_the_project_out_of_the_lines(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    memory_search_store.flag(machine, machine.project, "ghost")
    # the parents of the project are asked for even then: their walk fails closed on the same link, and a line says so
    found = part_left_out(mem_binary, monkeypatch, machine, cwd=machine.project)
    assert found["notice"].startswith("Child projects")  # no parents, no leftovers


def test_a_link_found_by_remote_is_recorded(mem_binary, tmp_path, monkeypatch):
    machine = alone(tmp_path)
    memory_search_store.link_folder(machine.store, "demo", [REMOTE])
    memory_search_store.set_remote(machine.project, f"https://{REMOTE}.git")
    found = rust_notices(
        mem_binary,
        environment(machine, None),
        machine.project,
        machine.store,
        TODAY,
        records_a_link=True,
    )
    assert found["unsupported"] is None, found
    registry = json.loads((data_of(machine) / "projects.json").read_text("utf-8"))
    assert registry["itself"]["link"] == "demo"
