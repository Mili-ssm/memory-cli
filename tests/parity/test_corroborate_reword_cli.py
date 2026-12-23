"""`mem-corroborate reword`: Python against the Rust binary on equal stores and projects, with a fake `claude` as the
two sessions. The outcome, the state folder, the store, the project memories, the sheet and the recorded session
calls are compared. `rust/mem/tests/corroborate_reword.rs` covers the entry `auto` will call."""

from __future__ import annotations

import hashlib
import json
import re
import signal
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.memories import records
from parity import driver_world as dw
from support.executables import WINDOWS
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

ENTRY = "mem-corroborate"
# written in two halves so that no scanner of this repository reads it as a key
SECRET = "AKIA" + "Q7ZKD2MLPWXR5TNB"
OLD = "Running the narrowest covering test before the whole suite may save time."
NEW = "Before the whole suite, running the narrowest test that covers a change may save time."
NARROW = "Run the narrowest test that covers a change before the whole suite, as it may save time."
QUOTE = "Quoting the failing line may help when a test fails | twice."
OUTPUT = "Keep a failing command's output in a file, as it may help when it is long."
LOGS = "projects/alpha/.memory/narrow"
ZEBRA = "projects/beta/.memory/quote"
GLOBAL = "gmem/output"
# the three candidates, in the order asked: most failed on the present wording first
IDS = ("g:output", "p1:narrow", "p2:quote")


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("reword-install"), (ENTRY,))


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def lesson(claim: str, *, failed: int = 2, extra: str = "") -> str:
    log = "".join(f"- 2026-11-2{n} session z{n} failed\n" for n in range(1, failed + 1))
    return (
        f"---\nkind: lesson\nclaim: {json.dumps(claim)}\ncreated: '2026-11-01'\nobserved: 2\n"
        "status: active\nsources:\n- session s1 project aaaaaaaaaaaa\n"
        "- session s2 project bbbbbbbbbbbb\norigin: transcript\nreach: general\nweight: light\n"
        f"short: {json.dumps(OLD)}\nshort_by: model\nversions:\n- {json.dumps('2026-11-10 ' + OLD)}\n"
        f"{'log:' + chr(10) + log if log else ''}{extra}---\nbody\nSeen again (rework) 2026-11-21\n"
    )


def lessons(w: dw.World) -> None:
    write(w.root / f"{GLOBAL}.md", lesson(OUTPUT, failed=3))
    write(w.root / f"{LOGS}.md", lesson(NARROW))
    write(w.root / f"{ZEBRA}.md", lesson(QUOTE))
    write(w.root / "projects/beta/.memory/fine.md", lesson("Fine so far, as it may.", failed=0))
    registry = {p: {"path": str(w.root / "projects" / p)} for p in ("alpha", "beta")}
    write(w.root / "data" / "projects.json", json.dumps(registry))


def world(root: Path, impl: str, tools: dw.Install) -> dw.World:
    store = root / "gmem"
    store.mkdir(parents=True)
    (root / "fake").mkdir()
    fake = FakeClaude(root / "fake")
    fake.install()
    env = dw.environment(root, tools, fake) | dw.own_temp(root)
    env |= {
        "MEM_MEMORIES": str(store),
        "MEM_COUNT_TEMP_PROJECTS": "1",
        "PYTHONUTF8": "1",
        "CLAUDE_CODE_EXECPATH": str(fake.binary),
    }
    state = root / "data" / "corroborate"
    return dw.World(root, impl, ENTRY, tools, store, state, fake, env)


def pair(tmp_path: Path, tools: dw.Install, setup: Callable[[dw.World], object]) -> list[dw.World]:
    worlds = [world(tmp_path / impl, impl, tools) for impl in dw.IMPLS]
    for w in worlds:
        setup(w)
    return worlds


def unscratched(value: object) -> object:
    """The session's temporary folder has a random name."""
    text = json.dumps(value, ensure_ascii=False)
    return json.loads(re.sub(r"mem-corroborate-reword-[A-Za-z0-9_]+", "<SCRATCH>", text))


def rootless(w: dw.World, state: dict) -> dict:
    """The keys of the projects and the run's fingerprint hash the world's own folder. That both versions write the
    same fingerprint is `test_each_version_counts_on_the_others_failures`."""
    name = "reword-attempts.json"
    if name not in state or len(state[name]) != 3:
        return state
    kind, mode, text = state[name]
    for project in ("alpha", "beta"):
        text = text.replace(records.project_key(w.root / "projects" / project), f"<{project}>")
    text = re.sub(r'("fingerprint": )"[0-9a-f]{64}"', r'\1"<hash>"', text)
    return state | {name: (kind, mode, text)}


def unnamed(w: dw.World, state: dict) -> dict:
    """The state tree with what differs by construction made equal: a saved copy is named by a hash of its file's
    path, a journal row holds the hash of a curation log (whose lines are timed) and a second run folder is numbered
    only when both start within one second. Entries of one name are sorted by what they hold after that."""
    names = {
        hashlib.sha1(str(p).encode()).hexdigest()[:16]: p.relative_to(w.root).as_posix()
        for p in w.root.rglob("*.md")
    }
    found: dict[str, list] = {}
    for key, value in state.items():
        name = re.sub(r"<RUN>-\d+-reword", "<RUN>-reword", key)
        head, _, last = name.rpartition("/")
        if head.endswith("before"):
            name = f"{head}/{names.get(last, last)}"
        for kind, mode, content in value if isinstance(value, list) else [value]:
            shown = content
            if last == "journal.jsonl":
                row = r'(\.curation-log", "created": \w+, "hash": )"\w+"'
                shown = re.sub(row, r"\1<log>", content)
            found.setdefault(name, []).append((kind, mode, shown))
    return {name: sorted(entries, key=repr) for name, entries in found.items()}


def seen(w: dw.World, outcome: dw.Outcome) -> dict:
    found = dw.snapshot(w, outcome)
    found["state"] = unnamed(w, rootless(w, found["state"]))
    found["calls"] = unscratched(found["calls"])
    found["projects"] = dw.tree(w, w.root / "projects")
    sheet = w.root / "sheet.md"
    found["sheet"] = sheet.read_text(encoding="utf-8") if sheet.is_file() else None
    return found


def same(worlds: list[dw.World], *args: str, err: bool = True) -> dict:
    """The call on both worlds: equal everything; `<ROOT>` in `args` is the world's folder."""
    shown = []
    for w in worlds:
        done = w.run(*(a.replace("<ROOT>", str(w.root)) for a in args))
        found = seen(w, done)
        if not err:
            code, out, stderr = found["outcome"]
            found["outcome"] = (code, out, bool(stderr))
        shown.append(found)
    assert shown[1] == shown[0], args
    assert worlds[1].native_drivers and not worlds[1].python_drivers
    return shown[0]


def got_nothing() -> dw.Outcome:
    return dw.Outcome(0, "", "")


def result(found: dict) -> dict:
    return json.loads(found["outcome"][1])


def answers(shorts: dict[str, str] | None = None, verdict: object = True) -> list[dict]:
    """The writer's session and the checker's: the proposals by id and one verdict for every id."""
    proposed = dict.fromkeys(IDS, NEW) if shorts is None else shorts
    items = [{"id": i, "short": short} for i, short in proposed.items()]
    verdicts = [{"id": i, "reason": f"reason of {i} | é", "faithful": verdict} for i in IDS]
    return [
        {"write": {"reword.json": json.dumps({"items": items})}},
        {"write": {"reword-check.json": json.dumps({"verdicts": verdicts})}},
    ]


def plan(worlds: list[dw.World], *steps: dict) -> None:
    """The steps of the next call onwards."""
    for w in worlds:
        w.fake.install()
        w.fake.plan(*steps)


REWORD = ("reword",)


def test_a_dry_run_writes_the_sheet_and_no_record(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    plan(worlds, *answers({IDS[0]: NEW, IDS[1]: OLD}))
    found = same(worlds, *REWORD, "--every", "--dry-run", "--sheet", "<ROOT>/sheet.md")
    got = result(found)
    assert (got["asked"], got["written"], got["same_text"], got["no_proposal"]) == (4, 0, 1, 2)
    assert "would be written" in found["sheet"] and "\\|" in found["sheet"]
    assert not any("reword-attempts" in name or "runs" in name for name in found["state"])
    plan(worlds, *answers())
    assert result(same(worlds, *REWORD, "--every", "--limit", "1", "--dry-run"))["asked"] == 1
    plan(worlds, *answers())
    assert result(same(worlds, *REWORD, "--every", "--limit", "-1", "--dry-run"))["asked"] == 0


def test_accepted_wordings_are_written_and_undone(tmp_path, tools):
    def setup(w: dw.World) -> None:
        lessons(w)
        write(w.state / "seen.json", '{"fingerprint": "kept", "refused": {}}')

    worlds = pair(tmp_path, tools, setup)
    plan(worlds, *answers())
    got = result(same(worlds, *REWORD, "--budget", "0.5"))
    assert (got["asked"], got["written"], got["cost"]) == (3, 3, 0.06), got
    assert result(same(worlds, *REWORD))["asked"] == 0
    stamps = [next((w.state / "runs").iterdir()).name for w in worlds]
    # each version undoes the other's run
    for w, stamp, undoer in zip(worlds, stamps, ("rs", "py"), strict=True):
        assert other(w, undoer).run("undo", stamp).code == 0
    assert seen(worlds[1], got_nothing()) == seen(worlds[0], got_nothing())
    # the version stays spent after the undo
    for w in worlds:
        assert json.loads(w.run(*REWORD).out)["asked"] == 0
    assert "kept" in (worlds[1].state / "seen.json").read_text(encoding="utf-8")


def test_a_claude_that_is_not_there_is_a_failed_session(tmp_path, tools):
    """The words of the reason differ."""
    worlds = pair(tmp_path, tools, lessons)
    found = []
    for w in worlds:
        done = w.run(*REWORD, "--claude", str(w.root / "none"))
        got = json.loads(done.out)
        assert got.pop("stopped").startswith("the writer session gave no usable answer")
        state = rootless(w, dw.tree(w, w.state))
        found.append((done.code, got, dw.tree(w, w.root / "projects"), state))
    assert found[1] == found[0]


@pytest.mark.parametrize(
    "shorts",
    [
        {IDS[0]: "Keeping it.", IDS[1]: OLD, IDS[2]: f"Quoting {SECRET} may help."},
        {IDS[0]: " spaced ", IDS[1]: "two\nlines", IDS[2]: "x" * 301},
        {},
    ],
    ids=["hedge-repeat-secret", "bad-text", "no-proposal"],
)
def test_refused_proposals_count_attempts_and_two_give_up(tmp_path, tools, shorts):
    worlds = pair(tmp_path, tools, lessons)
    for n in (1, 2, 3):
        plan(worlds, *answers(shorts))
        got = result(same(worlds, *REWORD))
        assert got["written"] == 0 and (n < 3 or got["asked"] < 3), got
    assert "reword_failed" in str(dw.tree(worlds[1], worlds[1].root / "projects"))


def other(w: dw.World, impl: str) -> dw.World:
    """The same folders, run by `impl`."""
    return dw.World(w.root, impl, ENTRY, w.tools, w.store, w.state, w.fake, w.env)


@pytest.mark.parametrize("order", [("py", "rs", "py"), ("rs", "py", "rs")], ids=["py", "rs"])
def test_each_version_counts_on_the_others_failures(tmp_path, tools, order):
    """A state file one version wrote, continued by the other: three failures on the same lessons make it wait."""
    w = world(tmp_path / "w", order[0], tools)
    lessons(w)
    for impl in order:
        plan([w], {"error": True})
        assert other(w, impl).run(*REWORD).code == 1
    state = json.loads((w.state / "reword-attempts.json").read_text(encoding="utf-8"))
    assert state["failures"]["count"] == 3, state
    for impl in dw.IMPLS:
        assert "waiting" in other(w, impl).run(*REWORD).out


@pytest.mark.parametrize("order", [("py", "rs"), ("rs", "py")], ids=["py", "rs"])
def test_each_version_gives_up_after_the_others_refusal(tmp_path, tools, order):
    w = world(tmp_path / "w", order[0], tools)
    lessons(w)
    got = []
    for impl in order:
        plan([w], *answers(verdict=False))
        got.append(json.loads(other(w, impl).run(*REWORD).out))
    assert [(g["refused_check"], g["gave_up"]) for g in got] == [(3, 0), (3, 3)], got


def test_a_give_up_that_did_not_run_is_marked_without_a_session(tmp_path, tools):
    def setup(w: dw.World) -> None:
        lessons(w)
        entry = {"version": "2026-11-10", "count": 2, "spent": False}
        write(w.state / "reword-attempts.json", json.dumps({"lessons": {"g:output": entry}}))

    worlds = pair(tmp_path, tools, setup)
    plan(worlds, *answers())
    got = result(same(worlds, *REWORD))
    assert (got["gave_up"], got["asked"], got["written"]) == (1, 2, 2)


@pytest.mark.parametrize(
    "step",
    [
        {"write": {"reword.json": "[1]"}},
        {"write": {"reword.json": "{half"}},
        {},
        {"error": True},
        {"exit": 1},
    ],
    ids=["a-list", "no-json", "no-file", "error", "exit"],
)
def test_a_failed_writer_session_charges_no_lesson_and_three_make_it_wait(tmp_path, tools, step):
    worlds = pair(tmp_path, tools, lessons)
    for _ in range(3):
        plan(worlds, step)
        found = same(worlds, *REWORD)
        assert found["outcome"][0] == 1 and "writer session" in result(found)["stopped"]
    plan(worlds, *answers())
    found = same(worlds, *REWORD)
    assert "waiting" in result(found)["stopped"] and not found["calls"]


@pytest.mark.parametrize(
    "check", ["{half", '{"verdicts": []}', None], ids=["no-json", "no-verdict", "no-file"]
)
def test_a_failed_checker_session(tmp_path, tools, check):
    worlds = pair(tmp_path, tools, lessons)
    step = {} if check is None else {"write": {"reword-check.json": check}}
    plan(worlds, answers()[0], step)
    found = same(worlds, *REWORD)
    assert "checker session" in result(found)["stopped"] and result(found)["written"] == 0


@pytest.mark.parametrize(
    "content",
    [
        "[1, 2]",
        '"text"',
        '{"lessons": [], "failures": 5}',
        '{"lessons": {"k": 5, "j": []}, "failures": {"count": "x", "fingerprint": 3}}',
        '{"lessons": 7, "failures": []}',
        '{"other": 1, "lessons": {"k": {"a": "é"}}, "failures": {"count": 9, "fingerprint": "f"}}',
    ],
)
def test_an_odd_state_file_reads_as_empty_or_as_it_is(tmp_path, tools, content):
    def setup(w: dw.World) -> None:
        lessons(w)
        write(w.state / "reword-attempts.json", content)

    worlds = pair(tmp_path, tools, setup)
    plan(worlds, *answers())
    assert result(same(worlds, *REWORD))["written"] == 3


@pytest.mark.parametrize(
    "change",
    [
        ("short: ", "short: Mine now.\nold_short: "),
        ("status: active", "status: superseded\nsuperseded_by: other"),
        ("weight: light", "weight: light\nreviewed: '2099-01-01'"),
        ("claim: ", "claim: Another claim.\nold_claim: "),
    ],
    ids=["short", "superseded", "kept", "claim"],
)
def test_a_lesson_the_owner_changed_during_the_run_stays(tmp_path, tools, change):
    worlds = pair(tmp_path, tools, lessons)
    for w in worlds:
        path = str(w.root / f"{LOGS}.md")
        edit = (
            f"p = {path!r}; t = open(p, encoding='utf-8').read().replace(*{change!r}, 1); "
            "open(p, 'w', encoding='utf-8', newline='\\n').write(t)"
        )
        write_step, check_step = answers()
        w.fake.plan(write_step, check_step | {"py": edit})
    got = result(same(worlds, *REWORD))
    assert (got["changed"], got["written"]) == (1, 2), got


@pytest.mark.parametrize(
    "args",
    [
        ("--every",),
        ("--dry-run", "--sheet", "<ROOT>/repo/sheet.md"),
        ("--limit", "x"),
        ("--runner", "other"),
    ],
)
def test_a_refused_form(tmp_path, tools, args):
    def setup(w: dw.World) -> None:
        lessons(w)
        (w.root / "repo" / ".git").mkdir(parents=True)

    found = same(pair(tmp_path, tools, setup), *REWORD, *args, err=False)
    assert found["outcome"][0] == 2 and not found["calls"] and not found["state"]


@pytest.mark.parametrize(
    "setup",
    [
        lambda w: write(w.root / "data" / "projects.json", "["),
        lambda w: w.env.update(CLAUDE_CODE_EXECPATH="", PATH=str(w.root)),
    ],
    ids=["registry", "no-claude"],
)
def test_a_run_that_cannot_go_on_stops_with_a_result(tmp_path, tools, setup):
    def prepared(w: dw.World) -> None:
        lessons(w)
        setup(w)

    worlds = pair(tmp_path, tools, prepared)
    plan(worlds, *answers())
    found = same(worlds, *REWORD)
    assert found["outcome"][0] == 1 and result(found)["stopped"]


@pytest.mark.parametrize(
    "setup",
    [lambda w: w.env.update(MEM_RUNNER="other"), lambda w: write(w.state / "runs", "a file")],
    ids=["runner", "no-run-folder"],
)
def test_a_step_that_fails_says_why(tmp_path, tools, setup):
    """Python says only "the step failed"."""
    w = world(tmp_path / "rs", "rs", tools)
    lessons(w)
    setup(w)
    w.fake.plan(*answers())
    done = w.run(*REWORD)
    assert done.code == 1 and json.loads(done.out)["stopped"].startswith("the step failed: ")
    assert w.native_drivers and not w.python_drivers


def test_a_sheet_that_cannot_be_written_does_not_undo_the_run(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    plan(worlds, *answers())
    found = same(worlds, *REWORD, "--sheet", "<ROOT>/missing/sheet.md")
    assert result(found)["written"] == 3 and "sheet" in result(found)["stopped"]


def test_a_busy_lock(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    held = [jobs.take_run_lock(w.state) for w in worlds]
    try:
        found = same(worlds, *REWORD)
    finally:
        for lock in held:
            assert lock is not None
            locks.release(lock)
    assert "run is going" in result(found)["stopped"] and not found["calls"]


@pytest.mark.skipif(WINDOWS, reason="POSIX modes")
def test_an_edit_that_cannot_write_is_a_failed_edit(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    folders = [w.root / "projects/alpha/.memory" for w in worlds]
    plan(worlds, *answers())
    for folder in folders:
        folder.chmod(0o500)
    try:
        got = result(same(worlds, *REWORD, err=False))
    finally:
        for folder in folders:
            folder.chmod(0o755)
    assert (got["failed_edits"], got["written"]) in {(1, 2), (0, 3)}, got  # root writes anyway


@pytest.mark.parametrize("content", [None, "not json"], ids=["folder", "broken"])
def test_a_state_this_port_cannot_read_refuses_the_pass(tmp_path, tools, content):
    """Stricter than Python, which would replace the file."""
    w = world(tmp_path / "rs", "rs", tools)
    lessons(w)
    if content is None:
        (w.state / "reword-attempts.json").mkdir(parents=True)
    else:
        write(w.state / "reword-attempts.json", content)
    w.fake.plan(*answers())
    before = dw.tree(w, w.root / "projects")
    done = w.run(*REWORD)
    assert done.code == 1 and "cannot be read" in json.loads(done.out)["stopped"]
    assert not w.fake.calls and dw.tree(w, w.root / "projects") == before
    assert not (w.state / "runs").exists()


@pytest.mark.skipif(WINDOWS, reason="POSIX signals")
def test_an_interrupted_run_writes_nothing(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    for w in worlds:
        pid = w.root / "pid"
        sleeper = f"open({str(pid)!r}, 'w').write(str(os.getpid())); __import__('time').sleep(60)"
        w.fake.plan({"py": sleeper})

        def session(path: Path = pid) -> int:
            return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0

        done, cleanup = dw.signal_run(w, REWORD, signal.SIGINT, session)
        cleanup()
        assert done.code != 0 and done.session_gone
    assert dw.tree(worlds[1], worlds[1].state) == dw.tree(worlds[0], worlds[0].state)
    assert dw.tree(worlds[1], worlds[1].root / "projects") == dw.tree(
        worlds[0], worlds[0].root / "projects"
    )
