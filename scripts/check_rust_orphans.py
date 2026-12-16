#!/usr/bin/env python3
"""Fails when a `.rs` file under `rust/*/src` is in the repository but no cargo unit compiles it.

A file that no `mod` declaration reaches (or one whose `mod` line was deleted) still looks like code in review and in
`git ls-files`, but its tests never run. cargo's dep-info (`.d` files, one per unit) lists the sources a unit
compiled, so the check builds every target (`cargo check --all-targets`, which includes the `#[cfg(test)]` modules and
integration tests) and compares that union with the files git lists. Code gated to one operating system is compiled
only there: list such a file in `ONLY_ON` with the `sys.platform` prefix it compiles on, and the other systems skip it.

Run from anywhere: `python3 scripts/check_rust_orphans.py`; CI runs it in the `rust` job.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
RUST = REPO / "rust"
# Repository-relative path -> the `sys.platform` prefix(es) of the only systems that compile it (`#[cfg(...)] mod`).
ONLY_ON: dict[str, tuple[str, ...]] = {"rust/mem-core/src/platform/relay.rs": ("linux", "darwin")}
# One dependency of a Makefile-style line: cargo escapes a space in a path as `\ `.
DEPENDENCY = re.compile(r"(?:\\ |\S)+")


def cargo_check_messages() -> list[str]:
    """The JSON lines of `cargo check --all-targets` for the workspace; a failed build stops the check."""
    built = subprocess.run(
        [
            "cargo",
            "check",
            "--all-targets",
            "--locked",
            "--features",
            "mem-core/loopback-seam",  # the seam's file compiles only with it
            "--message-format=json-render-diagnostics",
        ],
        cwd=RUST,
        capture_output=True,
        text=True,
        check=False,
    )
    if built.returncode != 0:
        sys.stderr.write(built.stderr)
        raise SystemExit(f"cargo check failed (exit {built.returncode})")
    return built.stdout.splitlines()


def compiled_sources() -> set[Path]:
    """Every `.rs` file named by the dep-info of the units `cargo check --all-targets` builds for the workspace."""
    sources: set[Path] = set()
    for line in cargo_check_messages():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") != "compiler-artifact" or not message["target"][
            "src_path"
        ].startswith(str(RUST)):
            continue
        for artifact in message["filenames"]:
            dep_info = Path(artifact).with_suffix(".d")
            # A check build names `libfoo-HASH.rmeta`; its dep-info is `foo-HASH.d`.
            for candidate in (dep_info, dep_info.with_name(dep_info.name.removeprefix("lib"))):
                if candidate.is_file():
                    sources |= rust_files_in(candidate)
    return sources


def rust_files_in(dep_info: Path) -> set[Path]:
    """The `.rs` paths of one Makefile-style `.d` file (`target: dep dep ...`, then one `dep:` line per dependency)."""
    files: set[Path] = set()
    for line in dep_info.read_text(encoding="utf-8").splitlines():
        for word in DEPENDENCY.findall(line):
            path = word.removesuffix(":").replace("\\ ", " ")
            if path.endswith(".rs"):
                files.add((RUST / path).resolve())
    return files


def tracked_sources() -> set[Path]:
    """The `.rs` files of the crates' `src` folders that git tracks or would add (an untracked orphan counts)."""
    listed = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", "rust/*/src/*.rs"],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=True,
    )
    return {
        (REPO / name).resolve()
        for name in listed.stdout.splitlines()
        if sys.platform.startswith(ONLY_ON.get(name, (sys.platform,)))
    }


def main() -> int:
    orphans = sorted(tracked_sources() - compiled_sources())
    for path in orphans:
        print(
            f"not compiled by any cargo unit: {path.relative_to(REPO).as_posix()}", file=sys.stderr
        )
    return 1 if orphans else 0


if __name__ == "__main__":
    sys.exit(main())
