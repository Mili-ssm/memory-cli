"""The spec and the runner of `claude -p` sessions, shared by every builder that starts one.

Standard library only; it imports no plugin module."""

from __future__ import annotations

import codecs
import json
import math
import os
import re
import subprocess
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, NamedTuple

from memory_cli.core.platform import executables, processes

if TYPE_CHECKING:
    from collections.abc import Iterator
    from pathlib import Path

SESSION_VARS = (
    "CLAUDE_ENV_FILE",
    "CLAUDE_PID",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
)


@dataclass(frozen=True)
class Session:
    claude: str
    prompt: str
    model: str
    settings: Path
    effort: str | None = None
    plugin_dir: Path | None = None
    tools: tuple[str, ...] | None = None
    allowed: tuple[str, ...] = ()
    disallowed: tuple[str, ...] = ()
    max_budget: float | None = None
    agent: str | None = None


DRAIN_SECONDS = 2  # after a timeout, how long the killed session's output is read once more


class Raw(NamedTuple):
    stdout: str
    timed_out: bool


def _flag(name: str, value: object | None) -> list[str]:
    return [] if value is None else [name, str(value)]


def _values(name: str, values: tuple[str, ...]) -> list[str]:
    return [name, *values] if values else []


def command(session: Session) -> list[str]:
    """The argv of a session. The CLI reads flags by name, so the order is canonical, not any builder's old one."""
    tools = None if session.tools is None else ",".join(session.tools)
    budget = None if session.max_budget is None else f"{session.max_budget:.4f}"
    return [
        session.claude,
        "-p",
        session.prompt,
        "--model",
        session.model,
        *_flag("--effort", session.effort),
        *_flag("--plugin-dir", session.plugin_dir),
        "--settings",
        str(session.settings),
        "--setting-sources",
        "project",
        *_flag("--tools", tools),
        "--strict-mcp-config",
        *_values("--allowedTools", session.allowed),
        *_values("--disallowedTools", session.disallowed),
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        *_flag("--max-budget-usd", budget),
        *_flag("--agent", session.agent),
    ]


def _prompt_on_stdin(cmd: list[str]) -> tuple[list[str], str | None]:
    """For a Windows `.cmd`/`.bat` launcher (npm's `claude.cmd`), `cmd` without the `-p` prompt and that prompt: `cmd.exe`
    cuts an argument at its first newline. Any other `cmd` comes back unchanged with None."""
    if not executables.is_script(cmd[0]) or "-p" not in cmd[1:]:
        return cmd, None
    at = cmd.index("-p", 1) + 1
    if at >= len(cmd):
        return cmd, None
    return [*cmd[:at], *cmd[at + 1 :]], cmd[at]


def permission_path(path: str | Path) -> str:
    """`path` (absolute) as Claude Code matches it in a `Read(...)`, `Write(...)` or `Edit(...)` rule: `//` and the path
    in POSIX form, and on Windows `//c/Users/...` (the drive letter lowercase, as Claude Code's own normalization
    writes it). A rule with one `/` is relative to the project, not absolute."""
    text = str(path)
    if not executables.on_windows():
        return f"/{text}"
    if len(text) > 1 and text[1] == ":":
        text = "/" + text[0].lower() + text[2:]
    return "/" + text.replace("\\", "/")


def refuse_unsafe_script(cmd: list[str]) -> None:
    """`OSError` when `cmd` runs a Windows `.cmd`/`.bat` and the program path or an argument holds a character that
    `cmd.exe` would re-read as syntax; any other `cmd` passes."""
    if executables.is_script(cmd[0]) and (char := executables.script_unsafe_char(cmd)):
        raise OSError(
            f"cannot launch {cmd[0]} through cmd.exe: its path or an argument holds {char!r}, which cmd.exe would re-read as syntax; "
            "use a native .exe instead of the npm .cmd launcher (claude: install the native claude.exe, https://claude.ai/install.ps1)"
        )


def run_raw(
    cmd: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    timeout: float,
    errors: str | None = None,
) -> Raw:
    """Run a session; a timeout returns the partial stdout with `timed_out=True`, an `OSError` propagates."""
    cmd, prompt = _prompt_on_stdin(cmd)
    refuse_unsafe_script(cmd)
    # Bytes, decoded here as UTF-8 whatever the locale: a text-mode timeout on Windows hands back the partial output
    # already decoded, past the point where a half-read multibyte character can be dropped.
    process = processes.popen_detached(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL
        if prompt is None
        else subprocess.PIPE,  # `claude -p` with no prompt argument reads it from stdin
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        stdout, _ = process.communicate(None if prompt is None else prompt.encode("utf-8"), timeout)
    except subprocess.TimeoutExpired as exc:
        try:
            # The whole tree, not the child: a `.cmd` launcher's `node` would keep the pipes open and `communicate` blocked.
            processes.kill_tree(process, ignore_permission=False)
            partial = exc.stdout
            try:  # on Windows the first `communicate` keeps no partial output: read what the killed tree left
                partial, _ = process.communicate(timeout=DRAIN_SECONDS)
            except subprocess.TimeoutExpired as again:
                partial = again.stdout or partial
        finally:
            reap(process)
        return Raw(_decode(partial, errors, final=False), True)
    except BaseException:
        # The session has its own process group, so Ctrl+C no longer reaches it: kill it here.
        kill_and_reap(process)
        raise
    return Raw(_decode(stdout, errors, final=True), False)


def reap(process: subprocess.Popen[Any]) -> None:
    """Close the session's pipes and collect its exit status."""
    for pipe in (process.stdin, process.stdout, process.stderr):
        if pipe is not None:
            pipe.close()
    process.wait()


def kill_and_reap(process: subprocess.Popen[Any]) -> None:
    """Kill the session's tree, then `reap` it, for an exception that leaves its run."""
    try:
        processes.kill_tree(process)
    finally:
        reap(process)


def _decode(data: bytes | str | None, errors: str | None, *, final: bool) -> str:
    """Session output as text with universal newlines. A partial output (`final=False`) cut inside a multibyte
    character drops that fragment only; other invalid bytes keep `errors`."""
    if isinstance(data, str):
        text = data
    else:
        decoder = codecs.getincrementaldecoder("utf-8")(errors=errors or "strict")
        text = decoder.decode(data or b"", final=final)
    return text.replace("\r\n", "\n").replace("\r", "\n")


def has_mem(folder: str) -> bool:
    return executables.find_in(folder, "mem") is not None


def session_env() -> dict[str, str]:
    """The environment of every model session: no `MEM_*`, no `CLAUDE_PLUGIN_*`, no session variable of the process
    that started this one, and a PATH without any folder that holds `mem`."""
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("MEM_", "CLAUDE_PLUGIN")) and k not in SESSION_VARS
    }
    env["PATH"] = os.pathsep.join(
        p for p in env.get("PATH", "").split(os.pathsep) if p and not has_mem(p)
    )
    return executables.harden_env(env)


DENIED = re.compile(
    r"requested permissions|haven't granted|permission.{0,40}denied|denied.{0,40}permission",
    re.IGNORECASE,
)
WRITE_COMMAND = re.compile(r"\s*mem synthesis (new|add|edit|append)\b")
NO_COST = "a session ended without a cost report"


def _events(stdout: str) -> Iterator[Any]:
    """The JSON value of each line of a stream-json session; a line that is not JSON is skipped."""
    for line in stdout.splitlines():
        try:
            yield json.loads(line)
        except ValueError:
            continue


def _content(event: Any) -> Any:
    message = event.get("message")
    return message.get("content") if isinstance(message, dict) else None


def _tool_uses(content: list) -> dict[str, tuple[str, str]]:
    """Tool call id -> (tool name, its `command` input) of the assistant message's tool_use parts."""
    return {
        part["id"]: (part["name"], (part.get("input") or {}).get("command", ""))
        for part in content
        if part.get("type") == "tool_use"
    }


def _result_text(body: Any) -> str:
    return body if isinstance(body, str) else " ".join(b.get("text", "") for b in body or [])


def _is_write(name: str, command: str) -> bool:
    return name == "Write" or (name == "Bash" and bool(WRITE_COMMAND.match(command)))


def _tally_result(out: dict, uses: dict[str, tuple[str, str]], part: dict) -> None:
    """Count one tool_result: an error, a denial, a write with its exit status."""
    name, command = uses.get(part.get("tool_use_id", ""), ("", ""))
    text = _result_text(part.get("content"))
    failed = bool(part.get("is_error"))
    if failed:
        out["tool_errors"] += 1
        out["denied"] += bool(DENIED.search(text))
    if _is_write(name, command):
        out["writes"] += 1
        out["write_errors"] += failed


def _tally_results(out: dict, uses: dict[str, tuple[str, str]], content: list) -> None:
    for part in content:
        if part.get("type") == "tool_result":
            _tally_result(out, uses, part)


def _tally_final(out: dict, event: Any) -> None:
    out["has_result"] = True
    out["answer"] = event.get("result") or ""
    out["model_usage"] = event.get("modelUsage") or {}
    value = event.get("total_cost_usd")
    try:
        cost = float(value) if not isinstance(value, bool) else float("nan")
    except (TypeError, ValueError, OverflowError):
        cost = float("nan")
    out["cost_known"] = math.isfinite(cost) and cost >= 0
    out["cost"] = cost if out["cost_known"] else 0.0
    out["error"] = bool(event.get("is_error"))


def parse(stdout: str) -> dict:
    """Facts of one stream-json session: writes with their exit status, denials, cost per model, result."""
    out: dict[str, Any] = {
        "writes": 0,
        "write_errors": 0,
        "denied": 0,
        "tool_errors": 0,
        "model_usage": {},
        "cost": 0.0,
        "cost_known": False,
        "error": True,
        "answer": "",
        "has_result": False,
    }
    uses: dict[str, tuple[str, str]] = {}
    for event in _events(stdout):
        kind = event.get("type")
        content = _content(event)
        if kind == "assistant" and isinstance(content, list):
            uses.update(_tool_uses(content))
        elif kind == "user" and isinstance(content, list):
            _tally_results(out, uses, content)
        elif kind == "result":
            _tally_final(out, event)
    return out
