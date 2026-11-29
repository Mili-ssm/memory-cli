#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12,<3.15"  # keep in step with mem.py
# dependencies = ["pyyaml"]
# ///
"""Launcher of the `bin/` commands: `run.py --bin NAME ...` runs the entry of one launcher; anything else runs `mem`.

The dispatch lives in `memory_cli/__main__.py` (the same as `python -m memory_cli`); this file carries the dependency
header for `uv run --script` and finds the package beside it.
"""

import runpy

if __name__ == "__main__":
    runpy.run_module("memory_cli", run_name="__main__", alter_sys=True)
