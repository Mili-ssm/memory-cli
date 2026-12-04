"""On Codex the hooks read plugin options from one file per option (ADR 0038): ports of
`plugins/memory/tests/codex/test_codex_options.py` (each test is named after the plugin test it mirrors)."""

import json
import subprocess
import sys

import pytest
from memory_cli.hooks import codex_options
from support.paths import ENGINE

AUTO_CAPTURE = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
PLUGIN_JSON = ENGINE.parent.parent / "plugins" / "memory" / ".claude-plugin" / "plugin.json"


def _run(tmp_path, files=None, env=None, xdg=True):
    """The variables `codex_options` adds, with the option files in the XDG (or the HOME) config folder."""
    home = tmp_path / "home"
    cfg = (tmp_path / "xdg" if xdg else home / ".config") / "agent-memory"
    cfg.mkdir(parents=True, exist_ok=True)
    for name, text in (files or {}).items():
        (cfg / name).write_text(text, encoding="utf-8", newline="\n")
    e = {"HOME": str(home), **(env or {})}
    if xdg:
        e["XDG_CONFIG_HOME"] = str(tmp_path / "xdg")
    return codex_options.codex_options(e)


def test_file_sets_unset_option(tmp_path):
    assert _run(tmp_path, {"auto_capture": "true\n"}) == {AUTO_CAPTURE: "true"}


def test_set_variable_wins(tmp_path):
    assert _run(tmp_path, {"auto_capture": "true\n"}, {AUTO_CAPTURE: "false"}) == {}


def test_an_empty_variable_is_filled_from_the_file(tmp_path):
    assert _run(tmp_path, {"auto_capture": "true\n"}, {AUTO_CAPTURE: ""}) == {AUTO_CAPTURE: "true"}


def test_missing_file_leaves_unset(tmp_path):
    assert _run(tmp_path) == {}


def test_whitespace_stripped(tmp_path):
    assert _run(tmp_path, {"auto_capture": "  true \t\nignored\n"}) == {AUTO_CAPTURE: "true"}


def test_a_blank_file_leaves_unset(tmp_path):
    assert _run(tmp_path, {"auto_capture": " \n"}) == {}


def test_xdg_config_home_honoured(tmp_path):
    (tmp_path / "home" / ".config" / "agent-memory").mkdir(parents=True)
    (tmp_path / "home" / ".config" / "agent-memory" / "auto_capture").write_text(
        "from-home\n", encoding="utf-8"
    )
    assert _run(tmp_path, {"auto_capture": "from-xdg\n"}) == {AUTO_CAPTURE: "from-xdg"}


def test_home_config_used_without_xdg(tmp_path):
    assert _run(tmp_path, {"auto_capture": "true\n"}, xdg=False) == {AUTO_CAPTURE: "true"}


def test_no_config_folder_adds_nothing():
    assert codex_options.codex_options({}) == {}


def test_every_option_has_its_own_file_and_variable(tmp_path):
    files = {name: f"{name}-value\n" for name in codex_options.CODEX_OPTION_NAMES}
    got = _run(tmp_path, files)
    assert got == {f"CLAUDE_PLUGIN_OPTION_{n.upper()}": f"{n}-value" for n in files}


def test_store_and_runner_files_are_left_to_the_engine(tmp_path):
    assert _run(tmp_path, {"store": "/s\n", "runner": "claude\n"}) == {}


@pytest.mark.skipif(
    not PLUGIN_JSON.is_file(), reason="the plugin sources are not beside this package"
)
def test_option_list_matches_plugin_json():
    declared = set(json.loads(PLUGIN_JSON.read_text(encoding="utf-8"))["userConfig"]) - {
        "store",
        "runner",
    }
    assert set(codex_options.CODEX_OPTION_NAMES) == declared


@pytest.mark.slow
def test_the_hook_helpers_and_the_launcher_load_neither_mem_nor_the_command_modules():
    code = (
        "import sys; from memory_cli import launcher; "
        "from memory_cli.hooks import store_env, codex_options, hook_record; "
        "print(sorted(m for m in sys.modules if m == 'memory_cli.mem' or m.startswith('memory_cli.commands')))"
    )
    done = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout.strip() == "[]"
