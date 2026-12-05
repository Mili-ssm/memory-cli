"""Build hook: compiles the Rust `mem` binary and ships it as a wheel script next to the Python entry points.

The wheel is platform-specific (it holds a native binary) but not Python-specific. A Linux wheel gets the plain
`linux_<arch>` tag: PyPI needs manylinux/musllinux tags, which the release workflow adds (Rust port, Task 13). Editable installs skip the binary: development uses
`cargo build` and `python -m memory_cli`.
"""

import os
import subprocess
import sys
import sysconfig
from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface


class RustBinaryHook(BuildHookInterface):
    PLUGIN_NAME = "custom"

    def initialize(self, version: str, build_data: dict) -> None:
        if self.target_name != "wheel" or version == "editable":
            return
        rust = Path(self.root) / "rust"
        target = Path(os.environ.get("CARGO_TARGET_DIR", rust / "target"))
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "-p", "mem", "--target-dir", str(target)],
            cwd=rust,
            check=True,
        )
        name = "mem.exe" if sys.platform == "win32" else "mem"
        build_data["shared_scripts"][str(target / "release" / name)] = name
        build_data["pure_python"] = False
        # `infer_tag` would pin one wheel per Python version (cp315-cp315): the binary does not link Python
        platform_tag = sysconfig.get_platform().replace("-", "_").replace(".", "_")
        build_data["tag"] = f"py3-none-{platform_tag}"
