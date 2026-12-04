"""Plugin options on Codex: the port of the plugin's `codex-options.sh` (ADR 0038).

Codex sets no `CLAUDE_PLUGIN_OPTION_*` variables, so each option is read from the file `agent-memory/<name>` under
the config folder (first line, stripped); a variable that is already set and not empty wins."""

from __future__ import annotations

from typing import TYPE_CHECKING

from memory_cli.core import config

if TYPE_CHECKING:
    from collections.abc import Mapping

# The `userConfig` keys of the plugin's `.claude-plugin/plugin.json` except `store` and `runner` (the engine reads
# those files itself); the plugin's `tests/codex/test_codex_options.py` keeps its own copy equal to plugin.json.
CODEX_OPTION_NAMES = (
    "memories",
    "auto_curation",
    "auto_curation_budget",
    "auto_curation_threshold",
    "auto_settle",
    "auto_settle_minutes",
    "auto_capture",
    "auto_reword",
    "loaded_rules",
    "rules_layout",
    "auto_capture_budget",
    "offload_table",
    "research_depth",
)


def variable(name: str) -> str:
    return f"CLAUDE_PLUGIN_OPTION_{name.upper()}"


def codex_options(env: Mapping[str, str]) -> dict[str, str]:
    """The `CLAUDE_PLUGIN_OPTION_<NAME>` variables the config files add: only options whose variable is unset or
    empty and whose file has a non-blank first line."""
    added: dict[str, str] = {}
    for name in CODEX_OPTION_NAMES:
        if env.get(variable(name)):
            continue
        lines = config.config_lines(env, name)
        if value := (lines[0].strip() if lines else ""):
            added[variable(name)] = value
    return added
