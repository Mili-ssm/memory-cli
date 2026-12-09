"""`python -m memory_cli [--bin NAME] ARGS`: runs the entry of one console script, or `mem` without `--bin`.

A `--bin NAME` whose native binary sits beside this interpreter (`resources.sibling_binary`) runs the binary instead:
every start of that entry reaches it, whoever starts it. The binary defers back to the Python entry with `MEM_IMPL=python`.

The `plugin/bin/` launchers and the children the engine starts for itself
(`core.resources.mem_command`) both come here. `launcher` is imported only for the default path; it loads `mem` for every command but `hook`.
"""

import os
import sys


def _hand_over(name: str, args: list[str]) -> None:
    """Runs the native binary of `name` in place of this process when this installation has one; returns when not."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    binary = resources.sibling_binary(name, sys.executable, os.environ)
    if binary is not None:
        processes.hand_over(binary, args)


if __name__ == "__main__":
    # One static import per name, so the import graph sees each edge; the other entries stay unloaded. A start that
    # the binary takes over hands over before its entry is imported.
    name = sys.argv[2] if sys.argv[1:2] == ["--bin"] and sys.argv[2:3] else ""
    if name == "mem-auto":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import auto

        main = auto.main
    elif name == "mem-capture":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import capture

        main = capture.main
    elif name == "mem-corroborate":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import corroborate

        main = corroborate.main
    elif name == "mem-integrate":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import integrate

        main = integrate.main
    elif name == "mem-research":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import research

        main = research.main
    elif name == "mem-settle":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import settle

        main = settle.main
    elif name == "mem-synthesize":
        _hand_over(name, sys.argv[3:])
        from memory_cli.entry import synthesize

        main = synthesize.main
    elif sys.argv[1:2] == ["--bin"]:
        print(f"memory_cli: unknown --bin name: {name!r}", file=sys.stderr)
        sys.exit(2)
    else:
        from memory_cli import launcher

        main = launcher.main
    if name:
        sys.argv = [name, *sys.argv[3:]]
    sys.exit(main())
