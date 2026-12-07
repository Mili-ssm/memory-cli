"""The hidden `__*` probes live in `rust/mem/src/parity*`; only `main.rs` may reach them, so no command grows a
dependency on test-only code."""

import re

from support.paths import ENGINE

SRC = ENGINE / "rust" / "mem" / "src"
REFERENCE = re.compile(r"\bparity::|\bmod parity\b")


def test_only_main_reaches_the_parity_probes():
    assert (SRC / "parity.rs").is_file(), "the probes moved: update this guard"
    offenders = [
        str(path.relative_to(SRC))
        for path in sorted(SRC.rglob("*.rs"))
        if path != SRC / "main.rs"
        and path != SRC / "parity.rs"
        and SRC / "parity" not in path.parents
        and REFERENCE.search(path.read_text(encoding="utf-8"))
    ]
    assert not offenders, f"only main.rs may reference the parity probes: {offenders}"
