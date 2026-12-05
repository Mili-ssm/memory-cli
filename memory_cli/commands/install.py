"""`mem install-command --remove` and the plugin-root record (ADR 0036).

`install-command` no longer creates launchers: the CLI is installed with `uv tool install memory-cli`. `--remove` still
deletes the launchers an older plugin wrote (only files that carry `MARKER`). `record_root` keeps the plugin-root
record the old launchers followed, until a plugin adapter stops refreshing it."""

from __future__ import annotations

import contextlib
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

from memory_cli.core import jobs, resources, safe_io
from memory_cli.core.platform import executables
from memory_cli.core.platform.files import is_link

if TYPE_CHECKING:
    import argparse

MARKER = "# agent-memory launcher (mem install-command)"
RECORD_NAME = resources.PLUGIN_RECORD
# The launchers an older plugin wrote.
LAUNCHERS = ("mem", "mem-research", "mem-synthesize")


def default_bin_dir() -> Path:
    return Path.home() / ".local" / "bin"


def launcher_missing() -> bool:
    """True when no `mem` resolves on PATH (the rule of hooks/subagent-start.sh: `command -v mem`)."""
    return executables.resolve("mem", allow_script=True) is None


def _write_record() -> None:
    root = resources.plugin_root()
    if root is None:  # standalone: no plugin copy for a launcher to follow
        return
    state = jobs.state_dir()
    target = state / RECORD_NAME
    data = str(root).encode()
    safe_io.refuse_symlink_chain(state, target)  # raises UnsafePathError: record_root suppresses it
    with contextlib.suppress(OSError):
        if target.read_bytes() == data:
            return
    jobs.private_dir(target.parent)
    safe_io.replace_file(target, data, 0o600)


def record_root() -> None:
    """Record this copy's root for the launcher; writes only when it differs, never raises or prints."""
    with contextlib.suppress(OSError, RuntimeError):  # a failing hook disturbs every session
        _write_record()


def _is_ours(path: Path) -> bool:
    try:
        if is_link(path):
            return False
        lines = path.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return False
    return len(lines) > 1 and lines[1] == MARKER


def _remove_one(bin_dir: Path, name: str) -> bool:
    """Delete the launcher `name` when it is ours; a file that is not ours stays, with a note on stderr.
    False when the removal failed."""
    target = bin_dir / name
    exists = target.exists() or is_link(target)
    if exists and not _is_ours(target):
        print(
            f"mem: {target} exists and is not an agent-memory launcher; left untouched",
            file=sys.stderr,
        )
        return True
    try:
        if exists:
            target.unlink()
    except OSError as exc:
        print(f"mem: could not remove {target}: {exc.strerror or exc}", file=sys.stderr)
        return False
    print(f"removed {target}" if exists else f"nothing to remove at {target}")
    return True


def cmd_install_command(args: argparse.Namespace) -> int:
    if not args.remove:
        print(
            "mem: install-command no longer creates launchers; install the CLI with: uv tool install memory-cli",
            file=sys.stderr,
        )
        return 2
    bin_dir = Path(args.bin_dir).expanduser() if args.bin_dir else default_bin_dir()
    results = [_remove_one(bin_dir, name) for name in LAUNCHERS]  # every launcher is tried
    return 0 if all(results) else 1


def add_parser(sub: Any) -> None:
    cmd = sub.add_parser(
        "install-command",
        help="no longer installs launchers (use `uv tool install memory-cli`); with --remove, delete the ones an older plugin wrote",
    )
    cmd.add_argument(
        "--remove", action="store_true", help="delete the launchers an older plugin wrote"
    )
    cmd.add_argument(
        "--bin-dir", metavar="DIR", help="where the launchers are (default: ~/.local/bin)"
    )
    cmd.set_defaults(func=cmd_install_command)
