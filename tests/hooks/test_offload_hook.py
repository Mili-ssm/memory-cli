"""`mem hook offload-policy`: ports of `plugins/memory/tests/hooks/test_offload_hook.py` and the `offload-*` cases of
`plugins/memory/tests/hooks/golden/golden_cases.py` (each test is named after the plugin test it mirrors)."""

import os
import shutil

import pytest
from memory_cli.hooks import dispatch
from support.paths import ENGINE

HEADING = "### Offload policy: memory plugin (main conversation only)"
POLICY = "table row\nmemory:memory-curator, in the background, without asking first\n"
CODEX_POLICY = (
    "table row\nmemory-curator, without asking first\n\nUse a listed role when available. "
    "If it is unavailable, do that work inline with mem.\n"
)
OPTION = "CLAUDE_PLUGIN_OPTION_OFFLOAD_TABLE"
REAL_POLICY = ENGINE.parent.parent / "plugins" / "memory" / "user-config" / "offload-policy.md"


@pytest.fixture
def plugin(tmp_path, monkeypatch):
    """A plugin folder holding the policy, with the variables the hook reads cleared."""
    root = tmp_path / "plugin"
    (root / "user-config").mkdir(parents=True)
    (root / "user-config" / "offload-policy.md").write_text(POLICY, encoding="utf-8", newline="\n")
    for name in (
        OPTION,
        "CLAUDE_CODE_EVAL_CONFINED",
        "EVAL_OFFLOAD_HOOK",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "CLAUDE_PLUGIN_ROOT",
        "PLUGIN_ROOT",
        dispatch.HOST_ENV,
    ):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("MEM_PLUGIN_ROOT", str(root))
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / "home" / ".claude"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    return root


@pytest.fixture
def run(plugin, tmp_path, capsys):
    """Run the hook and return its standard output; it exits 0 and prints no error."""

    def go(host="claude", **env):
        for name, value in env.items():
            os.environ[name] = value
        stdin = tmp_path / "stdin"
        stdin.write_text("{}", encoding="utf-8", newline="\n")
        fd = os.open(stdin, os.O_RDONLY)
        try:
            assert dispatch.run(["offload-policy", "--host", host], stdin_fd=fd, deadline=2) == 0
        finally:
            os.close(fd)
        out = capsys.readouterr()
        assert not out.err
        return out.out

    return go


def write_claude_md(tmp_path, text, folder=".claude", name="CLAUDE.md"):
    config = tmp_path / "home" / folder
    config.mkdir(parents=True, exist_ok=True)
    (config / name).write_text(text, encoding="utf-8", newline="\n")


def test_prints_the_policy_verbatim(run):
    assert run() == POLICY


def test_option_false_prints_nothing(run):
    assert not run(**{OPTION: "false"})


def test_option_true_prints_on_claude(run):
    assert run(**{OPTION: "true"}) == POLICY


def test_eval_marker_prints_nothing(run):
    assert not run(CLAUDE_CODE_EVAL_CONFINED="1")


def test_eval_marker_with_switch_on_prints(run):
    assert run(CLAUDE_CODE_EVAL_CONFINED="1", EVAL_OFFLOAD_HOOK="on") == POLICY


@pytest.mark.parametrize("value", ["off", "true", "ON", ""])
def test_eval_marker_with_other_switch_value_prints_nothing(run, value):
    assert not run(CLAUDE_CODE_EVAL_CONFINED="1", EVAL_OFFLOAD_HOOK=value)


def test_skips_when_claude_md_holds_the_heading(run, tmp_path):
    write_claude_md(tmp_path, f"# Mine\n\n{HEADING}\n\ntext\n")
    assert not run()


def test_prints_when_claude_md_lacks_the_heading(run, tmp_path):
    write_claude_md(tmp_path, f"# Mine\n\nsee {HEADING} elsewhere\n")  # not an exact line
    assert run() == POLICY


def test_skips_by_home_when_config_dir_is_unset(run, tmp_path, monkeypatch):
    write_claude_md(tmp_path, f"{HEADING}\n")
    monkeypatch.delenv("CLAUDE_CONFIG_DIR")
    assert not run()


def test_config_dir_wins_over_home(run, tmp_path):
    other = tmp_path / "home" / "other"
    # heading only under $HOME/.claude, CLAUDE_CONFIG_DIR points to a folder without it: prints
    write_claude_md(tmp_path, f"{HEADING}\n")
    write_claude_md(tmp_path, "# Mine\n", "other")
    assert run(CLAUDE_CONFIG_DIR=str(other)) == POLICY
    # reverse placement: heading only in the configured folder: silent
    write_claude_md(tmp_path, "# Mine\n")
    write_claude_md(tmp_path, f"{HEADING}\n", "other")
    assert not run(CLAUDE_CONFIG_DIR=str(other))


def test_empty_eval_marker_counts_as_set(run):
    assert not run(CLAUDE_CODE_EVAL_CONFINED="")


def test_prints_without_home(run, monkeypatch):
    monkeypatch.delenv("HOME")
    monkeypatch.delenv("CLAUDE_CONFIG_DIR")
    assert run() == POLICY


def test_missing_policy_file_is_silent(run, plugin):
    (plugin / "user-config" / "offload-policy.md").unlink()
    assert not run()


def test_an_unknown_plugin_folder_is_silent(run, monkeypatch):
    monkeypatch.delenv("MEM_PLUGIN_ROOT")
    assert not run()


@pytest.mark.parametrize("variable", ["CLAUDE_PLUGIN_ROOT", "PLUGIN_ROOT"])
def test_the_plugin_folder_comes_from_the_host_variables_too(run, plugin, monkeypatch, variable):
    monkeypatch.delenv("MEM_PLUGIN_ROOT")
    assert run(**{variable: str(plugin)}) == POLICY


def test_codex_policy_is_opt_in_and_uses_installed_role_names(run, tmp_path):
    assert not run("codex")
    config = tmp_path / "config" / "agent-memory"
    config.mkdir(parents=True)
    (config / "offload_table").write_text("true\n", encoding="utf-8", newline="\n")
    assert run("codex") == CODEX_POLICY


def test_codex_policy_rewrites_each_line_like_sed(run, plugin):
    """`memory:memory-` everywhere; the two phrases once per line (sed without `g`)."""
    background = ", in the background (when the owner asked, wait for its card before answering); ask it follow-up questions with `SendMessage`"
    (plugin / "user-config" / "offload-policy.md").write_text(
        f"memory:memory-a memory:memory-b{background}{background}\n"
        ", in the background, without asking first, in the background, without asking first\n"
        "no newline at the end",
        encoding="utf-8",
        newline="\n",
    )
    waiting = " (when the owner asked, wait for its card before answering)"
    expected = (
        f"memory-a memory-b{waiting}{background}\n"
        ", without asking first, in the background, without asking first\n"
        "no newline at the end"
    )
    assert run("codex", **{OPTION: "true"}) == expected + (
        "\nUse a listed role when available. If it is unavailable, do that work inline with mem.\n"
    )


def test_codex_policy_skips_a_pasted_table(run, tmp_path):
    codex_home = tmp_path / "codex"
    codex_home.mkdir()
    (codex_home / "AGENTS.md").write_text(f"{HEADING}\n", encoding="utf-8", newline="\n")
    assert not run("codex", CODEX_HOME=str(codex_home), **{OPTION: "true"})


def test_codex_policy_missing_role_fallback(run):
    assert "If it is unavailable, do that work inline with mem." in run("codex", **{OPTION: "true"})


def test_codex_ignores_the_claude_only_switches(run):
    """`offload-codex-*`: the eval marker and the Claude file play no part on Codex."""
    assert run("codex", CLAUDE_CODE_EVAL_CONFINED="1", **{OPTION: "true"}) == CODEX_POLICY


def test_input_that_is_not_json_still_prints_the_table(plugin, tmp_path, capsys):
    """The bash hook never reads standard input."""
    stdin = tmp_path / "stdin"
    stdin.write_text("not json", encoding="utf-8", newline="\n")
    fd = os.open(stdin, os.O_RDONLY)
    try:
        assert dispatch.run(["offload-policy"], stdin_fd=fd, deadline=2) == 0
    finally:
        os.close(fd)
    out = capsys.readouterr()
    assert out.out == POLICY and not out.err


def test_policy_bytes_that_are_not_utf8_pass_through_unchanged(plugin, tmp_path, capfdbinary):
    (plugin / "user-config" / "offload-policy.md").write_bytes(b"row \xff \xc3\xa9\r\n")
    stdin = tmp_path / "stdin"
    stdin.write_text("{}", encoding="utf-8", newline="\n")
    fd = os.open(stdin, os.O_RDONLY)
    try:
        assert dispatch.run(["offload-policy"], stdin_fd=fd, deadline=2) == 0
    finally:
        os.close(fd)
    assert capfdbinary.readouterr().out == b"row \xff \xc3\xa9\r\n"


@pytest.mark.skipif(
    not REAL_POLICY.is_file(), reason="the plugin sources are not beside this package"
)
def test_codex_rewrite_of_the_real_policy(run, plugin):
    shutil.copy(REAL_POLICY, plugin / "user-config" / "offload-policy.md")
    output = run("codex", **{OPTION: "true"})
    assert output.count(HEADING) == 1
    assert "`memory-researcher`" in output
    assert "memory:memory-" not in output
    assert "SendMessage" not in output
    assert output.endswith(CODEX_POLICY[CODEX_POLICY.index("\nUse a listed") :])
