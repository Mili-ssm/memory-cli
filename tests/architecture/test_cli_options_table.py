"""The Rust option table (`rust/mem/src/cli/options.rs`) is generated from the argparse parser and may not drift."""

import argparse
import importlib.util
import sys

from memory_cli import mem
from support.paths import ENGINE

_spec = importlib.util.spec_from_file_location(
    "gen_cli_options", ENGINE / "scripts" / "gen_cli_options.py"
)
assert _spec and _spec.loader
gen = importlib.util.module_from_spec(_spec)
sys.modules["gen_cli_options"] = gen
_spec.loader.exec_module(gen)


def test_the_committed_table_matches_the_argparse_parser() -> None:
    assert gen.TARGET.read_text(encoding="utf-8") == gen.render(), (
        "run python3 scripts/gen_cli_options.py"
    )


def test_the_committed_usage_table_matches_the_argparse_parser() -> None:
    assert gen.USAGE_TARGET.read_text(encoding="utf-8") == gen.render_usage(), (
        "run python3 scripts/gen_cli_options.py"
    )


def test_a_new_option_in_argparse_changes_the_table(monkeypatch) -> None:
    def with_extra_option() -> argparse.ArgumentParser:
        parser = real()
        sub = next(a for a in parser._actions if isinstance(a, argparse._SubParsersAction))  # pyright: ignore[reportPrivateUsage]
        sub.choices["find"].add_argument("--drifted", action="store_true")  # pyright: ignore[reportUnknownMemberType]
        return parser

    real = mem.build_parser
    monkeypatch.setattr(mem, "build_parser", with_extra_option)
    assert "--drifted" in gen.render()
    assert gen.TARGET.read_text(encoding="utf-8") != gen.render()
