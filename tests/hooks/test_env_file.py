"""`bash_quote` writes what bash `printf %q` prints (`CLAUDE_ENV_FILE` is sourced by bash, Git Bash on Windows)."""

import os
import shutil
import subprocess

import pytest
from memory_cli.hooks import env_file

VALUES = [
    "plain",
    "a b",
    "it's",
    'say "hi"',
    "$HOME",
    "a`b`",
    "back\\slash",
    "~",
    "~user",
    "a~b",
    "x=~y",
    "p:~q",
    "#",
    "a#b",
    "k=#",
    "!",
    "a!b",
    "*?[]{}",
    "a,b",
    "a;b&c|d<e>f(g)",
    "new\nline",
    "tab\there",
    "C:\\Users\\a b",
    "/a path/store",
    "%+-./:=@_",
    "\x1b\x07\x08\x0c\x0b\r\x01\x7f",
    "q'\\\x01",
    "é",
    "日本 é\t",
    "",
]
# On Windows the `bash` on PATH may be WSL's, which sees neither `C:\` paths nor the arguments as given: the bash
# comparisons run on POSIX only (Claude Code sources the file in Git Bash, which quotes like the bash checked here).
BASH = shutil.which("bash") if os.name != "nt" else None


def _bash_major() -> int:
    if BASH is None:
        return 0
    done = subprocess.run(
        [BASH, "-c", 'printf %s "${BASH_VERSINFO[0]}"'], capture_output=True, text=True, check=False
    )
    return int(done.stdout or 0)


# bash 3.2 (macOS) leaves a `~` bare where bash 4+ escapes it; both read back the same value
MODERN_BASH = _bash_major() >= 4


@pytest.mark.skipif(not MODERN_BASH, reason="needs bash 4 or later on POSIX")
@pytest.mark.parametrize("value", VALUES, ids=repr)
def test_bash_quote_equals_printf_q(value):
    # C locale: bash writes a non-ASCII byte as `$'\ooo'`, the form `bash_quote` always uses
    done = subprocess.run(
        [str(BASH), "-c", 'printf %q "$1"', "_", value],
        env={"LC_ALL": "C", "PATH": ""},
        capture_output=True,
        check=True,
    )
    assert env_file.bash_quote(value).encode() == done.stdout


@pytest.mark.skipif(BASH is None, reason="bash is not installed")
@pytest.mark.parametrize("value", VALUES, ids=repr)
def test_a_quoted_value_reads_back_in_bash(value):
    done = subprocess.run(
        [str(BASH), "-c", f'x={env_file.bash_quote(value)}; printf %s "$x"'],
        env={"PATH": ""},
        capture_output=True,
        check=True,
    )
    assert done.stdout == value.encode()


@pytest.mark.skipif(BASH is None, reason="bash is not installed")
@pytest.mark.parametrize("value", VALUES, ids=repr)
def test_an_exported_line_reads_back_in_bash(tmp_path, value):
    """The file is sourced: `export NAME=VALUE`, as `export` written by the hook, gives the value back."""
    path = tmp_path / "env"
    env_file.export({"CLAUDE_ENV_FILE": str(path)}, "X", value)
    done = subprocess.run(
        [str(BASH), "-c", f'. {env_file.bash_quote(str(path))}; printf %s "$X"'],
        env={"PATH": ""},
        capture_output=True,
        check=True,
    )
    assert done.stdout == value.encode()


def test_export_appends_lines(tmp_path):
    path = tmp_path / "env"
    path.write_bytes(b"export OLD=1\n")
    env = {"CLAUDE_ENV_FILE": str(path)}
    env_file.export(env, "A", "x y")
    env_file.export(env, "B", "")
    assert path.read_bytes() == b"export OLD=1\nexport A=x\\ y\nexport B=''\n"


def test_export_is_silent_without_a_file_or_with_an_unwritable_one(tmp_path):
    env_file.export({}, "A", "1")
    env_file.export({"CLAUDE_ENV_FILE": str(tmp_path / "missing" / "env")}, "A", "1")
    env_file.export({"CLAUDE_ENV_FILE": str(tmp_path)}, "A", "1")  # a folder
