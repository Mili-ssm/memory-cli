"""Differential test of the native `mem hook` against the Python launcher (Task 11a of the Rust port plan).

The binary runs `offload-policy` and `session-index status` by itself; every other event, an unknown event, a bad
`--host`, a `MEM_REQUIRE_PROTOCOL` Python would refuse go whole to `mem-py`, chosen before
standard input is read. Each case builds one deterministic machine (home, plugin folder) afresh for each side, runs the
binary and `mem-py` on it, and compares exit code, stdout bytes, stderr and every file the run left behind.

A binary with no `mem-py` beside it (`lone_commands`) runs every case that must be native: a deferral there fails. The
deferral cases run against the binary with `mem-py` beside it, which must equal Python, and against the lone one, which
must refuse and name the launcher. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sysconfig
import time
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import place_launcher

if TYPE_CHECKING:
    from collections.abc import Mapping

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
HEADING = b"### Offload policy: memory plugin (main conversation only)"
POLICY = (
    b"# Policy\r\n"
    b"| Situation | Delegate |\r\n"
    b"| a | `memory:memory-status-checker`, in the background (when the owner asked, wait for its card before answering); "
    b"ask it follow-up questions with `SendMessage` |\n"
    b"| b | `memory:memory-curator`, in the background, without asking first, and again, in the background, without asking first |\n"
    b"caf\xc3\xa9 \xff\xfe bytes \x00 end\r\n\r\n"
)
Files = dict[str, bytes]
Result = tuple[int, bytes, str, dict[str, bytes]]


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """The binary with its `mem-py` beside it, as an install has it, and the lone one without."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


def machine(root: Path, files: Files) -> None:
    """The deterministic machine: `home/` and the plugin folder `plugin/` (files given relative to `root`)."""
    if root.exists():
        shutil.rmtree(root)
    for folder in ("home", "plugin/user-config", "home/state/agent-memory"):
        (root / folder).mkdir(parents=True)
    for name, content in {"plugin/user-config/offload-policy.md": POLICY, **files}.items():
        if content is None:
            (root / name).unlink(missing_ok=True)
        else:
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_bytes(content)


def environment(root: Path, extra: Mapping[str, str | None]) -> dict[str, str]:
    foreign = (
        "MEM_",
        "CLAUDE",
        "CODEX",
        "PLUGIN_",
        "EVAL_",
        "XDG_",
        "HOME",
        "LOCALAPPDATA",
        "USERPROFILE",
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith(foreign)}
    home = root / "home"
    env |= {
        "HOME": str(home),
        "USERPROFILE": str(home),
        "LOCALAPPDATA": str(home / "local"),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_DATA_HOME": str(home / "data"),
        "MEM_USAGE_LOG": "0",
        "PYTHONUTF8": "1",
        "MEM_PLUGIN_ROOT": str(root / "plugin"),
    }
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value.replace("<root>", str(root))
    return env


def snapshot(root: Path) -> dict[str, bytes]:
    """Every file under `root`; the hook log's clock and duration fields, which no run repeats, are blanked."""
    files = {
        p.relative_to(root).as_posix(): p.read_bytes()
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }
    return {
        name: re.sub(rb'"(t|ms)": ("[^"]*"|\d+)', rb'"\1": 0', content)
        if name.endswith("hooks/log.jsonl")
        else content
        for name, content in files.items()
    }


def start(
    command: list[str], args: list[str], env: dict[str, str], cwd: Path, stdin: object
) -> subprocess.Popen[bytes]:
    """`mem hook ARGS` with standard input as `stdin` says: bytes, None (the null device), `closed` or `open` (a pipe
    nothing is written to, left open)."""
    full = [*command, "hook", *args]
    if stdin == "closed":
        if os.name == "nt":
            pytest.skip("no closed standard input through subprocess on Windows")
        full = ["sh", "-c", 'exec <&-; exec "$@"', "sh", *full]
    return subprocess.Popen(
        full,
        env=env,
        cwd=cwd,  # a hook that registers its project must not register this repository
        stdin=subprocess.DEVNULL if stdin in {None, "closed"} else subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    args: list[str],
    *,
    files: Files | None = None,
    env: Mapping[str, str | None] | None = None,
    stdin: object = None,
) -> Result:
    machine(root, files or {})
    child = start(command, args, environment(root, env or {}), root / "home", stdin)
    if isinstance(stdin, bytes):
        assert child.stdin is not None
        child.stdin.write(stdin)
    out, err = child.communicate(timeout=120)
    return child.returncode, out, err.decode("utf-8", "replace"), snapshot(root)


def rooted(result: Result, root: Path) -> Result:
    """`result` with `root` in standard output, plain or JSON-escaped, real or as given, written `<root>`."""
    code, out, err, files = result
    for path in {str(root), os.path.realpath(root)}:
        for form in (path, json.dumps(path)[1:-1]):
            out = out.replace(form.encode(), b"<root>")
    return code, out, err, files


def compare(commands, tmp_path: Path, args: list[str], names=("python", "lone"), **kw) -> Result:
    """Each side on its own folder; the folder a hook prints (the Codex plugin launcher when `mem` is not on PATH)
    reads `<root>`. One shared folder fails on Windows, where a side's lingering child keeps a file open."""
    results = {
        name: rooted(side(commands[name], tmp_path / name, args, **kw), tmp_path / name)
        for name in names
    }
    first = results[names[0]]
    for name in names[1:]:
        assert results[name] == first, name
    return first


def native(commands, tmp_path: Path, args: list[str], **kw) -> Result:
    """Python and the lone binary agree: the binary ran the call by itself, and wrote nothing."""
    result = compare(commands, tmp_path, args, **kw)
    code, _, err, after = result
    assert (code, err) == (0, "")
    machine(tmp_path / "before", kw.get("files") or {})
    assert after == snapshot(tmp_path / "before")
    return result


# --- offload-policy ----------------------------------------------------------------------------------------------

CLAUDE_MD = "home/.claude/CLAUDE.md"
AGENTS_MD = "home/.codex/AGENTS.md"
OPTION = "CLAUDE_PLUGIN_OPTION_OFFLOAD_TABLE"
CODEX_ON = {OPTION: "true"}
OFFLOAD = {
    "claude": ([], {}, {}),
    "claude-explicit-host": (["--host", "claude"], {}, {}),
    "claude-host-joined": (["--host=claude"], {"MEM_HOST": "codex"}, {}),
    "claude-extra-args-ignored": (["x", "--y"], {}, {}),
    "empty-policy": ([], {}, {"plugin/user-config/offload-policy.md": b""}),
    "missing-policy": ([], {}, {"plugin/user-config/offload-policy.md": None}),
    "no-plugin-root": ([], {"MEM_PLUGIN_ROOT": None}, {}),
    "empty-first-root-variable": (
        [],
        {"MEM_PLUGIN_ROOT": "", "CLAUDE_PLUGIN_ROOT": "<root>/plugin"},
        {},
    ),
    "third-root-variable": ([], {"MEM_PLUGIN_ROOT": None, "PLUGIN_ROOT": "<root>/plugin"}, {}),
    "option-false": ([], {OPTION: "false"}, {}),
    "option-true": ([], {OPTION: "true"}, {}),
    "option-other": ([], {OPTION: "FALSE"}, {}),
    "eval": ([], {"CLAUDE_CODE_EVAL_CONFINED": "1"}, {}),
    "eval-empty": ([], {"CLAUDE_CODE_EVAL_CONFINED": ""}, {}),
    "eval-on": ([], {"CLAUDE_CODE_EVAL_CONFINED": "1", "EVAL_OFFLOAD_HOOK": "on"}, {}),
    "eval-off": ([], {"CLAUDE_CODE_EVAL_CONFINED": "1", "EVAL_OFFLOAD_HOOK": "off"}, {}),
    "owner-holds-table": ([], {}, {CLAUDE_MD: b"x\n" + HEADING + b"\ny\n"}),
    "owner-heading-crlf": ([], {}, {CLAUDE_MD: b"x\n" + HEADING + b"\r\ny\n"}),
    "owner-heading-substring": ([], {}, {CLAUDE_MD: b"x " + HEADING + b" y\n"}),
    "owner-file-not-utf8": ([], {}, {CLAUDE_MD: b"\xff\n" + HEADING}),
    "owner-file-is-a-folder": ([], {}, {CLAUDE_MD + "/x": b""}),
    "config-dir-holds-table": (
        [],
        {"CLAUDE_CONFIG_DIR": "<root>/cfg"},
        {"cfg/CLAUDE.md": HEADING + b"\n"},
    ),
    "config-dir-elsewhere": ([], {"CLAUDE_CONFIG_DIR": "<root>/cfg"}, {CLAUDE_MD: HEADING + b"\n"}),
    "no-home": ([], {"HOME": None}, {CLAUDE_MD: HEADING + b"\n"}),
    "codex-off": (["--host", "codex"], {}, {}),
    "codex-env-host": ([], {"MEM_HOST": "codex"}, {}),
    "codex-on": (["--host", "codex"], CODEX_ON, {}),
    "codex-on-joined-host": (["--host=codex"], CODEX_ON, {}),
    "codex-on-env-host": ([], {"MEM_HOST": "codex", **CODEX_ON}, {}),
    "codex-option-false": (["--host", "codex"], {OPTION: "false"}, {}),
    "codex-option-empty-file-true": (
        ["--host", "codex"],
        {OPTION: ""},
        {"home/config/agent-memory/offload_table": b" true \nno\n"},
    ),
    "codex-option-file-crlf": (
        ["--host", "codex"],
        {},
        {"home/config/agent-memory/offload_table": b"true\r\nno\n"},
    ),
    "codex-option-file-blank-first-line": (
        ["--host", "codex"],
        {},
        {"home/config/agent-memory/offload_table": b"\ntrue\n"},
    ),
    "codex-option-file-not-utf8": (
        ["--host", "codex"],
        {},
        {"home/config/agent-memory/offload_table": b"true\xff"},
    ),
    "codex-env-beats-file": (
        ["--host", "codex"],
        {OPTION: "false"},
        {"home/config/agent-memory/offload_table": b"true"},
    ),
    "codex-owner-holds-table": (["--host", "codex"], CODEX_ON, {AGENTS_MD: HEADING + b"\n"}),
    "codex-codex-home": (
        ["--host", "codex"],
        {**CODEX_ON, "CODEX_HOME": "<root>/cx"},
        {"cx/AGENTS.md": HEADING + b"\n"},
    ),
    "codex-other-home": (
        ["--host", "codex"],
        {**CODEX_ON, "CODEX_HOME": "<root>/cx"},
        {AGENTS_MD: HEADING + b"\n"},
    ),
    "codex-claude-md-does-not-count": (["--host", "codex"], CODEX_ON, {CLAUDE_MD: HEADING + b"\n"}),
    "codex-no-home": (["--host", "codex"], {**CODEX_ON, "HOME": None}, {}),
    "codex-empty-policy": (
        ["--host", "codex"],
        CODEX_ON,
        {"plugin/user-config/offload-policy.md": b""},
    ),
}


@pytest.mark.parametrize("case", OFFLOAD, ids=list(OFFLOAD))
def test_offload_policy_is_native_and_byte_equal(case, commands, tmp_path):
    args, env, files = OFFLOAD[case]
    _, out, _, _ = native(commands, tmp_path, ["offload-policy", *args], env=env, files=files)
    if case == "claude":
        assert out == POLICY
    if case == "codex-on":
        assert out.endswith(
            b"\nUse a listed role when available. If it is unavailable, do that work inline with mem.\n"
        )
        assert b"memory:memory-" not in out
        assert b"\r\n" in out  # no newline translation


@pytest.mark.parametrize("value", ["1", "2", " 2", "+2", "02", "0_2", "2\t", "\n2", "00_2", ""])
def test_a_protocol_python_serves_runs_native(value, commands, tmp_path):
    _, out, _, _ = native(
        commands, tmp_path, ["offload-policy"], env={"MEM_REQUIRE_PROTOCOL": value}
    )
    assert out == POLICY


# --- session-index status ----------------------------------------------------------------------------------------

STATUS_FILES = {
    "none": {},
    "line": {"home/state/agent-memory/cli-status": b"memory-cli 0.9.1 ok\nsecond line\n"},
    "no-final-newline": {"home/state/agent-memory/cli-status": b"only line"},
    "crlf": {"home/state/agent-memory/cli-status": b"first\r\nsecond\r\n"},
    "unicode": {
        "home/state/agent-memory/cli-status": b"caf\xc3\xa9 \xe2\x98\x83\xe2\x80\xa8second"
    },
    "empty-first-line": {"home/state/agent-memory/cli-status": b"\nlater\n"},
    "empty-file": {"home/state/agent-memory/cli-status": b""},
    "not-utf8": {"home/state/agent-memory/cli-status": b"bad \xff\n"},
    "bom": {"home/state/agent-memory/cli-status": b"\xef\xbb\xbfwith bom\n"},
    "a-folder": {"home/state/agent-memory/cli-status/x": b""},
}
PAYLOADS = {
    "json": b'{"cwd": "/", "session_id": "s", "source": "resume"}',
    "json-newline": b'{"cwd": "<nowhere>"}\n',
    "invalid": b'{"cwd": ',
    "not-an-object": b"[1, 2]",
    "empty": b"",
    "binary": b"\xff\xfe\x00" * 40000,
    "big": b'{"x": "' + b"a" * 300_000 + b'"}',
    "devnull": None,
    "closed": "closed",
}


@pytest.mark.parametrize("payload", PAYLOADS, ids=list(PAYLOADS))
@pytest.mark.parametrize("status", ["line", "none"])
def test_session_index_status_ignores_what_it_reads(payload, status, commands, tmp_path):
    _, out, _, _ = native(
        commands,
        tmp_path,
        ["session-index", "status"],
        files=STATUS_FILES[status],
        stdin=PAYLOADS[payload],
        env={"MEM_REQUIRE_PROTOCOL": "2"},
    )
    assert out == (b"memory-cli 0.9.1 ok\n" if status == "line" else b"")


@pytest.mark.parametrize("status", STATUS_FILES, ids=list(STATUS_FILES))
def test_session_index_status_files(status, commands, tmp_path):
    native(commands, tmp_path, ["session-index", "status"], files=STATUS_FILES[status])


@pytest.mark.parametrize(
    ("args", "env"),
    [
        (["--host", "codex", "status"], {}),
        (["status", "--host=codex"], {}),
        (["status", "extra", "words"], {}),
        (["status"], {"MEM_DATA": "<root>/elsewhere"}),
        (["status"], {"XDG_STATE_HOME": None, "MEM_DATA": None}),
        (["status"], {"MEM_DATA": "<root>/home/state/agent-memory", "MEM_HOST": "codex"}),
    ],
)
def test_session_index_status_arguments_and_data_folder(args, env, commands, tmp_path):
    native(
        commands,
        tmp_path,
        ["session-index", *args],
        files={
            "home/state/agent-memory/cli-status": b"status line\n",
            "elsewhere/cli-status": b"other\n",
        },
        env=env,
    )


@pytest.mark.parametrize("who", ["python", "lone"])
def test_a_slow_writer_costs_the_two_second_deadline_and_nothing_more(who, commands, tmp_path):
    started = time.monotonic()
    result = _slow_run(commands[who], tmp_path, STATUS_FILES["line"])
    assert result[:3] == (0, b"memory-cli 0.9.1 ok\n", "")
    assert 1.8 <= time.monotonic() - started < 10


def _slow_run(command: list[str], root: Path, files: Files) -> Result:
    machine(root, files)
    child = start(
        command, ["session-index", "status"], environment(root, {}), root / "home", "open"
    )
    assert child.stdin is not None
    child.stdin.write(b'{"cwd": "/')
    child.stdin.flush()  # then nothing: the pipe stays open past the deadline
    try:
        child.wait(
            timeout=30
        )  # not `communicate`, which closes stdin: only the deadline may end the hook
        assert child.stdout is not None
        assert child.stderr is not None
        out, err = child.stdout.read(), child.stderr.read()
    finally:
        child.kill()
    return child.returncode, out, err.decode("utf-8", "replace"), snapshot(root)


# --- what goes to Python ------------------------------------------------------------------------------------------

# `session-start-sync`, `pre-compact` and `session-end` are native on the Claude host (Task 11d): their plain forms are compared with
# Python in `test_hook_start_cli.py` (the `--tail` too); only the Codex forms, which Python reads config files for, are
# deferred here.
# `post-compact` is native on both hosts: `test_hook_post_compact_cli.py`.
DEFERRED = {
    "session-env": ["session-env"],
    "session-index-codex": ["session-index", "--host", "codex"],
    "session-index-codex-other-argument": ["session-index", "--host=codex", "x"],
    "session-start-sync-codex": ["session-start-sync", "--host", "codex"],
    "pre-compact-codex": ["pre-compact", "--host", "codex"],
    "session-end-codex": ["session-end", "--host", "codex"],
    "session-end-tail": ["session-end", "--host", "codex", "--tail"],
    "subagent-start-codex": ["subagent-start", "--host", "codex"],
}


@pytest.mark.parametrize("case", DEFERRED, ids=list(DEFERRED))
def test_a_call_that_is_not_native_goes_whole_to_python(case, commands, tmp_path):
    expected = compare(
        commands, tmp_path / "py", DEFERRED[case], names=("python", "rust"), stdin=b"{}"
    )
    assert expected[0] == 0  # a hook never exits non-zero
    lone = side(commands["lone"], tmp_path / "lone", DEFERRED[case], stdin=b"{}")
    assert lone[0] != 0
    assert "mem-py" in lone[2]
    assert lone[1] == b""


# `dispatch.run`'s two usage refusals: `memory: hook: <text>` on stderr and exit 0, decided before any stdin is read
# and before anything is written (the usage log belongs to `mem.main`, which a hook never reaches).
HOST = "memory: hook: --host takes claude or codex\n".replace("\n", os.linesep)
REFUSED = {
    "session-index-status-with-bad-host": (["session-index", "status", "--host", "x"], HOST),
    "subagent-start-bad-host": (["subagent-start", "--host", "x"], HOST),
    "unknown-event": (
        ["no-such-event"],
        "memory: hook: unknown event 'no-such-event'\n".replace("\n", os.linesep),
    ),
    "unknown-event-with-quote": (
        ["it's"],
        'memory: hook: unknown event "it\'s"\n'.replace("\n", os.linesep),
    ),
    "unknown-event-non-ascii": (
        ["é\t"],
        "memory: hook: unknown event 'é\\t'\n".replace("\n", os.linesep),
    ),
    "empty-event": ([""], "memory: hook: unknown event ''\n".replace("\n", os.linesep)),
    "no-event": ([], "memory: hook: unknown event ''\n".replace("\n", os.linesep)),
    "option-instead-of-event": (
        ["--host", "codex"],
        "memory: hook: unknown event ''\n".replace("\n", os.linesep),
    ),
    "bad-host": (["offload-policy", "--host", "other"], HOST),
    "bad-host-joined": (["offload-policy", "--host=Claude"], HOST),
    "host-without-value": (["offload-policy", "--host"], HOST),
    "empty-host": (["offload-policy", "--host="], HOST),
    "bad-host-before-unknown-event": (["no-such-event", "--host", "x"], HOST),
}


@pytest.mark.parametrize("case", REFUSED, ids=list(REFUSED))
def test_a_bad_host_or_event_is_refused_natively_with_nothing_written(case, commands, tmp_path):
    args, message = REFUSED[case]
    native_refusal = compare(commands, tmp_path, args, stdin=b"{}")
    assert native_refusal[:3] == (0, b"", message)
    machine(tmp_path / "before", {})
    assert native_refusal[3] == snapshot(tmp_path / "before")


JUDGED = {
    "three": {"MEM_REQUIRE_PROTOCOL": "3"},
    "text": {"MEM_REQUIRE_PROTOCOL": "x"},
    "blank": {"MEM_REQUIRE_PROTOCOL": " "},
    "negative": {"MEM_REQUIRE_PROTOCOL": "-1"},
    "zero": {"MEM_REQUIRE_PROTOCOL": "0"},
    "trailing-underscore": {"MEM_REQUIRE_PROTOCOL": "2_"},
    "float": {"MEM_REQUIRE_PROTOCOL": "2.0"},
    "bad-clock-pin": {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "tomorrow"},
}


@pytest.mark.parametrize("case", JUDGED, ids=list(JUDGED))
@pytest.mark.parametrize("args", [["offload-policy"], ["session-index", "status"]])
def test_a_protocol_or_clock_pin_python_refuses_is_refused_natively(case, args, commands, tmp_path):
    """The preflight (tests/parity/test_preflight_cli.py) judges it before the hook reads its stdin."""
    code, out, err, after = compare(commands, tmp_path, args, env=JUDGED[case], stdin=b"{}")
    assert (code, out) == (78 if "PROTOCOL" in next(iter(JUDGED[case])) else 2, b"")
    assert err
    machine(tmp_path / "before", {})
    assert after == snapshot(tmp_path / "before")


@pytest.mark.parametrize("args", [["offload-policy"], ["session-index", "status"]])
def test_a_sandboxed_call_is_answered_natively(args, commands, tmp_path):
    native(commands, tmp_path, args, env={"MEM_SANDBOX": "1"}, stdin=b"{}")


# Bytes that are not text in the environment or the arguments (the surrogate `\udcff` is the raw byte `\xff` of a
# POSIX environment or argument): the offload policy reads none of them, so the call is answered natively; one it does
# read (`HOME`) or an event that is not text goes whole to Python.
RAW_BYTES = {
    "environment-variable": ({"NOT_TEXT": "caf\udcff"}, []),
    "environment-name": ({"NOT\udcff_TEXT": "x"}, []),
    "argument": ({}, ["caf\udcff"]),
}


@pytest.mark.skipif(os.name == "nt", reason="a raw-byte environment is POSIX")
@pytest.mark.parametrize("case", RAW_BYTES, ids=list(RAW_BYTES))
def test_raw_bytes_the_hook_does_not_read_are_answered_natively(case, commands, tmp_path):
    env, extra = RAW_BYTES[case]
    result = native(commands, tmp_path, ["offload-policy", *extra], env=env)
    assert result[1] == POLICY


# Every variable `READS` in `offload_policy.rs` names; keep the two lists equal.
READ_VARIABLES = [
    "MEM_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_ROOT",
    "PLUGIN_ROOT",
    "CLAUDE_PLUGIN_OPTION_OFFLOAD_TABLE",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_EVAL_CONFINED",
    "EVAL_OFFLOAD_HOOK",
    "HOME",
    "XDG_CONFIG_HOME",
    "LOCALAPPDATA",
]


@pytest.mark.skipif(os.name == "nt", reason="a raw-byte environment is POSIX")
@pytest.mark.parametrize(
    ("args", "env"),
    [(["offload-policy"], {name: "/h\udcff"}) for name in READ_VARIABLES] + [(["caf\udcff"], {})],
    ids=[f"variable-{name}" for name in READ_VARIABLES] + ["event"],
)
def test_raw_bytes_the_hook_reads_go_whole_to_python(args, env, commands, tmp_path):
    compare(commands, tmp_path / "py", args, names=("python", "rust"), env=env)
    lone = side(commands["lone"], tmp_path / "lone", args, env=env)
    assert lone[0] != 0
    assert "mem-py" in lone[2]
    assert lone[1] == b""  # nothing written before the hand-over
    machine(tmp_path / "before", {})
    assert lone[3] == snapshot(tmp_path / "before")
