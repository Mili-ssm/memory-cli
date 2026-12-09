"""`python -m memory_cli [--bin NAME] ARGS`: runs the entry of one console script, or `mem` without `--bin`.

A `--bin NAME` whose native binary sits beside this interpreter (`resources.sibling_binary`) runs the binary instead:
every start of that entry reaches it, whoever starts it. The binary defers back to the Python entry with `MEM_IMPL=python`.

The `plugin/bin/` launchers and the children the engine starts for itself
(`core.resources.mem_command`) both come here. `launcher` is imported only for the default path; it loads `mem` for every command but `hook`.
"""

import os
import subprocess
import sys

from memory_cli.core import resources


def _hand_over(name: str, args: list[str]) -> None:
    """Runs the native binary of `name` when this installation has one, in place of this process (Windows has no
    `exec`: it waits and ends with the binary's exit code). Returns when there is none."""
    binary = resources.sibling_binary(name, sys.executable, os.environ)
    if binary is None:
        return
    if sys.platform == "win32":
        sys.exit(subprocess.call([str(binary), *args]))
    os.execv(binary, [str(binary), *args])


if __name__ == "__main__":
    # One static import per name, so the import graph sees each edge; the other entries stay unloaded.
    name = sys.argv[2] if sys.argv[1:2] == ["--bin"] and sys.argv[2:3] else ""
    if name == "mem-auto":
        from memory_cli.entry import auto

        main = auto.main
    elif name == "mem-capture":
        from memory_cli.entry import capture

        main = capture.main
    elif name == "mem-corroborate":
        from memory_cli.entry import corroborate

        main = corroborate.main
    elif name == "mem-integrate":
        from memory_cli.entry import integrate

        main = integrate.main
    elif name == "mem-research":
        from memory_cli.entry import research

        main = research.main
    elif name == "mem-settle":
        from memory_cli.entry import settle

        main = settle.main
    elif name == "mem-synthesize":
        from memory_cli.entry import synthesize

        main = synthesize.main
    elif sys.argv[1:2] == ["--bin"]:
        print(f"memory_cli: unknown --bin name: {name!r}", file=sys.stderr)
        sys.exit(2)
    else:
        from memory_cli import launcher

        main = launcher.main
    if name:
        _hand_over(name, sys.argv[3:])
        sys.argv = [name, *sys.argv[3:]]
    sys.exit(main())
