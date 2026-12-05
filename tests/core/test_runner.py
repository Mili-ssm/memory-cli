import errno
import json
import os
import shutil
import stat
import sys
from pathlib import Path

import pytest
from memory_cli.core import headless, runner
from memory_cli.core.platform import executables
from support.modes import assert_mode
from support.session_process import FakeSession, fake_session
from support.waiting import wait_until


def _link_target(link: Path) -> Path:
    """Where a symlink points; Windows reports it with a long-path prefix."""
    return Path(str(link.readlink()).removeprefix("\\\\?\\"))


def codex_file(path: Path) -> Path:
    if sys.platform == "win32":
        path = path.with_name(
            path.name + ".exe"
        )  # Windows runs a file by its suffix, there is no execute bit
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\n", encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


@pytest.fixture
def clean(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> Path:
    for var in ("MEM_RUNNER", "MEM_RUNNER_OPTION", "MEM_CODEX", "CODEX_HOME"):
        monkeypatch.delenv(var, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("PATH", str(tmp_path / "emptybin"))
    return tmp_path


def test_default_is_claude(clean: Path) -> None:
    assert runner.resolve_runner(None) == "claude"


def test_precedence_each_source(clean: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    conf = clean / "mem-config" / "agent-memory"
    conf.mkdir(parents=True)
    (conf / "runner").write_text(" codex \nclaude\n", encoding="utf-8")
    monkeypatch.setenv("MEM_RUNNER_OPTION", "claude")
    assert runner.resolve_runner(None) == "codex"  # config file beats the plugin option
    monkeypatch.setenv("MEM_RUNNER", "claude")
    assert runner.resolve_runner(None) == "claude"  # env beats the file
    assert runner.resolve_runner("codex") == "codex"  # flag beats env
    (conf / "runner").unlink()
    monkeypatch.delenv("MEM_RUNNER")
    monkeypatch.setenv("MEM_RUNNER_OPTION", "codex")
    assert runner.resolve_runner(None) == "codex"


def test_empty_values_count_as_unset(clean: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("MEM_RUNNER", "")
    monkeypatch.setenv("MEM_RUNNER_OPTION", "codex")
    assert runner.resolve_runner("") == "codex"


@pytest.mark.parametrize(
    ("flag", "env", "source"),
    [
        ("gpt", None, "--runner"),
        (None, "MEM_RUNNER", "MEM_RUNNER"),
        (None, "MEM_RUNNER_OPTION", "MEM_RUNNER_OPTION"),
    ],
)
def test_invalid_names_its_source(
    clean: Path, monkeypatch: pytest.MonkeyPatch, flag: str | None, env: str | None, source: str
) -> None:
    if env:
        monkeypatch.setenv(env, "bad")
    with pytest.raises(ValueError, match=source):
        runner.resolve_runner(flag)


def test_invalid_in_config_file(clean: Path) -> None:
    conf = clean / "mem-config" / "agent-memory"
    conf.mkdir(parents=True)
    (conf / "runner").write_text("bad\n", encoding="utf-8")
    with pytest.raises(ValueError, match="config file"):
        runner.resolve_runner(None)


def test_find_codex_env_first(clean: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    mine = codex_file(clean / "mine" / "codex")
    monkeypatch.setenv("MEM_CODEX", str(mine))
    assert runner.find_codex() == str(mine)


def test_find_codex_on_path_before_extension(clean: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    on_path = codex_file(clean / "bin" / "codex")
    codex_file(
        clean
        / "home"
        / ".vscode"
        / "extensions"
        / "openai.chatgpt-1.0.0-linux-x64"
        / "bin"
        / "linux-x64"
        / "codex"
    )
    monkeypatch.setenv("PATH", str(clean / "bin"))
    assert os.path.normcase(runner.find_codex() or "") == os.path.normcase(
        str(on_path)
    )  # `which` returns PATHEXT case


def test_find_codex_newest_extension(clean: Path) -> None:
    ext = clean / "home" / ".vscode" / "extensions"
    codex_file(ext / "openai.chatgpt-26.999.1-linux-x64" / "bin" / "linux-x64" / "codex")
    newest = codex_file(
        ext / "openai.chatgpt-26.1120.41243-linux-x64" / "bin" / "linux-x64" / "codex"
    )
    other = (
        clean
        / "home"
        / ".vscode-server"
        / "extensions"
        / "openai.chatgpt-27.1.1-linux-x64"
        / "bin"
        / "linux-x64"
        / "codex"
    )
    other.parent.mkdir(parents=True)
    other.write_text("", encoding="utf-8")  # not executable: skipped
    assert runner.find_codex() == str(newest)


def test_find_codex_none(clean: Path) -> None:
    assert runner.find_codex() is None


def session(model: str = "sonnet", effort: str | None = "high") -> headless.Session:
    return headless.Session(
        "claude",
        "p",
        model,
        Path("/s.json"),
        effort=effort,
        tools=("Bash",),
        allowed=("Bash(mem x)",),
        disallowed=("Write",),
        max_budget=1.0,
        agent="a",
        plugin_dir=Path("/pl"),
    )


def test_codex_command_read_only(tmp_path: Path) -> None:
    assert runner.codex_command(session(), "/c/codex", tmp_path, writes=False) == [
        "/c/codex", "exec", "--json", "--ephemeral", "--ignore-user-config", "--disable", "hooks",
        "--skip-git-repo-check", "-s", "read-only", "-C", str(tmp_path), "-m", "gpt-6.1-terra",
        "-c", "model_reasoning_effort=medium", "-",
    ]  # fmt: skip


def test_codex_command_writes(tmp_path: Path) -> None:
    cmd = runner.codex_command(session("haiku", "low"), "codex", tmp_path, writes=True)
    assert cmd[cmd.index("-s") + 1] == "workspace-write"
    assert cmd[cmd.index("-m") + 1] == "gpt-6-luna"
    assert cmd[-3:] == ["-c", "model_reasoning_effort=low", "-"]


def test_codex_env(clean: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    real_bin = clean / "realbin"
    real_bin.mkdir()
    mem = real_bin / (
        "mem.exe" if sys.platform == "win32" else "mem"
    )  # a Windows program is found by suffix
    mem.write_text("", encoding="utf-8")
    mem.chmod(0o755)
    monkeypatch.setenv("PATH", f"{real_bin}{os.pathsep}/usr/bin")
    monkeypatch.setenv("MEM_STORE", "/store")
    monkeypatch.setenv("CLAUDE_PLUGIN_ROOT", "/p")
    run = clean / "run"
    env = runner.codex_env(run)
    assert env["HOME"] == str(run / "home")
    for var in ("XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        assert Path(env[var]).is_relative_to(run)
    assert not [k for k in env if k.startswith(("MEM_", "CLAUDE_PLUGIN"))]
    assert str(real_bin) not in env["PATH"].split(os.pathsep)


def test_codex_home_is_clean_with_only_an_auth_symlink(
    clean: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    real = clean / "home" / ".codex"
    real.mkdir(parents=True)
    (real / "auth.json").write_text("{}", encoding="utf-8")
    (real / "AGENTS.md").write_text("owner rules", encoding="utf-8")
    run = clean / "run"
    home = Path(runner.codex_env(run)["CODEX_HOME"])
    assert home == run / "codex-home"
    assert_mode(home, runner.PRIVATE_MODE)
    assert [p.name for p in home.iterdir()] == ["auth.json"]
    assert (home / "auth.json").is_symlink()
    assert _link_target(home / "auth.json") == real / "auth.json"
    runner.codex_env(run)  # a second call keeps the same folder


def test_codex_home_uses_an_explicit_real_codex_home(
    clean: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    elsewhere = clean / "elsewhere"
    elsewhere.mkdir()
    (elsewhere / "auth.json").write_text("{}", encoding="utf-8")
    monkeypatch.setenv("CODEX_HOME", str(elsewhere))
    env = runner.codex_env(clean / "run")
    assert _link_target(Path(env["CODEX_HOME"]) / "auth.json") == elsewhere / "auth.json"


def test_codex_home_without_a_real_auth_has_no_link(clean: Path) -> None:
    home = Path(runner.codex_env(clean / "run")["CODEX_HOME"])
    assert home.is_dir()
    assert list(home.iterdir()) == []


def test_unmapped_pair_names_it() -> None:
    with pytest.raises(ValueError, match=r"opus.*max"):
        runner.codex_command(session("opus", "max"), "codex", Path("/r"), writes=False)


def test_no_effort_maps_to_medium() -> None:
    assert runner.codex_model(session("sonnet", None)) == ("gpt-6.1-terra", "low")


def test_mem_codex_missing_or_not_executable_falls_through(
    clean: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("MEM_CODEX", str(clean / "nope"))
    assert runner.find_codex() is None
    plain = clean / "plain"
    plain.write_text("", encoding="utf-8")
    monkeypatch.setenv("MEM_CODEX", str(plain))
    on_path = codex_file(clean / "emptybin" / "codex")
    assert os.path.normcase(runner.find_codex() or "") == os.path.normcase(
        str(on_path)
    )  # `which` returns PATHEXT case


def stream(*events: dict) -> str:
    return "\n".join(json.dumps(e) for e in events) + "\n"


MESSAGE = {"type": "item.completed", "item": {"type": "agent_message", "text": "first"}}
FINAL = {"type": "item.completed", "item": {"type": "agent_message", "text": "done"}}
COMMAND = {
    "type": "item.completed",
    "item": {"type": "command_execution", "command": "ls", "exit_code": 2},
}
TOKENS = 107
USAGE = {
    "input_tokens": 100,
    "cached_input_tokens": 80,
    "output_tokens": 7,
    "reasoning_output_tokens": 3,
}
COMPLETED = {"type": "turn.completed", "usage": USAGE}


def test_parse_codex_success() -> None:
    out = runner.parse_codex(
        stream({"type": "thread.started"}, MESSAGE, COMMAND, FINAL, COMPLETED), 0
    )
    assert out == runner.Outcome(True, "done", TOKENS, 0.0, [("ls", 2)], "")
    assert not runner.parse_codex(
        stream(MESSAGE, {"type": "error", "message": "x"}, FINAL, COMPLETED), 0
    ).error


def test_parse_codex_turn_failed() -> None:
    failed = {"type": "turn.failed", "error": {"message": "boom"}}
    out = runner.parse_codex(stream(MESSAGE, {"type": "error", "message": "net"}, failed), 1)
    assert not out.has_result
    assert out.error == "error; turn.failed; exit 1"


def test_parse_codex_truncated_by_timeout() -> None:
    out = runner.parse_codex(stream(MESSAGE) + '{"type": "turn.compl', None, timed_out=True)
    assert not out.has_result
    assert out.text == "first"
    assert out.error == "the session timed out"


def test_parse_codex_no_agent_message() -> None:
    out = runner.parse_codex(stream(COMPLETED), 0)
    assert not out.has_result
    assert out.error == "no final message"
    assert out.tokens == TOKENS


def test_parse_codex_nonzero_exit_is_not_a_result() -> None:
    assert not runner.parse_codex(stream(FINAL, COMPLETED), 3).has_result


def test_parse_codex_reports_stderr_without_its_contents() -> None:
    out = runner.parse_codex("", 2, "error: unknown flag")
    assert out.error == "the session did not complete; exit 2; stderr present"


def test_claude_outcome() -> None:
    final = {
        "type": "result", "result": "ok", "is_error": False, "total_cost_usd": 0.25,
        "usage": {"input_tokens": 10, "cache_creation_input_tokens": 5, "cache_read_input_tokens": 99, "output_tokens": 2},
    }  # fmt: skip
    assert runner.claude_outcome(stream({"type": "assistant"}, final)) == runner.Outcome(
        True, "ok", 17, 0.25
    )


def test_claude_outcome_error_and_missing() -> None:
    bad = runner.claude_outcome(stream({"type": "result", "result": "limit", "is_error": True}))
    assert not bad.has_result
    assert bad.error == "limit"
    assert runner.claude_outcome("not json\n") == runner.Outcome(False, error="no result event")


def test_run_codex_passes_prompt_on_stdin(tmp_path: Path) -> None:
    raw = runner.run_codex(
        ["cat"], "hello", cwd=tmp_path, env={"PATH": os.environ.get("PATH", "")}, timeout=30
    )
    assert raw == runner.CodexRaw("hello", False, 0, "")


def test_run_codex_kills_the_detached_session_when_interrupted(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    session = fake_session(monkeypatch, FakeSession(interrupt=KeyboardInterrupt()))
    with pytest.raises(KeyboardInterrupt):
        runner.run_codex(["codex"], "p", cwd=tmp_path, env={}, timeout=1)
    assert session.killed
    assert session.waited


@pytest.mark.parametrize(
    "cmd",
    [
        ["codex.cmd", "exec", "-c", "model=a&b"],
        ["codex.cmd", "exec", "--x", "50%"],
        ["C:\\Users\\A&B\\codex.cmd", "exec"],  # the program path counts too
        ["codex.bat", "exec", "line\nbreak"],
    ],
)
def test_run_codex_refuses_a_cmd_launcher_when_cmd_exe_would_reread_its_command(
    cmd: list[str], tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    started: list[object] = []
    monkeypatch.setattr(runner.processes, "popen_detached", lambda *a, **k: started.append(a))
    with pytest.raises(OSError, match=r"cmd\.exe"):
        runner.run_codex(cmd, "p", cwd=tmp_path, env={}, timeout=1)
    assert not started


def test_run_codex_does_not_check_an_exe_launcher_for_cmd_special_characters(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    started: list[object] = []

    def stop(*args: object, **kwargs: object) -> None:
        started.append(args)
        raise FileNotFoundError

    monkeypatch.setattr(runner.processes, "popen_detached", stop)
    with pytest.raises(FileNotFoundError):
        runner.run_codex(["codex.exe", "-c", "model=a&b"], "p", cwd=tmp_path, env={}, timeout=1)
    assert started


@pytest.mark.slow
def test_run_codex_captures_stderr_and_decodes_utf8(tmp_path: Path) -> None:
    cmd = ["sh", "-c", "printf '\\303\\251 \\377'; printf 'bad flag' >&2; exit 2"]
    raw = runner.run_codex(
        cmd, "", cwd=tmp_path, env={"PATH": os.environ.get("PATH", "")}, timeout=30
    )
    assert raw == runner.CodexRaw("\u00e9 \ufffd", False, 2, "bad flag")


@pytest.mark.slow
def test_run_codex_timeout_keeps_partial(tmp_path: Path) -> None:
    raw = runner.run_codex(
        [sys.executable, "-u", "-c", "import time; print('partial', flush=True); time.sleep(30)"],
        "",
        cwd=tmp_path,
        env=os.environ.copy(),
        timeout=1,
    )
    assert raw == runner.CodexRaw("partial\n", True, None, "")


def _auth(account: str, token: str) -> str:
    return json.dumps({
        "tokens": {"account_id": account, "access_token": token, "refresh_token": token}
    })


OLD_AUTH = _auth("acct", "old")
NEW_AUTH = _auth("acct", "new")


def _auth_world(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> tuple[Path, Path, Path]:
    """(run folder, real auth.json, the per-run auth.json) with the real file holding an old token."""
    real_home = tmp_path / "codex"
    real_home.mkdir()
    real = real_home / "auth.json"
    real.write_text(OLD_AUTH, encoding="utf-8")
    os.utime(real, (1, 1))
    monkeypatch.setenv("CODEX_HOME", str(real_home))
    run_dir = tmp_path / "run"
    runner.codex_env(run_dir)
    return run_dir, real, run_dir / "codex-home" / "auth.json"


def _replace_auth(fresh: Path, content: str) -> None:
    tmp = fresh.with_name("auth.tmp")
    tmp.write_text(content, encoding="utf-8")
    tmp.replace(fresh)  # write-temp-then-rename: the symlink becomes a regular file


def test_sync_auth_in_place_write_needs_no_sync(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    fresh.write_text(NEW_AUTH, encoding="utf-8")  # through the link
    assert fresh.is_symlink()
    assert runner.sync_auth(run_dir) is False
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(NEW_AUTH)


def test_sync_auth_rename_replace_updates_the_real_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    _replace_auth(fresh, NEW_AUTH)
    assert runner.sync_auth(run_dir) is True
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(NEW_AUTH)
    assert_mode(real, stat.S_IRUSR | stat.S_IWUSR)
    assert not real.is_symlink()
    assert [p.name for p in real.parent.iterdir()] == ["auth.json"]


def test_sync_auth_ignores_invalid_json(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    _replace_auth(fresh, "{not json")
    assert runner.sync_auth(run_dir) is False
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(OLD_AUTH)


@pytest.mark.parametrize(
    "planted",
    [
        _auth("other", "new"),
        "{}",
        json.dumps({"tokens": {"account_id": "acct"}}),
        "[1, 2]",
        '"abc"',
        "null",
        '{"tokens": "x"}',
    ],
    ids=["other-account", "empty", "no-tokens", "list", "string", "null", "tokens-string"],
)
def test_sync_auth_refuses_a_file_that_is_not_a_refresh(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, planted: str
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    _replace_auth(fresh, planted)  # a model could write anything in its writable root
    assert runner.sync_auth(run_dir) is False
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(OLD_AUTH)


def test_sync_auth_ignores_an_older_file(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    _replace_auth(fresh, NEW_AUTH)
    os.utime(fresh, (1, 1))
    os.utime(real, (5, 5))
    assert runner.sync_auth(run_dir) is False
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(OLD_AUTH)


def test_sync_auth_refuses_a_symlinked_real_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    target = tmp_path / "elsewhere.json"
    target.write_text(OLD_AUTH, encoding="utf-8")
    real.unlink()
    real.symlink_to(target)
    _replace_auth(fresh, NEW_AUTH)
    assert runner.sync_auth(run_dir) is False
    assert json.loads(target.read_text(encoding="utf-8")) == json.loads(OLD_AUTH)


def test_drop_codex_home_leaves_no_credential_copy(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    _replace_auth(fresh, NEW_AUTH)
    runner.sync_auth(run_dir)
    runner.drop_codex_home(run_dir)
    assert not (run_dir / "codex-home").exists()
    assert json.loads(real.read_text(encoding="utf-8")) == json.loads(NEW_AUTH)


def test_drop_codex_home_keeps_a_token_it_could_not_sync(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    target = real.with_name("auth-target.json")
    real.rename(target)
    real.symlink_to(target)  # a symlinked real auth.json: sync_auth refuses it
    _replace_auth(fresh, NEW_AUTH)
    assert runner.sync_auth(run_dir) is False
    runner.drop_codex_home(run_dir)
    assert json.loads(fresh.read_text(encoding="utf-8")) == json.loads(NEW_AUTH)


def test_codex_failure_does_not_expose_sensitive_error_text() -> None:
    secret = "fixture-secret-token"
    out = runner.parse_codex(stream({"type": "error", "message": secret}), 1, secret)
    assert secret not in out.error
    assert "exit 1" in out.error


@pytest.mark.slow
def test_codex_timeout_terminates_child_holding_pipe(tmp_path: Path) -> None:
    pidfile = tmp_path / "child.pid"
    script = (
        "import subprocess,sys,time; "
        "p=subprocess.Popen([sys.executable,'-c','import time; time.sleep(30)']); "
        "open(sys.argv[1],'w').write(str(p.pid)); print('ready',flush=True); time.sleep(30)"
    )
    raw = runner.run_codex(
        [sys.executable, "-c", script, str(pidfile)],
        "",
        cwd=tmp_path,
        env=os.environ.copy(),
        timeout=1,
    )
    assert raw.timed_out and "ready" in raw.stdout
    pid = int(pidfile.read_text())
    status = Path(f"/proc/{pid}/stat")
    # SIGKILL to the group is delivered asynchronously: under load the child can
    # still read as running for a moment, so poll briefly instead of reading once

    def reaped():
        try:
            return status.read_text(encoding="utf-8").split()[2] == "Z"
        except (FileNotFoundError, ProcessLookupError):
            return True

    wait_until(reaped, timeout=2, message="the child still runs after the group kill")


def test_codex_env_copies_auth_with_mode_0600_when_symlinks_are_refused(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, _ = _auth_world(tmp_path, monkeypatch)
    real.write_text(OLD_AUTH, encoding="utf-8")
    shutil.rmtree(run_dir / "codex-home")

    def refuse(self: Path, *args: object, **kwargs: object) -> None:
        raise OSError(1314, "A required privilege is not held by the client")

    monkeypatch.setattr(Path, "symlink_to", refuse)
    monkeypatch.setattr(runner, "WINDOWS", True)
    env = runner.codex_env(run_dir)
    copy = Path(env["CODEX_HOME"]) / "auth.json"
    assert not copy.is_symlink() and copy.read_text(encoding="utf-8") == OLD_AUTH
    if os.name == "posix":
        assert copy.stat().st_mode & 0o777 == 0o600


def test_codex_env_on_posix_fails_when_the_symlink_is_refused_and_copies_nothing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, _ = _auth_world(tmp_path, monkeypatch)
    real.write_text(OLD_AUTH, encoding="utf-8")
    shutil.rmtree(run_dir / "codex-home")

    def refuse(self: Path, *args: object, **kwargs: object) -> None:
        raise PermissionError(1, "Operation not permitted")

    monkeypatch.setattr(Path, "symlink_to", refuse)
    monkeypatch.setattr(runner, "WINDOWS", False)
    with pytest.raises(PermissionError):
        runner.codex_env(run_dir)
    assert not (run_dir / "codex-home" / "auth.json").exists()


def test_drop_codex_home_removes_an_unrefreshed_copy_beside_a_symlinked_real_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir, real, fresh = _auth_world(tmp_path, monkeypatch)
    target = real.with_name("auth-target.json")
    real.rename(target)
    real.symlink_to(target)
    _replace_auth(fresh, OLD_AUTH)  # the Windows fallback copy, token not refreshed
    runner.drop_codex_home(run_dir)
    assert not (run_dir / "codex-home").exists()


def test_drop_codex_home_retries_then_logs_instead_of_hiding_a_failure(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    run_dir, _, _ = _auth_world(tmp_path, monkeypatch)
    monkeypatch.setattr(runner, "_REMOVE_DELAY", 0)
    calls = []

    def busy(path: object) -> None:
        calls.append(path)
        raise PermissionError("in use")

    monkeypatch.setattr(runner.shutil, "rmtree", busy)
    runner.drop_codex_home(run_dir)
    assert len(calls) == runner._REMOVE_TRIES
    assert "could not remove" in capsys.readouterr().err


def test_drop_codex_home_succeeds_when_a_retry_gets_through(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    run_dir, _, _ = _auth_world(tmp_path, monkeypatch)
    monkeypatch.setattr(runner, "_REMOVE_DELAY", 0)
    real_rmtree = shutil.rmtree
    calls = []

    def flaky(path: Path) -> None:
        calls.append(path)
        if len(calls) < 3:
            raise PermissionError("in use")
        real_rmtree(path)

    monkeypatch.setattr(runner.shutil, "rmtree", flaky)
    runner.drop_codex_home(run_dir)
    assert len(calls) == 3 and not (run_dir / "codex-home").exists()
    assert not capsys.readouterr().err


def test_the_private_auth_copy_is_not_written_through_a_link(tmp_path: Path) -> None:
    victim = tmp_path / "victim"
    victim.write_text("keep", encoding="utf-8")
    target = tmp_path / "auth.json"
    target.symlink_to(victim)
    source = tmp_path / "real-auth.json"
    source.write_text(OLD_AUTH, encoding="utf-8")
    with pytest.raises(OSError) as refused:  # ELOOP from `O_NOFOLLOW`, the same on Windows
        runner._copy_private(source, target)
    assert refused.value.errno == errno.ELOOP
    assert victim.read_text(encoding="utf-8") == "keep"
