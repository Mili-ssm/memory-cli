import ast
import json
import os
import re
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli.core import headless
from memory_cli.core.headless import Raw, Session
from memory_cli.core.platform import executables
from support.executables import write_fake
from support.session_process import FakeSession, fake_session
from support.waiting import wait_until

BANNED = ("override", "batched", "TypeAliasType")
SETTINGS = Path("/s.json")  # the engine passes `str(path)`: backslashes on Windows
PLUGIN = Path("/plug")


def test_command_minimal() -> None:
    session = Session("claude", "hi", "haiku", SETTINGS)
    assert headless.command(session) == [
        "claude",
        "-p",
        "hi",
        "--model",
        "haiku",
        "--settings",
        str(SETTINGS),
        "--setting-sources",
        "project",
        "--strict-mcp-config",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
    ]


def test_command_full() -> None:
    session = Session(
        "claude",
        "hi",
        "sonnet",
        SETTINGS,
        effort="low",
        plugin_dir=PLUGIN,
        tools=("Read", "Write"),
        allowed=("Read", "Write(/w/*)"),
        disallowed=("Bash",),
        max_budget=0.25,
        agent="curator",
    )
    assert headless.command(session) == [
        "claude",
        "-p",
        "hi",
        "--model",
        "sonnet",
        "--effort",
        "low",
        "--plugin-dir",
        str(PLUGIN),
        "--settings",
        str(SETTINGS),
        "--setting-sources",
        "project",
        "--tools",
        "Read,Write",
        "--strict-mcp-config",
        "--allowedTools",
        "Read",
        "Write(/w/*)",
        "--disallowedTools",
        "Bash",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--max-budget-usd",
        "0.2500",
        "--agent",
        "curator",
    ]


def test_command_empty_tools_still_emits_the_flag() -> None:
    cmd = headless.command(Session("c", "p", "m", Path("s"), tools=()))
    assert "--tools" in cmd and not cmd[cmd.index("--tools") + 1]


def fake(tmp_path: Path, body: str) -> list[str]:
    return [str(write_fake(tmp_path, "fake", f"import sys, time\n{body}\n"))]


@pytest.mark.slow
def test_run_raw_returns_stdout(tmp_path: Path) -> None:
    raw = headless.run_raw(
        fake(tmp_path, "print('hello')"), cwd=tmp_path, env={"PATH": "/usr/bin:/bin"}, timeout=10
    )
    assert raw == Raw("hello\n", False)


def test_run_raw_kills_the_detached_session_when_interrupted(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    session = fake_session(monkeypatch, FakeSession(interrupt=KeyboardInterrupt()))
    with pytest.raises(KeyboardInterrupt):
        headless.run_raw(["claude"], cwd=tmp_path, env={}, timeout=1)
    assert session.killed
    assert session.waited


def test_run_raw_reaps_the_session_when_the_kill_of_a_timed_out_tree_is_refused(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    session = fake_session(monkeypatch, FakeSession(timed_out=True))
    session.kill_error = PermissionError("denied")
    with pytest.raises(PermissionError):
        headless.run_raw(["claude"], cwd=tmp_path, env={}, timeout=1)
    assert session.waited


@pytest.mark.slow
@pytest.mark.parametrize("errors", [None, "replace"])
def test_run_raw_timeout_keeps_partial_output(tmp_path: Path, errors: str | None) -> None:
    cmd = fake(tmp_path, "print('partial', flush=True)\ntime.sleep(5)")
    raw = headless.run_raw(  # 1 s: a loaded runner can take over 0.2 s to start Python and print
        cmd, cwd=tmp_path, env={"PATH": "/usr/bin:/bin"}, timeout=1.0, errors=errors
    )
    assert raw.timed_out
    assert raw.stdout == "partial\n"


@pytest.mark.slow
@pytest.mark.parametrize("errors", [None, "replace"])
def test_run_raw_timeout_inside_a_multibyte_character_drops_only_the_fragment(
    tmp_path: Path, errors: str | None
) -> None:
    cmd = fake(
        tmp_path, "sys.stdout.buffer.write(b'ok \\xc3')\nsys.stdout.buffer.flush()\ntime.sleep(5)"
    )
    raw = headless.run_raw(
        cmd, cwd=tmp_path, env={"PATH": "/usr/bin:/bin"}, timeout=2.0, errors=errors
    )
    assert raw == Raw("ok ", True)


def test_run_raw_missing_binary_raises(tmp_path: Path) -> None:
    with pytest.raises(OSError):
        headless.run_raw([str(tmp_path / "nope")], cwd=tmp_path, env={}, timeout=5)


def test_run_raw_reads_bytes_and_decodes_them_as_utf8_with_the_given_errors(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    started = fake_session(monkeypatch, FakeSession("caf\u00e9\r\nok \xff".encode("latin-1")))
    env = {"A": "1"}
    with pytest.raises(UnicodeDecodeError):
        headless.run_raw(["x"], cwd=tmp_path, env=env, timeout=3)
    raw = headless.run_raw(["x"], cwd=tmp_path, env=env, timeout=3, errors="replace")
    assert raw == Raw("caf\ufffd\nok \ufffd", False)  # latin-1 bytes are not UTF-8; CRLF becomes LF
    assert started.kwargs == {
        "cwd": tmp_path,
        "env": env,
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.PIPE,
    }
    assert started.communicated[-1] == (None, 3)


@pytest.mark.parametrize(
    ("partial", "errors", "expected"),
    [
        (b"ab\xffcd", "replace", "ab�cd"),
        (b"ok", None, "ok"),
        ("caf\u00e9 \u20ac".encode()[:-1], None, "caf\u00e9 "),
        (b"ok \xc3", "replace", "ok "),
        ("text", None, "text"),
        (None, None, ""),
    ],
)
def test_run_raw_timeout_decodes_partial(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    partial: bytes | str | None,
    errors: str | None,
    expected: str,
) -> None:
    fake_session(monkeypatch, FakeSession(partial=partial, timed_out=True))
    assert headless.run_raw(["x"], cwd=tmp_path, env={}, timeout=1, errors=errors) == Raw(
        expected, True
    )


def test_session_env(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    with_mem, plain = tmp_path / "withmem", tmp_path / "plain"
    for folder in (with_mem, plain):
        folder.mkdir()
    write_fake(with_mem, "mem", "")
    monkeypatch.setenv("PATH", os.pathsep.join([str(with_mem), "", str(plain)]))
    monkeypatch.setenv("KEEP_ME", "3")
    for name in ("MEM_X", "CLAUDE_PLUGIN_ROOT", "CLAUDE_PLUGIN_OPTION_Y", *headless.SESSION_VARS):
        monkeypatch.setenv(name, "v")
    env = headless.session_env()
    assert env["KEEP_ME"] == "3"
    assert env["PATH"] == str(plain)
    for gone in ("MEM_X", "CLAUDE_PLUGIN_ROOT", "CLAUDE_PLUGIN_OPTION_Y", *headless.SESSION_VARS):
        assert gone not in env


def test_source_is_python_311_safe() -> None:
    source = Path(headless.__file__).read_text(encoding="utf-8")
    ast.parse(source, feature_version=(3, 11))
    for name in BANNED:
        assert not re.search(rf"\b{re.escape(name)}\b", source), name
    assert "except*" not in source


def test_a_cmd_launcher_gets_the_prompt_on_standard_input_not_as_an_argument(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """`cmd.exe` cuts an argument at its first newline, so a `.cmd`/`.bat` target reads the prompt from stdin."""
    out = tmp_path / "seen.json"
    name = (
        "claude" if sys.platform == "win32" else "claude.cmd"
    )  # the launcher writer adds `.cmd` on Windows
    launcher = executables.write_python_launcher(
        tmp_path,
        name,
        "import json, sys\n"
        f"json.dump({{'argv': sys.argv[1:], 'stdin': sys.stdin.buffer.read().decode('utf-8')}}, open({str(out)!r}, 'w'))\n",
    )
    monkeypatch.setattr(
        executables, "WINDOWS", True
    )  # real on Windows; here only the suffix rule matters
    prompt = "line one\nline two & more | ^ %PATH%\nünï"
    session = Session(str(launcher), prompt, "m", tmp_path / "s.json")
    headless.run_raw(headless.command(session), cwd=tmp_path, env=dict(os.environ), timeout=30)
    seen = json.loads(out.read_text(encoding="utf-8"))
    assert seen["stdin"] == prompt
    assert prompt not in seen["argv"] and seen["argv"][0] == "-p" and seen["argv"][1] == "--model"


def test_a_plain_launcher_keeps_the_prompt_as_an_argument() -> None:
    cmd = headless.command(Session("/bin/claude", "p\nq", "m", Path("s")))
    assert headless._prompt_on_stdin(cmd) == (cmd, None)


@pytest.mark.parametrize(
    ("path", "rule_path"),
    [
        ("C:\\Users\\u\\Temp\\work", "//c/Users/u/Temp/work"),
        ("D:/a/b", "//d/a/b"),
        ("/home/u/work", "//home/u/work"),
    ],
)
def test_permission_path_on_windows_is_the_absolute_form_claude_code_matches(
    path: str, rule_path: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    assert headless.permission_path(path) == rule_path


def test_permission_path_on_posix_is_the_plain_slash_form(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(executables, "WINDOWS", False)
    assert headless.permission_path("/home/u/work") == "//home/u/work"
    # a backslash is a legal file name character there: it must survive
    assert headless.permission_path("/home/u/a\\b") == "//home/u/a\\b"


@pytest.mark.parametrize("char", [*list('&|<>^%"'), "\n"])
def test_a_cmd_launcher_is_refused_when_an_argument_holds_a_cmd_special_character(
    char: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    ran: list[object] = []
    monkeypatch.setattr(headless.processes, "popen_detached", lambda *a, **k: ran.append(a))
    cmd = ["claude.cmd", "-p", "prompt", "--allowedTools", f"Read(x{char}y)"]
    with pytest.raises(OSError, match=r"claude\.exe"):
        headless.run_raw(cmd, cwd=tmp_path, env={}, timeout=1)
    assert not ran


def test_a_cmd_launcher_is_refused_when_its_own_path_holds_a_cmd_special_character(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    with pytest.raises(OSError, match=r"claude\.exe"):
        headless.run_raw(["C:\\A&B\\claude.cmd", "-p"], cwd=tmp_path, env={}, timeout=1)


def test_an_exe_launcher_is_not_checked_for_cmd_special_characters(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    started = fake_session(monkeypatch)
    headless.run_raw(["claude.exe", "--x", "a&b"], cwd=tmp_path, env={}, timeout=1)
    assert started.calls


def test_run_raw_kills_the_whole_tree_on_timeout_and_keeps_the_partial_output(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    started = fake_session(monkeypatch, FakeSession(partial=b"half", timed_out=True))
    raw = headless.run_raw(["claude.exe", "-p"], cwd=tmp_path, env={}, timeout=1)
    assert raw == Raw("half", True)
    assert started.killed == [{"ignore_permission": False}]  # one tree kill, as `run_codex` does
    assert [t for _, t in started.communicated] == [1, headless.DRAIN_SECONDS]


def test_run_raw_reads_what_the_killed_tree_left(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    fake_session(monkeypatch, FakeSession(partial=None, timed_out=True, drained=b"late"))
    assert headless.run_raw(["x"], cwd=tmp_path, env={}, timeout=1) == Raw("late", True)


def test_run_raw_sends_the_prompt_of_a_cmd_launcher_on_stdin(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(executables, "WINDOWS", True)
    started = fake_session(monkeypatch)
    headless.run_raw(["claude.cmd", "-p", "hi\nthere"], cwd=tmp_path, env={}, timeout=1)
    assert started.cmd == ["claude.cmd", "-p"]
    assert started.kwargs["stdin"] == subprocess.PIPE
    assert started.communicated == [(b"hi\nthere", 1)]


@pytest.mark.slow
@pytest.mark.skipif(
    sys.platform == "win32", reason="the POSIX process group; Windows uses taskkill"
)
def test_run_raw_timeout_takes_a_grandchild_that_holds_the_pipes(tmp_path: Path) -> None:
    marker = tmp_path / "pid"
    grand = "import time; time.sleep(60)"
    child = (
        "import subprocess, sys, time, pathlib;"
        f"g = subprocess.Popen([sys.executable, '-c', {grand!r}]);"
        f"pathlib.Path({str(marker)!r}).write_text(str(g.pid));"
        "time.sleep(60)"
    )
    raw = headless.run_raw(
        [sys.executable, "-c", child], cwd=tmp_path, env=dict(os.environ), timeout=2.0
    )
    assert raw.timed_out
    grandchild = int(marker.read_text())

    def gone() -> bool:
        try:
            os.kill(grandchild, 0)
        except ProcessLookupError:
            return True
        return False

    wait_until(gone, timeout=10, message="the grandchild outlived the timeout")
