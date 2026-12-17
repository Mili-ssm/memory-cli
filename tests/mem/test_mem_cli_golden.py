"""Golden `mem` command line: every `--help` (stdout) and the stderr and exit code of every usage error.

Pinned at plan base (A5, Task 1) before `build_parser().error` became `UsageError` and the handlers moved to
`commands/`: the stored text stays unchanged across the moves. Regenerate only on purpose:
`UPDATE_GOLDEN=1 pytest tests/mem/test_mem_cli_golden.py`, then read the diff."""

import argparse
import json
import os
import shutil
from pathlib import Path

import pytest
from memory_cli import mem
from parity.usage_parity import option_names, parser_exit, same_meaning
from support import process_mode
from support.paths import FIXTURE, TESTS

GOLDEN = TESTS / "golden" / "mem_cli.json"
# The help of a command the Rust binary prints itself (clap's format, in GOLDEN) differs from argparse's, which the
# Python engine still prints: the Python modes compare these entries with the argparse text kept beside GOLDEN.
# A command leaves this file when Python's parser no longer serves it.
ARGPARSE_GOLDEN = TESTS / "golden" / "mem_cli_argparse.json"

# One invocation per call site that ends in the top parser's error, 12 sites in all (the plan counted ten).
EXIT_USAGE = 2  # argparse's exit code for a usage error
USAGE_ERROR_SITES = 12
USAGE_ERRORS: dict[str, list[str]] = {
    "show --ranges": ["show", "x.md", "--ranges"],
    "memory edit no flags": ["memory", "edit", "m:abc"],
    "terms add --kind": ["terms", "add", "foo", "--kind", "decision"],
    "synthesis add one call": [
        "synthesis",
        "add",
        "s:abc",
        "--section",
        "S",
        "--body-file",
        "b.md",
        "--note-slug",
        "a",
    ],
    "note edit no option": ["note", "edit", "x.md"],
    "note edit --section alone": ["note", "edit", "x.md", "--section", "S"],
    "note dispute --clear with fact": ["note", "dispute", "x.md", "--clear", "--fact", "f"],
    "note confirm no fact": ["note", "confirm", "x.md"],
    "stats PATH": ["stats", "foo"],
    "search no words": ["search", "!!!"],
    "search --links --offset": ["search", "abc", "--links", "--offset", "2"],
    "passages no words": ["passages", ".", "!!!"],
}

# Parse errors of `show`, which the Rust binary parses itself: it hands them to Python, so the text is argparse's
# in every mode (not the clap text that `--help` has).
SHOW_PARSE_ERRORS: dict[str, list[str]] = {
    "show no path": ["show"],
    "show unknown option": ["show", "--bogus", "x"],
    "show path after option": ["show", "a.md", "--outline", "b.md"],
    "show option without value": ["show", "x.md", "--section"],
}


def _subcommand_paths(
    parser: argparse.ArgumentParser, prefix: tuple[str, ...] = ()
) -> list[tuple[str, ...]]:
    """The command path of every subparser, depth first: `("note", "edit")`, `("new", "knowledge")`."""
    paths: list[tuple[str, ...]] = []
    for action in parser._actions:  # argparse has no public listing of subparsers
        if isinstance(action, argparse._SubParsersAction):
            for name, sub in action.choices.items():
                paths.append((*prefix, name))
                paths += _subcommand_paths(sub, (*prefix, name))
    return paths


def _run(argv: list[str], capsys: pytest.CaptureFixture[str]) -> dict[str, object]:
    code: object = None
    try:
        code = mem.main(argv)
    except SystemExit as exit_:
        code = exit_.code
    out = capsys.readouterr()
    return {"code": code, "stdout": out.out, "stderr": out.err}


@pytest.fixture
def store(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    root = tmp_path / "hub"
    shutil.copytree(FIXTURE, root)
    (root / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(root))
    monkeypatch.setenv("COLUMNS", "80")  # argparse wraps help at the terminal width
    return root


def _collect(capsys: pytest.CaptureFixture[str]) -> dict[str, dict[str, object]]:
    golden: dict[str, dict[str, object]] = {}
    for path in [(), *_subcommand_paths(mem.build_parser())]:
        golden["help " + " ".join(path)] = _run([*path, "--help"], capsys)
    for name, argv in USAGE_ERRORS.items():
        golden["error " + name] = _run(argv, capsys)
    for name, argv in SHOW_PARSE_ERRORS.items():
        golden["error " + name] = _run(argv, capsys)
    return golden


@pytest.mark.slow
def test_cli_matches_golden(store, capsys):
    actual = _collect(capsys)
    argparse_keys = json.loads(ARGPARSE_GOLDEN.read_text(encoding="utf-8"))
    if os.environ.get(
        "UPDATE_GOLDEN"
    ):  # Python modes refresh the argparse text, the Rust mode the clap text
        GOLDEN.parent.mkdir(exist_ok=True)
        if process_mode.rust():
            GOLDEN.write_text(json.dumps(actual, indent=1, sort_keys=True) + "\n", encoding="utf-8")
        else:
            argparse_keys = {key: actual[key] for key in argparse_keys}
            ARGPARSE_GOLDEN.write_text(
                json.dumps(argparse_keys, indent=1, sort_keys=True) + "\n", encoding="utf-8"
            )
    expected = json.loads(GOLDEN.read_text(encoding="utf-8"))
    if not process_mode.rust():
        expected |= argparse_keys
    assert sorted(actual) == sorted(expected)
    for key in sorted(expected):
        _assert_same_entry(key, actual[key], expected[key])


def _assert_same_entry(key: str, actual: dict[str, object], expected: dict[str, object]) -> None:
    if process_mode.rust() and _refused_by_parser(key):
        _assert_same_refusal(actual, expected)
    elif process_mode.rust() and key.startswith("help "):
        _assert_same_help(key, actual, expected)
    else:
        assert _words(actual) == _words(expected), key


def _refused_by_parser(key: str) -> bool:
    """Python's own parser refuses this line, so the binary prints its own usage instead of argparse's."""
    argv = {**USAGE_ERRORS, **SHOW_PARSE_ERRORS}.get(key.removeprefix("error "))
    return argv is not None and parser_exit(argv) == EXIT_USAGE


def _assert_same_refusal(actual: dict[str, object], expected: dict[str, object]) -> None:
    """The status, the empty stdout, the usage shape and the meaning of the message stay, not argparse's bytes."""
    assert actual["code"] == expected["code"]
    assert actual["stdout"] == expected["stdout"]
    assert not actual["stdout"]
    err = str(actual["stderr"])
    assert err.startswith("usage: ") and ": error: " in err, err
    assert same_meaning(err, str(expected["stderr"])), (actual, expected)


def _assert_same_help(key: str, actual: dict[str, object], expected: dict[str, object]) -> None:
    """Help the binary prints itself (its own layout, or clap's) keeps the status, the empty stderr, the usage line and
    every option argparse's help lists; a help it does not print itself stays equal word for word."""
    if _words(actual) == _words(expected):
        return
    assert actual["code"] == expected["code"] == 0, key
    assert actual["stderr"] == expected["stderr"]
    assert not actual["stderr"], key
    out = str(actual["stdout"])
    assert out.startswith("usage: "), key
    assert option_names(str(expected["stdout"])) <= option_names(out), key


def _words(entry: dict[str, object]) -> dict[str, object]:
    """The entry with its text reduced to words: argparse wraps usage lines differently across Python versions
    (3.12.0 puts a lone `...` on its own line), and a move must keep every word, not every line break."""
    return {
        key: " ".join(value.split()) if isinstance(value, str) else value
        for key, value in entry.items()
    }


def test_golden_covers_help_and_errors(store, capsys):
    golden = json.loads(GOLDEN.read_text(encoding="utf-8"))
    helps = [k for k in golden if k.startswith("help ")]
    errors = [k for k in golden if k.startswith("error ") and k[6:] in USAGE_ERRORS]
    show_errors = [k for k in golden if k[6:] in SHOW_PARSE_ERRORS]
    assert len(helps) == len(_subcommand_paths(mem.build_parser())) + 1
    assert len(errors) == USAGE_ERROR_SITES
    assert len(show_errors) == len(SHOW_PARSE_ERRORS)
    assert all(
        golden[k]["code"] == EXIT_USAGE and ": error:" in golden[k]["stderr"] for k in show_errors
    )
    assert all(golden[k]["code"] == 0 for k in helps)
    assert all(
        golden[k]["code"] == EXIT_USAGE and "mem: error:" in golden[k]["stderr"] for k in errors
    )
