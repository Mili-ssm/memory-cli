"""The `mem` console script and `python -m memory_cli`: routes `hook` before the heavy command modules load.

`mem hook <event>` runs in every session start and prompt, so it must not pay for importing `memory_cli.mem` and
`memory_cli.commands` (A2 in the native Windows port plan). Everything else goes to `mem.main` unchanged.
"""

from __future__ import annotations

import sys

from memory_cli.core import protocol, today


def main(argv: list[str] | None = None) -> int:
    today.pin_from_env()
    args = sys.argv[1:] if argv is None else argv
    if args[:1] == ["hook"]:
        from memory_cli.hooks import dispatch  # ruff: ignore[import-outside-top-level]

        protocol.require()
        return dispatch.run(args[1:])
    from memory_cli import mem  # ruff: ignore[import-outside-top-level]

    return mem.main(argv)
