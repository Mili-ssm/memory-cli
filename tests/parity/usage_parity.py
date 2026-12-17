"""What a usage error or `--help` must keep when the binary answers it with its own text.

argparse's wording differs between Python versions, so the binary prints its own usage and help (task 12y). For a line
that Python's own parser refuses or answers with help, the contract is what the user can rely on, not the bytes:
the exit status (2 for an error, 0 for help), which stream is empty, that nothing was written (the callers compare the
files), and, for help, that every option Python's help lists is listed.
"""

import contextlib
import io
import re
from collections.abc import Sequence

from memory_cli import mem

EXIT_USAGE = 2
Result = tuple  # (exit code, stdout, stderr, ...): the streams are text or bytes
OPTION_LINE = re.compile(r"^ {2}(-[^\s,]+(?:, -[^\s,]+)*)", re.MULTILINE)


def parser_exit(args: Sequence[str]) -> int | None:
    """The status Python's parser exits with for `args` (2 for a usage error, 0 for help), `None` when it accepts them."""
    if (
        args and args[0] == "hook"
    ):  # the launcher runs `mem hook` before the parser: its lines are never usage text
        return None
    sink = io.StringIO()
    with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
        try:
            mem.build_parser().parse_args(list(args))
        except SystemExit as stop:
            return stop.code if isinstance(stop.code, int) else 1
    return None


def option_names(help_text: str) -> set[str]:
    """Every option spelling the options section of a help text lists."""
    return {name for line in OPTION_LINE.findall(help_text) for name in line.split(", ")}


def _text(stream: str | bytes) -> str:
    return stream if isinstance(stream, str) else stream.decode("utf-8", errors="replace")


def is_command_refusal(python: Result) -> bool:
    """Python's command, not its parser, refused the line with a usage error (`mem.py` turns `common.UsageError` into
    `parser.error`): exit 2, nothing on stdout, the usage line and `error: <message>` on stderr."""
    err = _text(python[2])
    return (
        python[0] == EXIT_USAGE
        and not python[1]
        and err.startswith("usage: ")
        and ": error: " in err
    )


def assert_same_outcome(args: Sequence[str], rust: Result, python: Result) -> None:
    """Python's parser refuses or helps `args`: the binary keeps the exit status and the empty stream, and a help
    lists at least the options Python's lists. A usage error of the command itself (`is_command_refusal`) keeps the
    status, the empty stdout and the message. Any other line is compared byte for byte."""
    expected = parser_exit(args)
    if expected is None and is_command_refusal(python):
        assert rust[0] == EXIT_USAGE, rust
        assert not rust[1], rust
        assert is_usage_error(_text(rust[2]), "mem"), rust
        assert same_meaning(_text(rust[2]), _text(python[2])), (rust, python)
        assert tuple(rust[3:]) == tuple(python[3:]), (rust, python)  # what the call left behind
        return
    if expected is None:
        assert rust == python, (rust, python)
        return
    assert python[0] == expected
    assert rust[0] == expected, rust  # property kept: the exit status
    out, err = _text(rust[1]), _text(rust[2])
    if expected == 0:
        assert not err and not python[2], (rust, python)  # help: stderr empty
        assert option_names(_text(python[1])) <= option_names(out), (rust, python)
    else:
        assert not out and not python[1], (rust, python)  # an error: stdout empty
        assert is_usage_error(err, error_prog(_text(python[2])) or ""), (rust, python)


ROOT_USAGE = re.compile(r"usage: mem(?:\s|$)")


def error_prog(err: str) -> str | None:
    """The program named before `: error: ` (`mem` for the root parser, `mem triage` for a subparser), `None` when
    `err` holds no usage error."""
    head, found, _ = err.rpartition(": error: ")
    return head.splitlines()[-1] if found and head else None


def is_usage_error(err: str, prog: str) -> bool:
    """Whether `err` opens with `usage: mem` (the layout after that differs by Python version) and names `prog`
    before `: error: `."""
    return ROOT_USAGE.match(err) is not None and error_prog(err) == prog


def error_message(err: str) -> str:
    """The words after `error: ` in a usage error, whitespace collapsed (argparse wraps them by version)."""
    return " ".join(err.rsplit(": error: ", 1)[-1].split())


def same_meaning(rust: str, python: str) -> bool:
    """Whether two error messages say the same: equal, or equal once a repeated positional's `[NAME ...]` is dropped
    (Python 3.12 lists `PATH [PATH ...]` where 3.15 lists `PATH`)."""
    plain = re.compile(r" \[\S+ \.\.\.\]")
    return error_message(rust) == error_message(python) or plain.sub(
        "", error_message(rust)
    ) == plain.sub("", error_message(python))


def handed_over(args: Sequence[str], code: int, err: str) -> bool:
    """What the lone binary (no `mem-py` beside it) did with `args`: handed it over, or, for a line Python's parser
    refuses or helps, answered it itself with the same exit status (or handed it over too: a deferral is correct)."""
    left_to_python = "mem-py" in err and code != 0
    expected = parser_exit(args)
    if expected is None:
        return left_to_python
    # the binary answers a refused line it reads for certain, and hands over one it does not
    answered = code == expected and "mem-py" not in err and (expected == 0 or "usage: " in err)
    return answered or left_to_python


def assert_same_outcomes(
    lines: Sequence[Sequence[str]], rust: Sequence[Result], python: Sequence[Result]
) -> None:
    """[`assert_same_outcome`] for each call of a run."""
    assert len(rust) == len(python) == len(lines)
    for args, rust_result, python_result in zip(lines, rust, python, strict=True):
        assert_same_outcome(args, rust_result, python_result)
