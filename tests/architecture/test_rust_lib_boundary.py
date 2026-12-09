"""The modules `rust/mem/src/lib.rs` declares (`driver`, `fallback`, `installation`, `protocol`) are shared by `main.rs` and the
driver binaries in `src/bin/`; they sit below the commands: a lib module names only `mem_core` and other lib modules
(`crate::fallback`), and a binary in `src/bin/` reaches only lib modules (`mem::driver`). `mem-core`'s own ranks are
checked by `rust/mem-core/tests/layout.rs`."""

import re

from support.paths import ENGINE

SRC = ENGINE / "rust" / "mem" / "src"
LIB_MODULES = set(
    re.findall(r"^pub mod (\w+);", (SRC / "lib.rs").read_text(encoding="utf-8"), re.MULTILINE)
)
CRATE_USE = re.compile(r"\bcrate::(?:\{([^}]*)\}|(\w+))")
MEM_USE = re.compile(r"\bmem::(\w+)")


def _source(path):
    return path.read_text(encoding="utf-8")


def _lib_files(module):
    return [SRC / f"{module}.rs", *sorted((SRC / module).rglob("*.rs"))]


def _names_after_crate(text):
    for group, single in CRATE_USE.findall(text):
        for name in [single] if single else group.replace("\n", " ").split(","):
            if name.strip():
                yield name.strip().split("::")[0].split(" ")[0]


def test_the_lib_modules_are_the_ones_this_guard_knows():
    assert {"driver", "fallback", "installation", "protocol"} == LIB_MODULES, (
        "a lib module moved: update this guard"
    )


def test_a_lib_module_uses_only_lib_modules():
    offenders = [
        f"{path.relative_to(SRC)}: crate::{name}"
        for module in sorted(LIB_MODULES)
        for path in _lib_files(module)
        if path.is_file()
        for name in _names_after_crate(_source(path))
        if name not in LIB_MODULES
    ]
    assert not offenders, f"a lib module names a command or `main`: {offenders}"


def test_a_driver_binary_uses_only_lib_modules():
    bins = sorted((SRC / "bin").glob("*.rs"))
    assert bins, "the driver binaries moved: update this guard"
    offenders = [
        f"{path.relative_to(SRC)}: mem::{name}"
        for path in bins
        for name in MEM_USE.findall(_source(path))
        if name not in LIB_MODULES
    ]
    assert not offenders, f"a driver binary reaches past the lib modules: {offenders}"
