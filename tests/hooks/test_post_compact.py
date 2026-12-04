"""`mem hook post-compact`: ports of `plugins/memory/tests/hooks/test_compact_log.py`, the post-compact case of
`test_plugin_shell.py` and the `post-*` cases of `golden/golden_cases.py` (each test is named after the plugin test it
mirrors). The hook's output equals `mem compact-log --hook` for the same input."""

import json
import os
import subprocess
import sys
import threading
import time

import pytest
from memory_cli.hooks import dispatch, post_compact
from memory_cli.mem import main
from memory_cli.session import compact_log

SUMMARY_CHARS = 5_000_000
NUDGE = 'The summary lists 1 item marked "not yet recorded": record each with mem remember before you continue.'
BLOCK = "Earlier text\nnot yet recorded: the cache key ignores the locale\nHANDOFF\ntask: add the retry\nstate: tests written\nnext: implement backoff\nverified: unit tests pass\nunverified: staging\nplan: docs/plans/p.md\n"


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    for name in (
        "MEM_STORE",
        "MEM_MEMORIES",
        "CLAUDE_PLUGIN_OPTION_STORE",
        "CLAUDE_PLUGIN_OPTION_MEMORIES",
        "XDG_STATE_HOME",
        "LOCALAPPDATA",
        dispatch.HOST_ENV,
    ):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "d"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "c"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "share"))


@pytest.fixture
def stdin(tmp_path):
    """`feed(text)` returns an open descriptor, closed after the test."""
    opened = []

    def feed(text):
        path = tmp_path / f"stdin{len(opened)}"
        path.write_text(text, encoding="utf-8", newline="\n")
        opened.append(os.open(path, os.O_RDONLY))
        return opened[-1]

    yield feed
    for fd in opened:
        os.close(fd)


def hook(stdin, capsys, payload):
    text = payload if isinstance(payload, str) else json.dumps(payload)
    assert dispatch.run(["post-compact"], stdin_fd=stdin(text), deadline=2) == 0
    out = capsys.readouterr()
    assert not out.err
    return out.out


def expected_text(monkeypatch, capsys, payload):
    """What `mem compact-log --hook` prints for the same input."""
    import io  # ruff: ignore[import-outside-top-level]

    text = payload if isinstance(payload, str) else json.dumps(payload)
    monkeypatch.setattr("sys.stdin", io.StringIO(text))
    assert main(["compact-log", "--hook"]) == 0
    return capsys.readouterr().out


def last_log(tmp_path):
    raw = (tmp_path / "d" / "hooks" / "log.jsonl").read_text().splitlines()[-1]
    return raw, json.loads(raw)


def project(tmp_path, plan=True):
    proj = tmp_path / "proj"
    (proj / "docs" / "plans").mkdir(parents=True, exist_ok=True)
    if plan:
        (proj / "docs" / "plans" / "p.md").write_text("- [ ] a\n")
    return proj


def data(proj, **extra):
    return {
        "session_id": "abc-123",
        "trigger": "auto",
        "cwd": str(proj),
        "compact_summary": BLOCK,
    } | extra


def test_logs_one_line_without_text(tmp_path, stdin, capsys):
    out = hook(stdin, capsys, data(project(tmp_path)))
    assert out.strip("\n") == NUDGE
    raw, entry = last_log(tmp_path)
    entry.pop("t")
    entry.pop("ms")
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


def test_a_mismatch_is_printed(tmp_path, stdin, capsys):
    out = hook(stdin, capsys, data(project(tmp_path, plan=False))).strip("\n")
    lines = out.splitlines()
    assert len(lines) == 2 and lines[0] == NUDGE  # the nudge comes first
    assert "does not exist" in lines[1] and len(out) < compact_log.OUT_LIMIT
    assert last_log(tmp_path)[1]["mismatches"] == 1


@pytest.mark.parametrize("raw", ["", "not json", "{}", '{"compact_summary": 5}'])
def test_bad_input_is_silent(tmp_path, stdin, capsys, raw):
    assert not hook(stdin, capsys, raw)
    data_dir = tmp_path / "d"
    assert not data_dir.exists() or all(
        p.relative_to(data_dir).parts[0] == "hooks" for p in data_dir.rglob("*") if p.is_file()
    )


@pytest.mark.parametrize(
    "session_id",
    [
        pytest.param("../x", id="test_an_unsafe_session_id_is_logged_as_null"),
        pytest.param("abc\n", id="test_a_session_id_with_a_trailing_newline_is_logged_as_null"),
    ],
)
def test_an_unsafe_session_id_is_logged_as_null(tmp_path, stdin, capsys, session_id):
    hook(stdin, capsys, data(project(tmp_path), session_id=session_id, trigger="manual"))
    assert last_log(tmp_path)[1]["session"] is None


def test_a_large_summary_stays_fast(tmp_path, stdin, capsys):
    started = time.monotonic()
    hook(stdin, capsys, data(project(tmp_path), compact_summary="x" * SUMMARY_CHARS))
    assert time.monotonic() - started < post_compact.TIME_LIMIT / 2
    assert last_log(tmp_path)[1]["chars"] == SUMMARY_CHARS


def test_free_text_in_the_trigger_is_not_logged(tmp_path, stdin, capsys):
    hook(stdin, capsys, data(project(tmp_path), trigger="Keep the key sk-EXAMPLE here"))
    raw, entry = last_log(tmp_path)
    assert entry["trigger"] is None and "sk-EXAMPLE" not in raw


def test_a_summary_without_a_block_prints_the_request(tmp_path, stdin, capsys):
    out = hook(
        stdin, capsys, data(project(tmp_path), compact_summary="We fixed the parser and moved on.")
    )
    assert out.count("\n") == 1 and "The summary has no handoff block" in out
    entry = last_log(tmp_path)[1]
    assert entry["handoff"] == [] and entry["mismatches"] == 1 and entry["marker"] is False


def test_post_compact_is_registered():
    from memory_cli.hooks import registry  # ruff: ignore[import-outside-top-level]

    assert "post-compact" in registry.events() and "post-compact" in registry.RAW_INPUT


def test_post_compact_cases_print_what_compact_log_prints(tmp_path, stdin, capsys, monkeypatch):
    """The complete block, a summary with no block, a mismatch, and bad input: the same text and log line."""
    cases = [
        data(project(tmp_path)),
        data(project(tmp_path), compact_summary="No block here."),
        data(project(tmp_path, plan=False)),
        "not json",
        "",
    ]
    for payload in cases:
        expected = expected_text(monkeypatch, capsys, payload)
        assert hook(stdin, capsys, payload) == expected


def test_post_compact_failure_keeps_exit_0_and_prints_nothing(tmp_path, stdin, capsys, monkeypatch):
    def boom(*_args, **_kwargs):
        raise RuntimeError

    monkeypatch.setattr(compact_log, "check", boom)
    assert not hook(stdin, capsys, data(project(tmp_path)))


def test_a_check_that_hangs_is_dropped_at_a_shortened_limit(tmp_path, stdin, capsys, monkeypatch):
    """A check that never ends: the hook stops waiting at the limit (shortened here), prints nothing, returns 0."""
    release = threading.Event()

    def hang(*_args, **_kwargs):
        release.wait(30)
        return "late output"

    monkeypatch.setattr(compact_log, "check", hang)
    monkeypatch.setattr(post_compact, "TIME_LIMIT", 0.3)
    started = time.monotonic()
    try:
        assert not hook(stdin, capsys, data(project(tmp_path)))
        assert time.monotonic() - started < 3
    finally:
        release.set()


def test_the_limit_is_4_seconds():
    assert pytest.approx(4.0) == post_compact.TIME_LIMIT


def test_the_limit_counts_the_stdin_wait(tmp_path, capsys, monkeypatch):
    """Stdin held open and a check that never ends: the whole hook stops at the limit (shortened), not stdin + limit."""
    release = threading.Event()

    def hang(*_args, **_kwargs):
        release.wait(30)
        return "late output"

    monkeypatch.setattr(compact_log, "check", hang)
    monkeypatch.setattr(post_compact, "TIME_LIMIT", 1.0)
    read_end, write_end = os.pipe()
    started = time.monotonic()
    try:
        assert dispatch.run(["post-compact"], stdin_fd=read_end, deadline=0.8) == 0
        assert time.monotonic() - started < 1.5
        assert not capsys.readouterr().out
    finally:
        release.set()
        # write end first: EOF ends the reader thread's `os.read`; on Windows, closing the read end while that read
        # is pending blocks on the descriptor's lock and hangs the test
        os.close(write_end)
        os.close(read_end)


@pytest.mark.parametrize("complete", [True, False])
def test_post_compact_as_a_process(tmp_path, complete):
    """`python -m memory_cli hook post-compact`: exact stdout bytes, exit 0, empty stderr."""
    proj = project(tmp_path, plan=complete)
    summary = BLOCK if complete else "We fixed the parser and moved on."
    done = subprocess.run(
        [sys.executable, "-m", "memory_cli", "hook", "post-compact"],
        input=json.dumps(data(proj, compact_summary=summary)).encode(),
        capture_output=True,
        timeout=30,
        check=False,
    )
    assert done.returncode == 0 and done.stderr == b""
    if complete:
        assert done.stdout == (NUDGE + "\n").encode()
    else:
        assert (
            done.stdout
            == b"The summary has no handoff block: state the task, its state and the next step before you continue.\n"
        )
