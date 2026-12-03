"""`mem compact-log --hook`: the post-compaction check of the handoff block, logged as counts and flags only."""

import json
import time

import pytest
from support.launch import mem_run

SUMMARY_CHARS = 5_000_000
TIME_LIMIT = 2
OUT_LIMIT = 300
NUDGE = 'The summary lists {n} marked "not yet recorded": record each with mem remember before you continue.'

BLOCK = "Earlier text\nnot yet recorded: the cache key ignores the locale\nHANDOFF\ntask: add the retry\nstate: tests written\nnext: implement backoff\nverified: unit tests pass\nunverified: staging\nplan: docs/plans/p.md\n"


@pytest.fixture(autouse=True)
def data(tmp_path, monkeypatch):
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "d"))


def run_compact(data, stdin=None):
    payload = stdin if stdin is not None else json.dumps(data)
    return mem_run("compact-log", "--hook", stdin=payload)


def last_log(tmp_path):
    raw = (tmp_path / "d" / "hooks" / "log.jsonl").read_text().splitlines()[-1]
    return raw, json.loads(raw)


def project(tmp_path, plan=True):
    proj = tmp_path / "proj"
    (proj / "docs" / "plans").mkdir(parents=True)
    if plan:
        (proj / "docs" / "plans" / "p.md").write_text("- [ ] a\n")
    return proj


def test_logs_one_line_without_text(tmp_path):
    proj = project(tmp_path)
    r = run_compact({
        "session_id": "abc-123",
        "trigger": "auto",
        "cwd": str(proj),
        "compact_summary": BLOCK,
    })
    assert r.returncode == 0 and r.stdout == NUDGE.format(n="1 item") + "\n"  # BLOCK has one item
    raw, entry = last_log(tmp_path)
    entry.pop("t")
    entry.pop("ms")
    entry.pop("host", None)  # the host that ran the hook is not what this test checks
    assert entry == {
        "hook": "post-compact",
        "trigger": "auto",
        "session": "abc-123",
        "chars": len(BLOCK),
        "marker": True,
        "handoff": ["task", "state", "next", "verified", "unverified", "plan"],
        "plan_named": True,
        "unrecorded": 1,
        "mismatches": 0,
    }
    assert "retry" not in raw and "docs/plans" not in raw


def test_a_mismatch_is_printed(tmp_path):
    proj = project(tmp_path, plan=False)
    r = run_compact({
        "session_id": "abc-123",
        "trigger": "auto",
        "cwd": str(proj),
        "compact_summary": BLOCK,
    })
    out = r.stdout.strip("\n")
    assert (
        r.returncode == 0 and out.count("\n") == 1 and len(out) < OUT_LIMIT
    )  # nudge, then mismatch
    assert "does not exist" in out.split("\n")[1]
    assert last_log(tmp_path)[1]["mismatches"] == 1


@pytest.mark.parametrize("stdin", ["", "not json", "{}", '{"compact_summary": 5}'])
def test_bad_input_is_silent(tmp_path, stdin):
    r = run_compact(None, stdin=stdin)
    assert r.returncode == 0 and not r.stdout and not r.stderr
    data = tmp_path / "d"
    assert not data.exists() or all(
        p.relative_to(data).parts[0] == "hooks" for p in data.rglob("*") if p.is_file()
    )


@pytest.mark.parametrize("session_id", ["../x", "abc\n"])
def test_an_unsafe_session_id_is_logged_as_null(tmp_path, session_id):
    run_compact({
        "session_id": session_id,
        "trigger": "manual",
        "cwd": str(project(tmp_path)),
        "compact_summary": BLOCK,
    })
    assert last_log(tmp_path)[1]["session"] is None


def test_a_large_summary_stays_fast(tmp_path):
    started = time.monotonic()
    r = run_compact({
        "session_id": "s",
        "cwd": str(project(tmp_path)),
        "compact_summary": "x" * SUMMARY_CHARS,
    })
    assert r.returncode == 0 and time.monotonic() - started < TIME_LIMIT
    assert last_log(tmp_path)[1]["chars"] == SUMMARY_CHARS


def test_free_text_in_the_trigger_is_not_logged(tmp_path):
    run_compact({
        "session_id": "s",
        "trigger": "Keep the key sk-EXAMPLE here",
        "cwd": str(project(tmp_path)),
        "compact_summary": BLOCK,
    })
    raw, entry = last_log(tmp_path)
    assert entry["trigger"] is None and "sk-EXAMPLE" not in raw


def test_a_summary_without_a_block_prints_the_request(tmp_path):
    r = run_compact({
        "session_id": "s",
        "trigger": "manual",
        "cwd": str(project(tmp_path)),
        "compact_summary": "We fixed the parser and moved on.",
    })
    assert (
        r.returncode == 0
        and r.stdout.count("\n") == 1
        and "The summary has no handoff block" in r.stdout
    )
    entry = last_log(tmp_path)[1]
    assert entry["handoff"] == [] and entry["mismatches"] == 1 and entry["marker"] is False


@pytest.mark.parametrize(("items", "noun"), [(2, "2 items"), (1, "1 item")])
def test_unrecorded_items_get_a_nudge_first(tmp_path, items, noun):
    proj = project(tmp_path, plan=False)  # the plan line must still follow the nudge
    lines = "".join(f"not yet recorded: item {i}\n" for i in range(items))
    r = run_compact({
        "session_id": "s",
        "trigger": "auto",
        "cwd": str(proj),
        "compact_summary": lines + BLOCK.split("\n", 2)[2],
    })
    out = r.stdout.strip("\n").split("\n")
    assert out[0] == NUDGE.format(n=noun)
    assert "does not exist" in out[1] and len(r.stdout.strip("\n")) <= OUT_LIMIT


def test_no_nudge_without_items(tmp_path):
    proj = project(tmp_path)
    r = run_compact({
        "session_id": "s",
        "trigger": "auto",
        "cwd": str(proj),
        "compact_summary": "not yet recorded: none\n" + BLOCK.split("\n", 2)[2],
    })
    assert not r.stdout
