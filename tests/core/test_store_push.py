"""The opt-in push of a store's history (ADR 0048 of Agent-Skills): local bare repositories as remotes, no network."""

import ctypes
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.core.platform import locks, processes
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import sync as history_sync
from support.executables import write_fake
from support.isolation import set_home
from support.paths import ENGINE
from support.push import add_remote, git, head, list_store
from support.store import FULL_TAIL, NOTE

CONFLICT_WORDS = ("non-fast-forward", "fetch first", "failed to push", "remote.git")


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch, tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (tmp_path / "gitconfig").write_text("", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(tmp_path / "gitconfig"))
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", os.devnull)


@pytest.fixture
def store(tmp_path, monkeypatch, capsys):
    folder = tmp_path / "store"
    monkeypatch.setenv("MEM_STORE", str(folder))
    assert mem.main(["init", str(folder)]) == 0
    history_commit.init(folder)
    capsys.readouterr()
    return folder


@pytest.fixture
def remote(store, tmp_path):
    return add_remote(store, tmp_path / "remote.git")


def edit(store, text="a"):
    note = NOTE.format(claim=f"Note {text}", tail=FULL_TAIL)
    (store / "knowledge" / "notes").mkdir(exist_ok=True)
    (store / "knowledge" / "notes" / "a.md").write_text(note, encoding="utf-8")


def commit_by_hand(store, capsys):
    edit(store, f"x{time.monotonic_ns()}")
    code = mem.main(["history", "commit", "-m", "mem test"])
    out, err = capsys.readouterr()
    return code, out, err


def pending(store):
    return (store / ".git" / history_sync.PENDING_NAME).exists()


def usage_entries(tmp_path):
    return [
        json.loads(line)
        for path in (tmp_path / "mem-data").rglob("*")
        if path.is_file()
        for line in path.read_text(encoding="utf-8").splitlines()
        if '"history"' in line
    ]


def listed(store):
    list_store(os.environ, str(store.resolve()))


def test_a_listed_store_pushes_a_manual_commit(store, remote, capsys):
    listed(store)
    code, out, err = commit_by_hand(store, capsys)
    assert code == 0 and out.strip() == git(store, "rev-parse", "--short", "HEAD").strip()
    assert "mem: history: pushed" in err
    assert head(remote) == head(store)
    assert not pending(store)


def test_the_session_end_hook_pushes_silently(store, remote, capsys, monkeypatch):
    listed(store)
    edit(store)
    monkeypatch.setattr("sys.stdin", __import__("io").StringIO("{}"))
    assert mem.main(["history", "commit", "--hook"]) == 0
    assert capsys.readouterr() == ("", "")
    assert head(remote) == head(store)


def test_a_curation_pass_pushes(store, remote, capsys, monkeypatch):
    listed(store)
    edit(store)
    monkeypatch.chdir(store)
    assert mem.main(["curate", "--done"]) == 0
    assert head(remote) == head(store)
    assert git(store, "log", "-1", "--format=%s").startswith("curation pass")


def test_nothing_to_commit_but_ahead_still_pushes(store, remote, capsys):
    listed(store)
    edit(store)
    git(store, "add", "-A")
    git(store, "commit", "-q", "-m", "by hand")
    assert head(remote) != head(store)
    assert mem.main(["history", "commit"]) == 0
    out, err = capsys.readouterr()
    assert out.strip() == "nothing to commit" and "pushed" in err
    assert head(remote) == head(store)


def test_nothing_to_push_when_not_ahead(store, remote, capsys):
    listed(store)
    assert mem.main(["history", "commit"]) == 0
    assert capsys.readouterr() == ("nothing to commit\n", "")


def _unlisted(store, tmp_path, monkeypatch):
    pass


def _copy_of_a_listed_store(store, tmp_path, monkeypatch):
    listed(store)
    copy = tmp_path / "copy"
    shutil.copytree(store, copy, symlinks=True)
    monkeypatch.setenv("MEM_STORE", str(copy))
    return copy


def _blank_line(store, tmp_path, monkeypatch):
    list_store(os.environ, "", "   ")
    monkeypatch.chdir(store)


def _relative_line(store, tmp_path, monkeypatch):
    list_store(os.environ, ".", store.name)
    monkeypatch.chdir(store)
    list_store(os.environ, ".", f"../{store.name}", store.name)


def _tilde_line(store, tmp_path, monkeypatch):
    set_home(monkeypatch, tmp_path)
    list_store(os.environ, f"~/{store.name}")


def _repointed_symlink(store, tmp_path, monkeypatch):
    link = tmp_path / "link"
    link.symlink_to(store)
    list_store(os.environ, str(link))
    monkeypatch.setenv("MEM_STORE", str(link))


def _sandbox(store, tmp_path, monkeypatch):
    listed(store)
    monkeypatch.setenv("MEM_SANDBOX", "1")


NEVER = [
    _unlisted,
    _copy_of_a_listed_store,
    _blank_line,
    _relative_line,
    _tilde_line,
    _repointed_symlink,
    _sandbox,
]


@pytest.mark.parametrize("arrange", NEVER, ids=lambda f: f.__name__.strip("_"))
@pytest.mark.parametrize("point", ["history", "curate"])
@pytest.mark.usefixtures("remote")
def test_these_stores_commit_but_never_push(arrange, point, store, tmp_path, monkeypatch):
    remote = Path(git(store, "remote", "get-url", "origin").strip())
    where = arrange(store, tmp_path, monkeypatch) or store
    before, pushed = head(remote), head(where)
    edit(where)
    argv = ["history", "commit", "-m", "mem test"] if point == "history" else ["curate", "--done"]
    if point == "curate":
        monkeypatch.chdir(where)
    assert mem.main(argv) == 0
    assert head(where) != pushed
    assert head(remote) == before
    assert not pending(where)


def make_ahead_of_remote(store, remote, tmp_path):
    other = tmp_path / "other"
    subprocess.run(["git", "clone", "-q", str(remote), str(other)], check=True, capture_output=True)
    git(
        other,
        "-c",
        "user.name=o",
        "-c",
        "user.email=o@x",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "o",
    )
    git(other, "push", "-q", "origin", "HEAD")


@pytest.fixture
def stale_upstream(monkeypatch):
    """No fetch: the sync does not see the other clone's commit, so its push is the one that is rejected."""
    monkeypatch.setattr(history_sync, "_run_fetch", lambda folder, target: None)


def test_a_rejected_push_keeps_the_commit_the_exit_code_and_a_marker(
    store, remote, tmp_path, capsys, stale_upstream
):
    listed(store)
    make_ahead_of_remote(store, remote, tmp_path)
    remote_head = head(remote)
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0
    assert git(store, "log", "-1", "--format=%s").strip() == "mem test"
    assert head(remote) == remote_head and pending(store)
    assert "push rejected" in err
    assert not any(word in err for word in CONFLICT_WORDS)
    entries = [e for e in usage_entries(tmp_path) if "push" in str(e.get("warning", ""))]
    assert [e["warning"] for e in entries] == ["push rejected"]
    assert "error" not in entries[0]


def test_the_marker_clears_after_a_push_by_hand(store, remote, tmp_path, capsys, stale_upstream):
    listed(store)
    make_ahead_of_remote(store, remote, tmp_path)
    commit_by_hand(store, capsys)
    assert pending(store)
    git(store, "push", "-q", "--force", "origin", "HEAD")
    assert mem.main(["history", "commit"]) == 0
    assert not pending(store)
    assert "pushed" not in capsys.readouterr().err


def test_no_upstream_keeps_the_marker_and_says_so(store, tmp_path, capsys):
    git(store, "remote", "add", "origin", str(tmp_path / "nowhere.git"))
    listed(store)
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0 and "push no-upstream" in err and pending(store)


def test_a_detached_head_keeps_the_marker(store, remote, capsys):
    listed(store)
    git(store, "checkout", "-q", "--detach")
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0 and "push no-upstream" in err and pending(store)


def test_an_upstream_in_the_same_repository_is_refused(store, capsys):
    git(store, "branch", "side")
    git(store, "branch", "--set-upstream-to=side")
    listed(store)
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0 and "push no-upstream" in err


def test_a_busy_push_lock_skips_the_push(store, remote, capsys):
    listed(store)
    fd = locks.open_lock(store / ".git" / history_sync.PUSH_LOCK_NAME)
    locks.try_lock(fd)
    try:
        code, _, err = commit_by_hand(store, capsys)
    finally:
        locks.release(fd)
    assert code == 0 and "push" not in err
    assert head(remote) != head(store) and pending(store)


def test_a_commit_made_during_the_push_keeps_the_marker(store, remote, capsys, monkeypatch):
    listed(store)
    real = history_sync._run_push

    def push_then_another_commit(folder, target):
        outcome = real(folder, target)
        git(folder, "commit", "-q", "--allow-empty", "-m", "another session")
        return outcome

    monkeypatch.setattr(history_sync, "_run_push", push_then_another_commit)
    _, _, err = commit_by_hand(store, capsys)
    assert "mem: history: pushed" in err and pending(store)


HANG = """import subprocess, sys
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(300)"])
open({pidfile!r}, "w").write(str(child.pid))
child.wait()
"""


@pytest.fixture
def hanging_remote(store, remote, tmp_path):
    pidfile = tmp_path / "child.pid"
    script = write_fake(tmp_path, "ssh-hang", HANG.format(pidfile=str(pidfile)))
    git(store, "config", "remote.origin.url", "ssh://example.invalid/x.git")
    git(
        store, "config", "core.sshCommand", script.as_posix()
    )  # git runs it through sh: no backslashes
    return pidfile


def wait_for(condition, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(0.05)
    return False


def alive(pid):
    if sys.platform == "win32":  # `os.kill(pid, 0)` would terminate the process there
        kernel32 = ctypes.windll.kernel32  # pyright: ignore[reportAttributeAccessIssue]
        handle = kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not handle:
            return False
        code = ctypes.c_ulong()
        ok = kernel32.GetExitCodeProcess(handle, ctypes.byref(code))
        kernel32.CloseHandle(handle)
        return bool(ok) and code.value == 259  # STILL_ACTIVE
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@pytest.mark.slow
def test_a_hanging_push_is_killed_with_its_children_at_the_timeout(
    store, hanging_remote, capsys, monkeypatch
):
    listed(store)
    monkeypatch.setattr(history_sync, "PUSH_TIMEOUT", 1)
    monkeypatch.setattr(
        history_sync, "FETCH_TIMEOUT", 1
    )  # the sync fetches first, through the same hanging ssh
    started = time.monotonic()
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0 and "push timeout" in err and pending(store)
    assert time.monotonic() - started < 8
    assert not git(store, "status", "--porcelain") and not git(store, "diff", "--cached")
    assert (
        git(store, "rev-list", "--merges", "--count", "HEAD").strip() == "0"
    )  # nothing was applied
    child = int(hanging_remote.read_text(encoding="utf-8"))
    assert wait_for(lambda: not alive(child))


@pytest.mark.slow
def test_a_push_that_hangs_after_a_working_fetch_is_killed_at_its_timeout(
    store, remote, capsys, monkeypatch
):
    pidfile = remote.parent / "hook.pid"
    fake = write_fake(remote.parent, "hook-hang", HANG.format(pidfile=str(pidfile)))
    hook = (
        remote / "hooks" / "pre-receive"
    )  # git runs hooks through its own sh, which starts the fake
    hook.write_text(f'#!/bin/sh\nexec "{fake.as_posix()}"\n', encoding="utf-8")
    hook.chmod(0o755)
    listed(store)
    monkeypatch.setattr(history_sync, "PUSH_TIMEOUT", 1)
    started = time.monotonic()
    code, _, err = commit_by_hand(store, capsys)
    assert code == 0 and "push timeout" in err and pending(store)
    assert time.monotonic() - started < 8
    assert head(remote) != head(store)  # the commit stays local
    assert git(store, "log", "-1", "--format=%s").strip() == "mem test"
    assert wait_for(pidfile.exists), "the hook never ran: the push did not reach the remote"
    assert wait_for(lambda: not alive(int(pidfile.read_text(encoding="utf-8"))))


@pytest.mark.slow
@pytest.mark.skipif(
    sys.platform == "win32",
    reason="negative exit codes and sh fakes are POSIX; the Windows handler is the seam's catchable_signals",
)
@pytest.mark.parametrize(
    "signum", [getattr(signal, n) for n in ("SIGTERM", "SIGHUP") if hasattr(signal, n)]
)
def test_a_signal_to_mem_leaves_no_push_process(store, hanging_remote, signum):
    listed(store)
    edit(store)
    proc = subprocess.Popen(
        [sys.executable, "-m", "memory_cli", "history", "commit", "-m", "mem test"],
        cwd=ENGINE,
        env=os.environ.copy(),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        assert wait_for(lambda: hanging_remote.exists() and hanging_remote.read_text().strip())
        child = int(hanging_remote.read_text(encoding="utf-8"))
        proc.send_signal(signum)
        assert proc.wait(timeout=10) == -signum
        assert wait_for(lambda: not alive(child))
    finally:
        proc.kill()
        proc.wait()


def test_the_push_is_never_forced_never_prompts_and_keeps_the_user_ssh_command(
    store, remote, capsys, monkeypatch
):
    listed(store)
    monkeypatch.setenv("GIT_SSH_COMMAND", "evil")
    seen = []
    real = subprocess.Popen

    def spy(cmd, *a, **k):
        seen.append((cmd, k))
        return real(cmd, *a, **k)

    monkeypatch.setattr(subprocess, "Popen", spy)
    commit_by_hand(store, capsys)
    [(cmd, kwargs)] = [(c, k) for c, k in seen if "push" in c]
    assert "--force" not in cmd and "-f" not in cmd and "--no-follow-tags" in cmd
    assert "--recurse-submodules=no" in cmd and cmd[-2:] == ["origin", f"HEAD:{_branch(store)}"]
    env = kwargs["env"]
    assert "GIT_SSH_COMMAND" not in env and env["GIT_TERMINAL_PROMPT"] == "0"
    assert not env["GIT_ASKPASS"] and env["SSH_ASKPASS_REQUIRE"] == "never"
    assert env["LC_ALL"] == "C"
    assert kwargs["stdin"] == subprocess.DEVNULL
    assert processes.detached_kwargs().items() <= kwargs.items()


def _branch(store):
    return "refs/heads/" + git(store, "branch", "--show-current").strip()


@pytest.mark.parametrize(
    ("text", "word"),
    [
        (" ! [rejected] main -> main (fetch first)", "rejected"),
        (" ! [rejected] main -> main (non-fast-forward)", "rejected"),
        ("hint: Updates were rejected because the tip is behind", "other"),
        (" ! [remote rejected] main -> main (pre-receive hook declined)", "other"),
        (
            "git@host: Permission denied (publickey).\nfatal: Could not read from remote repository",
            "auth",
        ),
        ("fatal: could not read Username for 'https://h': terminal prompts disabled", "auth"),
        ("ssh: Could not resolve hostname h", "network"),
        ("fatal: unable to access 'https://h/x.git/': Connection refused", "network"),
        ("something git never said", "other"),
        ("", "other"),
    ],
)
def test_git_text_maps_to_one_fixed_word(text, word):
    assert history_sync._failure_word(text) == word
