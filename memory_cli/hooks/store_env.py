"""Which note store and memories folder a hook hands to `mem`: the port of the plugin's `store-env.sh`.

Pure over an explicit environment mapping. The store follows `memory_cli.core.config` (option, else the `store`
config file, else a marked default store); the option names are the plugin's `CLAUDE_PLUGIN_OPTION_*` variables.
Differences kept from the bash: the configured path is handed over as written (no `~` expansion; `mem` expands it)."""

from __future__ import annotations

from typing import TYPE_CHECKING

from memory_cli.core import config

if TYPE_CHECKING:
    from collections.abc import Mapping

OPTION_STORE = "CLAUDE_PLUGIN_OPTION_STORE"
OPTION_MEMORIES = "CLAUDE_PLUGIN_OPTION_MEMORIES"


def default_store_dir(env: Mapping[str, str]) -> str:
    """The default store folder when it holds the marker, else "" (an unmarked folder is an init cut short)."""
    path = config.default_store(env)
    return str(path) if path is not None else ""


def config_store(env: Mapping[str, str]) -> str:
    """The first line of the `store` config file, stripped; "" when there is no file, folder or line."""
    lines = config.config_lines(env, "store")
    return lines[0].strip() if lines else ""


def store_env(env: Mapping[str, str]) -> dict[str, str]:
    """The `MEM_STORE` / `MEM_MEMORIES` a hook exports: only the ones that have a value."""
    exported: dict[str, str] = {}
    store = env.get(OPTION_STORE) or config_store(env) or default_store_dir(env)
    if store:
        exported["MEM_STORE"] = store
    if env.get(OPTION_MEMORIES):
        exported["MEM_MEMORIES"] = env[OPTION_MEMORIES]
    return exported
