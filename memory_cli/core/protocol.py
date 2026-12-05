"""The host contract a plugin adapter relies on: which command-surface revisions this `mem` speaks.

Revision 1 is introduced with memory-cli 0.2.0 (0.1.0 has no `mem protocol`, which is how an adapter rejects it). Revision 2 means `mem hook` exists; `mem protocol` lists the hook events it handles in `hook_events`. A plugin sets `MEM_REQUIRE_PROTOCOL=<N>` before it starts any
entry point; an entry that does not speak N refuses with exit 78 (EX_CONFIG) instead of failing in the middle of a command.
"""

import os
import sys

from memory_cli.core import today

PROTOCOLS = (1, 2)
# The events `mem hook` handles, sorted. It lives here, not in `hooks.registry`, so `commands` need not import `hooks`;
# a test holds it equal to the registry's handlers.
HOOK_EVENTS = (
    "offload-policy",
    "post-compact",
    "pre-compact",
    "session-end",
    "session-env",
    "session-index",
    "session-start-sync",
    "subagent-start",
)
REQUIRE_ENV = "MEM_REQUIRE_PROTOCOL"
EXIT_UNSUPPORTED = 78
_DIST = "memory-cli"


def package_version() -> str:
    """The installed `memory-cli` version, `unknown` when the package metadata is absent.

    Imported here, not at the top: every entry point loads this module, and the valid path never needs the version."""
    from importlib.metadata import PackageNotFoundError, version  # ruff: ignore[import-outside-top-level]

    try:
        return version(_DIST)
    except PackageNotFoundError:
        return "unknown"


def _wanted(raw: str) -> int | None:
    try:
        return int(raw)
    except ValueError:
        return None


def require() -> None:
    """Exit 78 with one stderr line when `MEM_REQUIRE_PROTOCOL` names a revision this `mem` does not speak.

    Every entry point calls it first, so it also applies the test-only `MEM_TODAY` clock pin (`core/today.py`)."""
    today.pin_from_env()
    raw = os.environ.get(REQUIRE_ENV, "")
    if not raw:
        return
    wanted = _wanted(raw)
    if wanted in PROTOCOLS:
        return
    fix = (
        "update the plugin or install an older memory-cli"
        if wanted is not None and wanted < min(PROTOCOLS)
        else "run: uv tool install --upgrade memory-cli"
    )
    listed = ", ".join(map(str, PROTOCOLS))
    print(
        f"memory: this mem (memory-cli {package_version()}) supports protocol {listed}, "
        f"the plugin needs {raw}; {fix}",
        file=sys.stderr,
    )
    sys.exit(EXIT_UNSUPPORTED)
