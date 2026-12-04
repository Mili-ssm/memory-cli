"""The memory engine: the `mem` command and the background entries (`mem-auto`, `mem-settle`, ...).

On native Windows every entry stops here with one clear line until the port lands (ADR 0059 in Agent-Skills),
instead of an ImportError on `fcntl`. The Windows CI probe sets `MEM_UNSUPPORTED_OS_OK` to collect the real
failures. It lives in `__init__`, not in a module of its own, because the import-graph tests cap what the hot path
loads; delete it and the variable when the port lands."""

# ruff: file-ignore[non-empty-init-module]
import os
import sys

if sys.platform == "win32" and not os.environ.get("MEM_UNSUPPORTED_OS_OK"):
    print(
        "memory-cli: native Windows is not supported yet (a port is in progress); run it under WSL.",
        file=sys.stderr,
    )
    raise SystemExit(1)
