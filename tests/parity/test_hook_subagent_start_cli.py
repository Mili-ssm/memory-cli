"""Differential test of the native `mem hook subagent-start` against the Python launcher (Task 11c of the Rust port plan).

The handler prints one fixed text for every subagent but the plugin's own, chosen by searching the raw standard input.
A binary with no `mem-py` beside it (`lone`) must give Python's stdout, stderr and exit code byte for byte and leave
nothing behind. Calls that go to Python (the Codex host, a bad `--host`, a deleted current folder, deeply nested input)
run on the binary with `mem-py` beside it; the ones decided before standard input is read must make the lone binary
refuse without touching the machine. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sysconfig
from pathlib import Path

import pytest
from parity.write_cli_world import place_launcher

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(os.name == "nt", reason="Windows goes to Python"),
]

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
Result = tuple[int, bytes, bytes, list[str]]


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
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


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    stdin: bytes,
    args: list[str] | None = None,
    env: dict[str, str] | None = None,
    *,
    gone_cwd: bool = False,
) -> Result:
    """One run on a fresh machine; the result ends with every path the run left under `root`."""
    if root.exists():
        shutil.rmtree(root)
    (root / "home").mkdir(parents=True)
    foreign = ("MEM_", "CLAUDE", "CODEX", "PLUGIN_", "XDG_", "HOME")
    full_env = {k: v for k, v in os.environ.items() if not k.startswith(foreign)}
    full_env |= {"HOME": str(root / "home"), "PATH": str(root / "nobin"), "PYTHONUTF8": "1"}
    full_env |= env or {}
    full = [*command, "hook", "subagent-start", *(args or [])]
    if gone_cwd:
        script = '/bin/mkdir "$0/home/gone" && cd "$0/home/gone" && /bin/rmdir ../gone && exec "$@"'
        full = ["/bin/sh", "-c", script, str(root), *full]
    done = subprocess.run(
        full,
        env=full_env,
        cwd=root / "home",
        input=stdin,
        capture_output=True,
        timeout=60,
        check=False,
    )
    err = done.stderr.replace(str(root).encode(), b"<root>")
    left = sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p != root / "home")
    return done.returncode, done.stdout, err, left


def agent(kind: str) -> bytes:
    return b'{"hook_event_name": "SubagentStart", "agent_type": "%s", "cwd": "/"}' % kind.encode()


INPUTS = {
    "plain-agent": agent("Explore"),
    "empty": b"",
    "blank": b"  \n",
    "not-json": b"hello there",
    "json-array": b"[1, 2]",
    "json-nan": b'{"agent_type": NaN}',
    "bom": b"\xef\xbb\xbf" + agent("general-purpose"),
    "bad-utf8": b'{"agent_type": "a\xff"}',
    "own-curator": agent("memory-curator"),
    "own-prefixed": agent("memory:memory-status-checker"),
    "own-researcher-in-bom": b"\xef\xbb\xbf" + agent("memory-researcher"),
    "not-own-suffix": agent("memory-curators"),
    "not-own-prefix": agent("xmemory-curator"),
    "not-own-double-prefix": agent("memory:memory:memory-curator"),
    "mention-in-prompt": b'{"agent_type": "Plan", "prompt": "ask memory-recorder"}',
    "no-field-mentions-own": b'{"prompt": "memory-synthesizer"}',
    "no-field-plain-text": b"memory-curator",
    "field-spacing": b'{"agent_type"\n\t :  "memory-curator"}',
    "field-nbsp": b'{"agent_type"\xc2\xa0: "memory-curator", "x": "y"}',
    "field-unclosed-then-name": b'{"agent_type": "memory-curator',
    "first-field-wins": b'{"agent_type": "Plan", "n": {"agent_type": "memory-curator"}}',
    "first-complete-field-wins": b'{"agent_type": 3, "n": {"agent_type": "memory-curator"}}',
    "nested-field": b'{"a": {"agent_type": "memory-recorder"}}',
    "empty-type": agent(""),
    "escaped-quote": b'{"agent_type": "memory-curator\\"x"}',
    "unicode": '{"agent_type": "café ☃"}'.encode(),
    "bracket-bomb-under-limit": b"[" * 150 + b"]" * 150,
    "big": agent("Explore") + b" " * (1 << 20),
}


@pytest.mark.parametrize("case", INPUTS, ids=list(INPUTS))
def test_the_text_is_python_s_byte_for_byte(case, commands, tmp_path):
    python = side(commands["python"], tmp_path / "python", INPUTS[case])
    lone = side(commands["lone"], tmp_path / "lone", INPUTS[case])
    assert lone == python
    assert python[0] == 0
    assert python[3] == []


def test_both_texts_are_seen(commands, tmp_path):
    silent = side(commands["lone"], tmp_path / "a", INPUTS["own-curator"])
    said = side(commands["lone"], tmp_path / "b", INPUTS["plain-agent"])
    assert silent[1] == b""
    assert said[1].startswith(b'{"hookSpecificOutput": {"hookEventName": "SubagentStart"')
    assert said[1].endswith(b'needs."}}\n')


@pytest.mark.parametrize("kind", ["Explore", "memory-curator"])
def test_a_sandboxed_session_gets_the_same_text(kind, commands, tmp_path):
    env = {"MEM_SANDBOX": "1"}
    python = side(commands["python"], tmp_path / "python", agent(kind), env=env)
    assert side(commands["lone"], tmp_path / "lone", agent(kind), env=env) == python
    assert python[0] == 0


@pytest.mark.parametrize("args", [[], ["--host", "claude"], ["--host=claude", "extra"]])
def test_claude_host_arguments(args, commands, tmp_path):
    python = side(commands["python"], tmp_path / "python", INPUTS["plain-agent"], args)
    lone = side(commands["lone"], tmp_path / "lone", INPUTS["plain-agent"], args)
    assert lone == python
    assert python[1] != b""


def test_a_deeply_nested_input_is_forwarded_to_python(commands, tmp_path):
    for depth in (1500, 100000):
        data = b'{"agent_type": "Plan", "a": ' + b"[" * depth + b"]" * depth + b"}"
        python = side(commands["python"], tmp_path / "python", data)
        rust = side(commands["rust"], tmp_path / "rust", data)
        masked = [
            (*run[:2], re.sub(rb"used \d+ kB", b"used N kB", run[2]), run[3])
            for run in (rust, python)
        ]
        assert (
            masked[0] == masked[1]
        )  # the stack the error reports differs by a few kB from run to run
        assert python[0] == 0


PRE_STDIN = {
    "codex-host": {"args": ["--host", "codex"]},
    "codex-host-joined": {"args": ["--host=codex"]},
    "codex-by-environment": {"env": {"MEM_HOST": "codex"}},
}

PREFLIGHT = {
    "bad-clock": {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "tomorrow"},
    "protocol": {"MEM_REQUIRE_PROTOCOL": "3"},
}


@pytest.mark.parametrize("case", PREFLIGHT, ids=list(PREFLIGHT))
def test_a_refused_protocol_or_clock_pin_is_answered_natively_before_stdin(
    case, commands, tmp_path
):
    env = PREFLIGHT[case]
    stdin = INPUTS["plain-agent"]
    python = side(commands["python"], tmp_path / "python", stdin, env=env)
    assert python[0] in {2, 78}
    assert side(commands["lone"], tmp_path / "lone", stdin, env=env) == python


def test_a_gone_current_folder_does_not_matter_when_the_payload_names_a_folder(commands, tmp_path):
    stdin = INPUTS["plain-agent"]
    python = side(commands["python"], tmp_path / "python", stdin, gone_cwd=True)
    assert side(commands["lone"], tmp_path / "lone", stdin, gone_cwd=True) == python
    assert python[1]


@pytest.mark.parametrize(
    "stdin", [b'{"agent_type": "Plan"}', b"not json", b""], ids=["no-cwd", "text", "empty"]
)
def test_a_gone_current_folder_and_no_folder_in_the_payload_is_a_hook_line_and_nothing_else(
    stdin, commands, tmp_path
):
    python = side(commands["python"], tmp_path / "python", stdin, gone_cwd=True)
    lone = side(commands["lone"], tmp_path / "lone", stdin, gone_cwd=True)
    assert lone[:2] == python[:2] == (0, b"")
    assert lone[2].startswith(b"memory: hook: subagent-start: ")
    assert python[2].startswith(b"memory: hook: subagent-start: ")
    assert lone[3] == python[3]


@pytest.mark.parametrize("case", PRE_STDIN, ids=list(PRE_STDIN))
def test_a_call_python_must_answer_is_decided_before_stdin(case, commands, tmp_path):
    kw = PRE_STDIN[case]
    stdin = INPUTS["plain-agent"]
    python = side(commands["python"], tmp_path / "python", stdin, **kw)
    rust = side(commands["rust"], tmp_path / "rust", stdin, **kw)
    assert rust == python
    lone = side(commands["lone"], tmp_path / "lone", stdin, **kw)
    assert lone[0] != 0
    assert b"mem-py" in lone[2]
    assert lone[1] == b""
    assert lone[3] == []


BAD_HOSTS = {"bad-host": ["--host", "other"], "host-without-value": ["--host"]}


@pytest.mark.parametrize("case", BAD_HOSTS, ids=list(BAD_HOSTS))
def test_a_bad_host_is_refused_natively_before_stdin(case, commands, tmp_path):
    stdin = INPUTS["plain-agent"]
    python = side(commands["python"], tmp_path / "python", stdin, args=BAD_HOSTS[case])
    assert python[:3] == (
        0,
        b"",
        b"memory: hook: --host takes claude or codex\n".replace(b"\n", os.linesep.encode()),
    )
    assert python[3] == []
    assert side(commands["lone"], tmp_path / "lone", stdin, args=BAD_HOSTS[case]) == python


def test_a_silent_host_does_not_hang_the_hook(commands, tmp_path):
    """Python waits 2 s for a pipe left open and answers with what arrived; so does the binary."""
    (tmp_path / "home").mkdir()
    for name in ("python", "lone"):
        child = subprocess.Popen(
            [*commands[name], "hook", "subagent-start"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=tmp_path / "home",
            env={"PATH": "/usr/bin:/bin", "HOME": str(tmp_path / "home"), "PYTHONUTF8": "1"},
        )
        assert child.stdin is not None
        child.stdin.write(INPUTS["plain-agent"])
        child.stdin.flush()
        try:
            child.wait(timeout=30)
            assert child.stdout is not None
            out = child.stdout.read()
        finally:
            child.kill()
        assert child.returncode == 0
        assert out.startswith(b'{"hookSpecificOutput"')
