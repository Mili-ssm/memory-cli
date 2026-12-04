"""`mem hook subagent-start`: ports of `plugins/memory/tests/hooks/test_subagent_start.py`, the `subagent_start` cases of
`test_plugin_shell.py` and the `subagent-*` cases of `golden/golden_cases.py` (each test is named after the plugin
test it mirrors)."""

import json
import os
import sys

import pytest
from memory_cli.hooks import dispatch
from support.executables import write_fake

CLAUDE_SUBAGENT_TEXT = (
    "memory: a store holds past decisions, constraints and pitfalls the files miss. With a shell, search "
    'on an unexplained error or code, or a choice your brief leaves open: mem search "<topic in English>"'
    ", then mem show <handle>. Skip what your brief states. [memory: ...] lines are experience, not fact."
    ' Never run mem remember. After any required format, add "worth remembering: <what>" only for a pitfa'
    "ll, constraint or decision a later session needs."
)


def _expected(text: str = CLAUDE_SUBAGENT_TEXT) -> str:
    payload = {"hookSpecificOutput": {"hookEventName": "SubagentStart", "additionalContext": text}}
    return json.dumps(payload) + "\n"


@pytest.fixture
def run(tmp_path, monkeypatch, capsys):
    """Run the hook on `payload` and return its standard output; it exits 0 and prints no error."""
    for name in ("MEM_PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "PLUGIN_ROOT", dispatch.HOST_ENV):
        monkeypatch.delenv(name, raising=False)
    nowhere = tmp_path / "empty"
    nowhere.mkdir()
    monkeypatch.setenv("PATH", str(nowhere))  # no `mem` command

    def go(payload="", host="claude", **env):
        for name, value in env.items():
            monkeypatch.setenv(name, value)
        stdin = tmp_path / "stdin"
        stdin.write_text(payload, encoding="utf-8", newline="\n")
        fd = os.open(stdin, os.O_RDONLY)
        try:
            assert dispatch.run(["subagent-start", "--host", host], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capsys.readouterr()
        assert not out.err
        return out.out

    return go


def test_subagent_start_prints_the_json_text(run):
    assert run("") == _expected()


def test_subagent_start_claude_output_is_byte_identical_to_the_original(run):
    """The text is the `json.dumps` of the payload: same spacing and escapes as the heredoc."""
    assert run(json.dumps({"agent_type": "general-purpose"})) == _expected()


@pytest.mark.parametrize(
    ("payload", "silent"),
    [
        ('{"agent_type": "memory:memory-curator"}', True),
        ('{"agent_type":"memory-status-checker","prompt":"x"}', True),
        ('{"agent_type": "Explore", "prompt": "ask memory-curator about it"}', False),
        ('{"agent_type": "memory:memory-curator-extra"}', False),
        ('{"agent_type": "other:memory-recorder"}', False),
        ('{"agent_name": "memory-researcher"}', True),  # no agent_type: the name anywhere decides
        ('{"prompt": "run memory-status-checker"}', True),
        ('{"prompt": "plain"}', False),
        ("", False),
        ("not json, memory-synthesizer", True),  # the bash hook answered input that is not JSON too
        ("not json", False),
        ('not json "agent_type": "memory-curator"', True),
        ('not json "agent_type": "Explore" memory-curator', False),
        (
            '{"tool_input": {"agent_type": "memory-curator"}, "agent_type": "Explore"}',
            True,
        ),  # the first match wins
        ('{"tool_input": {"agent_type": "Explore"}, "agent_type": "memory-curator"}', False),
    ],
)
def test_the_hook_skips_the_plugins_own_subagents_by_agent_type(run, payload, silent):
    assert (not run(payload)) is silent


@pytest.mark.parametrize(
    "agent",
    [
        "memory:memory-researcher",
        "memory-recorder",
        "memory:memory-curator",
        "memory:memory-synthesizer",
        "memory:memory-status-checker",
    ],
)
def test_subagent_start_is_silent_for_the_plugins_own_agents(run, agent):
    assert not run(json.dumps({"agent_type": agent, "agent_id": "a1"}))


def test_subagent_start_still_speaks_to_other_agents(run):
    assert run(json.dumps({"agent_type": "Explore", "agent_id": "a1"})) == _expected()


def test_subagent_start_names_the_plugin_launcher_for_codex_without_mem(run, tmp_path):
    # a quote and a backslash need JSON escaping; Windows refuses `"` in a name, and its paths hold backslashes anyway
    odd = tmp_path / ("weird dir" if os.name == "nt" else 'we"ird\\dir')
    odd.mkdir()
    out = run('{"agent_type": "worker"}', host="codex", MEM_PLUGIN_ROOT=str(odd))
    text = json.loads(out)["hookSpecificOutput"]["additionalContext"]
    launcher = str(odd.resolve() / "bin" / "mem")
    assert f"{launcher} search" in text and f"{launcher} show" in text
    assert "Never run mem remember" not in text
    escaped = launcher.replace("\\", "\\\\").replace('"', '\\"')
    assert f"{escaped} search " in out  # the raw output is JSON-escaped once
    assert "mem search" in run("", MEM_PLUGIN_ROOT=str(odd))  # Claude: the plain text


def test_subagent_start_codex_with_mem_on_the_path_plain_text(run, tmp_path):
    folder = tmp_path / "pathbin"
    folder.mkdir()
    write_fake(folder, "mem", f"#!{sys.executable}\n")
    out = run('{"agent_type": "worker"}', host="codex", PATH=str(folder))
    assert out == _expected()


def test_subagent_start_codex_without_a_plugin_folder_is_silent(run):
    assert not run('{"agent_type": "worker"}', host="codex")


def test_subagent_start_codex_own_agent_silent(run, tmp_path):
    assert not run(
        '{"agent_type": "memory-synthesizer"}', host="codex", MEM_PLUGIN_ROOT=str(tmp_path)
    )
