"""The `loopback-seam` feature of `mem-core` (the fetch transport's test seam) never reaches a shipped binary.

With the feature on, the address guard accepts loopback addresses while an environment variable is set, so a test can
run a local server. A release must have neither the code nor the variable's name. Three checks, cheapest first:

- source: the variable's name lives in one file (`net/guard/seam.rs`), and that module is declared under
  `#[cfg(feature = "loopback-seam")]`;
- build files: the feature is not a default one, no crate enables it, and no file that builds or ships a binary
  (`release.yml`, `hatch_build.py`, `pyproject.toml`) names it;
- library: `cargo build --profile fast -p mem-core` (the profile the suite already builds, so its dependencies are
  cached; two lib-only builds) holds the name 0 times in its rlib without the feature, and more than 0 times with it,
  so the check proves it can see the name. An rlib keeps every function, linked or not, so this bites today and
  after a command calls `fetch_raw` (FS4). A linked binary would not: the linker drops the unused transport, and a
  release build with fat LTO costs minutes per run.
"""

import json
import re
import subprocess
import tomllib
from pathlib import Path

import pytest
from support.paths import ENGINE

CORE = ENGINE / "rust" / "mem-core"
SEAM = CORE / "src" / "net" / "guard" / "seam.rs"
FEATURE = "loopback-seam"
JSON = "--message-format=json-render-diagnostics"


def _variable() -> str:
    found = re.search(r'const VARIABLE: &str = "(\w+)"', SEAM.read_text(encoding="utf-8"))
    assert found, "the seam's variable moved: update this guard"
    return found.group(1)


def test_the_variable_name_is_in_the_seam_file_only_and_the_module_is_gated():
    name = _variable()
    holders = {
        path.relative_to(ENGINE).as_posix()
        for path in (ENGINE / "rust").glob("*/src/**/*.rs")
        if name in path.read_text(encoding="utf-8")
    }
    assert holders == {SEAM.relative_to(ENGINE).as_posix()}
    guard = (CORE / "src" / "net" / "guard.rs").read_text(encoding="utf-8")
    assert re.search(rf'#\[cfg\(feature = "{FEATURE}"\)\]\s*mod seam;', guard)
    assert guard.count("seam::") == 1  # one call, inside the gated `public`


def test_no_build_enables_the_feature_by_default_or_ships_it():
    features = tomllib.loads((CORE / "Cargo.toml").read_text(encoding="utf-8"))["features"]
    assert FEATURE in features
    assert FEATURE not in features.get("default", [])
    assert FEATURE not in (ENGINE / "rust" / "mem" / "Cargo.toml").read_text(encoding="utf-8")
    for shipped in (".github/workflows/release.yml", "hatch_build.py", "pyproject.toml"):
        assert FEATURE not in (ENGINE / shipped).read_text(encoding="utf-8"), shipped


def _core_rlib(*features: str) -> bytes:
    built = subprocess.run(
        [
            "cargo",
            "build",
            "--profile",
            "fast",
            "--locked",
            "-p",
            "mem-core",
            "--lib",
            *features,
            JSON,
        ],
        cwd=ENGINE / "rust",
        capture_output=True,
        text=True,
        check=True,
    )
    for line in built.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") == "compiler-artifact" and message["target"]["name"] == "mem_core":
            rlibs = [f for f in message["filenames"] if f.endswith(".rlib")]
            if rlibs:
                return Path(rlibs[0]).read_bytes()
    raise AssertionError("cargo built no mem-core rlib")


@pytest.mark.slow
def test_the_library_has_the_variable_name_only_with_the_feature():
    name = _variable().encode()
    assert name not in _core_rlib()
    assert name in _core_rlib("--features", FEATURE)
