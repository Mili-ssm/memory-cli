"""Build hook: compiles the Rust binaries (`BINARIES`) and ships them as wheel scripts next to the Python entry points.

The wheel is platform-specific (it holds a native binary) but not Python-specific. A Linux wheel gets the plain
`linux_<arch>` tag: PyPI needs manylinux/musllinux tags, which the release workflow adds (Rust port, Task 13) and its
publish jobs enforce. Editable installs skip the binary: development uses `cargo build` and `python -m memory_cli`.
"""

import os
import shutil
import subprocess
import sys
import sysconfig
import tomllib
from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

# the `[[bin]]` targets of the `mem` crate: each `mem-*` one replaces a Python console script
BINARIES = (
    "mem",
    "mem-settle",
    "mem-synthesize",
    "mem-research",
    "mem-integrate",
    "mem-auto",
    "mem-capture",
    "mem-corroborate",
)

MACOS_DEPLOYMENT_TARGET = (
    "11.0"  # the oldest macOS on Apple silicon; also the floor for the x86_64 wheel
)


class RustBinaryHook(BuildHookInterface):
    PLUGIN_NAME = "custom"

    def initialize(self, version: str, build_data: dict) -> None:
        if self.target_name != "wheel" or version == "editable":
            return
        root = Path(self.root)
        rust = root / "rust"
        self._require_cargo(rust)
        target = Path(os.environ.get("CARGO_TARGET_DIR", rust / "target"))
        if not target.is_absolute():
            target = root / target  # cargo would resolve it against `rust/`: pin one meaning
        env = dict(os.environ)
        if sys.platform == "darwin":
            env.setdefault("MACOSX_DEPLOYMENT_TARGET", MACOS_DEPLOYMENT_TARGET)
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "-p", "mem", "--target-dir", str(target)],
            cwd=rust,
            env=env,
            check=True,
        )
        for binary in BINARIES:
            name = f"{binary}.exe" if sys.platform == "win32" else binary
            build_data["shared_scripts"][str(target / "release" / name)] = name
        build_data["pure_python"] = False
        # `infer_tag` would pin one wheel per Python version (cp315-cp315): the binary does not link Python
        build_data["tag"] = f"py3-none-{_platform_tag(env)}"

    @staticmethod
    def _require_cargo(rust: Path) -> None:
        if shutil.which("cargo"):
            return
        needed = tomllib.loads((rust / "Cargo.toml").read_text(encoding="utf-8"))["workspace"][
            "package"
        ]["rust-version"]
        message = (
            f"building memory-cli needs Rust {needed} or newer, and `cargo` is not on PATH: "
            "install it with rustup (https://rustup.rs), then `rustup toolchain install "
            + needed
            + "`"
        )
        raise RuntimeError(message)


def _cargo_arch() -> str:
    """The architecture cargo builds for (a Python under Rosetta would report x86_64 on an arm64 toolchain)."""
    host = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    triple = next(line.split(": ", 1)[1] for line in host.splitlines() if line.startswith("host: "))
    return "arm64" if triple.startswith("aarch64") else triple.split("-")[0]


def _platform_tag(env: dict[str, str]) -> str:
    """The tag of the binary just built: never `universal2` (cargo built one architecture)."""
    if sys.platform == "darwin":
        major, minor = env["MACOSX_DEPLOYMENT_TARGET"].split(".")[:2]
        return f"macosx_{major}_{minor}_{_cargo_arch()}"
    return sysconfig.get_platform().replace("-", "_").replace(".", "_")
