"""`MEM_IMPL=python-process` or `MEM_IMPL=rust`: the CLI-level tests run `mem` as a process, the way a Rust binary would be.

`mem.main(argv)` and `launch.run_entry` start `python -m memory_cli [--bin NAME] argv` with the test's current
environment (plus the pinned day as `MEM_TODAY`), working folder and standard input. What the process prints reaches
`sys.stdout` and `sys.stderr`, so `capsys` and `capfd` see it; the exit code is the return value. A test that needs the
engine in its own process carries `pytest.mark.inprocess_only` and is skipped in this mode.

`MEM_IMPL=rust` runs the Rust `mem` binary instead of `python -m memory_cli` (the driver entries that ship as binaries,
`RUST_BINARIES`, run theirs; the other `mem-*` entries stay Python, as they ship). The binary hands every command it has not ported to a sibling `mem-py`, so `prepare` lays out what an install
has: a folder holding `mem` (`MEM_RUST_BIN`, an absolute path, else `cargo build --profile fast -p mem` once per session, honouring
`CARGO_TARGET_DIR`) and a copy of this environment's `mem-py` console script (on Windows a trampoline that embeds its
interpreter path, so the copy runs; no shim, and no test-only lookup in the binary).

`MEM_IMPL=rust-only` is `rust` without the launcher: `mem-py` is laid out nowhere, so every hand-over to Python fails
with the binary's own message (exit 1). It exists to measure how much of the suite the binary answers alone
(`scripts/port_coverage.py` reports a run); a test that checks a hand-over fails in it by design. It is a test mode,
not a product flag. `rust()` is true in both modes; `handover_allowed()` tells them apart."""

import atexit
import contextlib
import functools
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import sysconfig
import tempfile
from collections.abc import Callable
from pathlib import Path

import pytest
from memory_cli.core import resources
from support import clock, driver_install, hatch_binaries

VARIABLE = "MEM_IMPL"
MODE = "python-process"
RUST_MODE = "rust"
RUST_ONLY_MODE = "rust-only"  # `rust` with no `mem-py` beside the binary
RUST_BINARIES = hatch_binaries.read()  # `hatch_build.BINARIES`
# Driver binaries that are written and tested but not registered (not in `BINARIES`, `NATIVE_ENTRIES` or the wheel):
# the harness builds and lays them out, and only `mem_command(entry, native=True)` reaches one; every other caller
# still gets Python for that entry. A binary leaves this list when its last pull request registers it. Now: mem-auto, mem-integrate.
UNROUTED_BINARIES: tuple[str, ...] = ("mem-auto", "mem-integrate")
STARTS_LOG = (
    "starts.log"  # the Python starts of the Windows driver install (`support.driver_install`)
)
RUST_DIR_VAR = "TEST_RUST_BIN_DIR"  # the session's folder, handed from the pytest controller to its xdist workers
MARKER = "inprocess_only"
TIMEOUT = 300
KILL_GRACE = 10  # seconds to wait for a killed tree and its pipes


_IMPL = os.environ.get(VARIABLE)  # read once: the per-test environment drops every `MEM_*` variable
_ENABLED = _IMPL in {MODE, RUST_MODE, RUST_ONLY_MODE}
_RUST = {"dir": os.environ.get(RUST_DIR_VAR)}  # a holder, not a global the controller rebinds
_STARTS = {"rust": 0, "python": 0}  # what `mem_command` handed out since `reset_starts`
_HANDOVERS: set[str] = (
    set()
)  # the kinds of the hand-over lines the binary printed since `reset_starts`
# The line the binary prints, after its own first line, when `mem-py` is not beside it (`fallback::handover_line`).
HANDOVER_LINE = re.compile(r"^mem: hand-over \((unported|byte-exact|unclassified)\)", re.MULTILINE)


def shipped_and_unrouted() -> tuple[str, ...]:
    """The binaries the harness builds and lays out: the registered ones and `UNROUTED_BINARIES`."""
    return (*RUST_BINARIES, *UNROUTED_BINARIES)


def mode() -> str | None:
    """The `MEM_IMPL` this process started with (None: tests call the engine in process)."""
    return _IMPL


def reset_starts() -> None:
    _STARTS.update(rust=0, python=0)
    _HANDOVERS.clear()


def handover_kinds() -> list[str]:
    """The sorted, distinct kinds of hand-over the binary reported since `reset_starts` (`rust-only` runs only)."""
    return sorted(_HANDOVERS)


def starts() -> tuple[int, int]:
    """(Rust binaries, Python `mem-*` entries) started through `mem_command` since `reset_starts`."""
    return _STARTS["rust"], _STARTS["python"]


def note_handovers(stderr: bytes | str | None) -> None:
    """Records the hand-over kinds named in what a Rust binary wrote to stderr."""
    if isinstance(stderr, bytes):
        stderr = stderr.decode("utf-8", errors="replace")
    _HANDOVERS.update(HANDOVER_LINE.findall(stderr or ""))


def note_direct_start(argv: object) -> bool:
    """Counts a start that a test made by its own path, not through `mem_command`. A Rust binary (a program named
    like one of `RUST_BINARIES`, outside this installation's scripts folder and the session's folder, which
    `mem_command` already counts) is a Rust start. A Python start is this interpreter (`python -m memory_cli`,
    `-c`) or a `mem*` script of this installation (Python's `mem` or the `mem-py` launcher, so the Python oracle of a
    parity comparison too); `mem_command`'s own `-P -m memory_cli` form is skipped, it counted itself. Python
    starts are informational: the headline is the tests that started Rust. Returns whether it was a Rust start."""
    if not rust() or not isinstance(argv, list | tuple) or not argv:
        return False
    try:
        program = Path(os.fspath(argv[0]))
    except TypeError:
        return False
    scripts = Path(sysconfig.get_path("scripts")).resolve()
    stem = program.name.removesuffix(".exe")
    if _is_python_start(argv, program, scripts):
        _STARTS["python"] += 1
    elif stem in shipped_and_unrouted():
        folders = {scripts, Path(_RUST["dir"] or "\0").resolve()}
        if program.parent.resolve() not in folders:
            _STARTS["rust"] += 1
            return True
    return False


def _is_python_start(argv: list | tuple, program: Path, scripts: Path) -> bool:
    if program.parent.resolve() == scripts and program.name.startswith("mem"):
        return program.name.removesuffix(".exe") not in RUST_BINARIES
    return str(argv[0]) == sys.executable and list(argv[1:4]) != ["-P", "-m", "memory_cli"]


def enabled() -> bool:
    return _ENABLED


def rust() -> bool:
    """The Rust binary answers (`rust` and `rust-only`)."""
    return _IMPL in {RUST_MODE, RUST_ONLY_MODE}


def handover_allowed() -> bool:
    """False in `rust-only`: no `mem-py` is laid out, so a hand-over to Python fails."""
    return _IMPL != RUST_ONLY_MODE


@functools.cache
def _build_rust_binaries() -> dict[str, Path]:
    """Private copies of the built binaries, made once per process and removed at its exit.

    Each xdist worker builds; a build that relinks `target/fast/<name>` unlinks it first, so a copy taken from the
    shared path in that moment finds no file (seen on macOS CI). The copy is retried after a fresh build, and every
    caller then copies from the private path, which no build touches."""
    private = Path(tempfile.mkdtemp(prefix="mem-tests-bin-"))
    atexit.register(shutil.rmtree, private, ignore_errors=True)
    for attempt in range(3):
        try:
            return {
                name: Path(shutil.copy2(built, private / built.name))
                for name, built in _cargo_build().items()
            }
        # Windows: a relink in progress denies the read instead.
        except (FileNotFoundError, PermissionError):
            if attempt == 2:
                raise
    raise AssertionError("unreachable")


def _cargo_build() -> dict[str, Path]:
    """`cargo build` of every binary in `RUST_BINARIES`, named one by one: never "the last executable `-p mem` built"."""
    rust_root = Path(__file__).resolve().parents[2] / "rust"
    bins = [part for name in shipped_and_unrouted() for part in ("--bin", name)]
    built = subprocess.run(
        [
            "cargo",
            "build",
            "--profile",
            "fast",
            "--locked",
            "-p",
            "mem",
            *bins,
            "--message-format=json-render-diagnostics",
        ],
        cwd=rust_root,
        capture_output=True,
        text=True,
        check=True,
    )
    found: dict[str, Path] = {}
    for line in built.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        name = message.get("target", {}).get("name")
        if message.get("reason") == "compiler-artifact" and message.get("executable") and name:
            found[name] = Path(message["executable"])
    if missing := [name for name in shipped_and_unrouted() if name not in found]:
        raise RuntimeError(f"cargo built no executable for {missing}")
    return found


def _build_rust_binary() -> Path:
    """The built `mem`."""
    return _build_rust_binaries()["mem"]


def _exe(name: str) -> str:
    return f"{name}.exe" if os.name == "nt" else name


def _rust_binaries() -> dict[str, Path]:
    """The binaries to lay out: `MEM_RUST_BIN` names `mem`, and the others are beside it; else a build."""
    given = os.environ.get("MEM_RUST_BIN")
    if not given:
        return _build_rust_binaries()
    beside = Path(given).parent
    return {
        name: Path(given) if name == "mem" else beside / _exe(name)
        for name in shipped_and_unrouted()
    }


def _binary_path(folder: str, name: str) -> Path:
    """Where the session's folder keeps `name`. A driver binary defers to the `python` of its own installation, which
    on Windows is not read off `mem-py` (a trampoline): there it sits in the scripts folder of a venv, as in a real
    install, and elsewhere beside `mem` (it reads the interpreter off `mem-py`)."""
    if name == "mem" or os.name != "nt":
        return Path(folder) / _exe(name)
    return Path(folder, "venv", "Scripts") / _exe(name)


def _lay_out(folder: str, binaries: dict[str, Path], launcher: Path | None) -> None:
    """Copies the binaries (and the launcher, unless `None`: `rust-only`) into `folder`."""
    if os.name == "nt" and any(name != "mem" for name in binaries):
        driver_install.create(Path(folder) / "venv", Path(folder) / STARTS_LOG)
    for name, binary in binaries.items():
        shutil.copy2(binary, _binary_path(folder, name))
    if os.name == "nt" and len(binaries) > 1 and "mem" in binaries:
        # the drivers look for `mem` beside them, where an install has it
        shutil.copy2(binaries["mem"], Path(folder, "venv", "Scripts"))
    if launcher:
        shutil.copy2(launcher, folder)


def prepare() -> str | None:
    """Controller only, once per session (`MEM_IMPL=rust`): the folder `mem` runs from; the caller removes it."""
    if not rust():
        return None
    binaries = _rust_binaries()
    launcher = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
    needed = [*binaries.values(), *([launcher] if handover_allowed() else [])]
    for binary in needed:
        if not binary.is_absolute() or not binary.is_file():
            raise RuntimeError(f"MEM_IMPL=rust needs {binary} (the binaries and the launcher)")
    folder = tempfile.mkdtemp(prefix="mem-tests-rust-")
    _lay_out(folder, binaries, launcher if handover_allowed() else None)
    if missing := [n for n in shipped_and_unrouted() if not _binary_path(folder, n).is_file()]:
        raise RuntimeError(f"MEM_IMPL=rust laid out no binary for {missing} in {folder}")
    _RUST["dir"] = os.environ[RUST_DIR_VAR] = folder
    return folder


def mem_command(entry: str | None, *, native: bool = False) -> list[str]:
    """What starts `mem` (or the `mem-*` entry): the binary in `MEM_IMPL=rust` (the driver binaries as an install
    ships them, in place of the Python console script; one that is missing fails the test, never runs Python in its
    place), else this installation's Python. `native=True` also reaches an entry of `UNROUTED_BINARIES`, which every
    other caller gets as Python (and in the Python mode this stays Python)."""
    name = entry or "mem"
    if rust() and (name in RUST_BINARIES or (native and name in UNROUTED_BINARIES)):
        assert _RUST["dir"], "process_mode.prepare() did not run"
        binary = _binary_path(_RUST["dir"], name)
        assert binary.is_file(), f"MEM_IMPL=rust: the binary {binary} is missing"
        _STARTS["rust"] += 1
        return [str(binary)]
    _STARTS["python"] += 1
    return resources.mem_command(entry)


def entry_name(main: Callable[..., int | None]) -> str | None:
    """The `--bin` name of an entry's `main` (`memory_cli.entry.auto` is `mem-auto`); None for `mem`."""
    module = getattr(main, "__module__", "")
    if module.startswith("memory_cli.entry."):
        return "mem-" + module.rsplit(".", 1)[1]
    return None


def run(
    entry: str | None, argv: list[str], env: dict[str, str], cwd: str | None, stdin: str
) -> subprocess.CompletedProcess[str]:
    if (
        os.name == "nt"
    ):  # Windows passes argv as UTF-16: a byte that is not UTF-8 (a lone surrogate) cannot reach a process
        for arg in argv:
            try:
                arg.encode("utf-8")
            except UnicodeEncodeError:
                pytest.skip(
                    "an argument that is not valid UTF-8 cannot be passed to a Windows process"
                )
    # bytes in and out: text mode would turn the test's "\n" into "\r\n" on Windows before the engine reads it
    child = subprocess.Popen(
        [*mem_command(entry), *argv],
        env=clock.child_env(resources.child_env(env)),
        cwd=cwd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=os.name
        != "nt",  # its own process group: `_kill_tree` ends the whole group
    )
    try:
        stdout, stderr = child.communicate(stdin.encode("utf-8"), timeout=TIMEOUT)
    except subprocess.TimeoutExpired:  # a hung engine fails the test instead of stalling the run
        _kill_tree(child)
        with contextlib.suppress(subprocess.TimeoutExpired):
            child.communicate(timeout=KILL_GRACE)  # the pipes close once the whole tree is gone
        raise
    done = subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr)

    def text(data: bytes) -> str:
        return data.decode("utf-8", errors="replace").replace("\r\n", "\n")

    shown = text(done.stderr)
    note_handovers(shown)
    return subprocess.CompletedProcess(done.args, done.returncode, text(done.stdout), shown)


def _kill_tree(child: subprocess.Popen[bytes]) -> None:
    """Ends `child` and everything it started: on Windows `mem.exe` waits for `mem-py.exe`, which runs Python, and
    killing the first leaves the others holding the pipes; elsewhere `mem` is replaced in place (`exec`)."""
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/T", "/F", "/PID", str(child.pid)],
            capture_output=True,
            timeout=KILL_GRACE,
            check=False,
        )
    else:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(child.pid, signal.SIGKILL)
    child.kill()


def _stdin() -> str:
    """What the test put on `sys.stdin` (a patched stream); never the terminal (`pytest -s`) or pytest's capture."""
    try:
        if sys.stdin.isatty():
            return ""
        return sys.stdin.read()
    except (OSError, ValueError):  # pytest's captured stdin refuses to be read
        return ""


def _is_argparse_exit(argv: list[str], done: subprocess.CompletedProcess[str]) -> bool:
    """argparse ends the process with `SystemExit` where `main` would return: a usage error (2, with a `usage:` line) and `--help` or `--version` (0). A process shows the same exit code, so this is read from the output."""
    if done.returncode == 2:
        return any(line.startswith("usage:") for line in done.stderr.splitlines())
    return done.returncode == 0 and any(a in {"-h", "--help", "--version"} for a in argv)


def mem_main(argv: list[str] | None = None) -> int:
    """Stands in for `memory_cli.mem.main`: the same call, in a process."""
    done = run(None, list(argv or []), dict(os.environ), None, _stdin())
    sys.stdout.write(done.stdout)
    sys.stderr.write(done.stderr)
    if _is_argparse_exit(argv or [], done):
        raise SystemExit(done.returncode)
    return done.returncode
