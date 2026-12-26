"""A process-level world for the Python background drivers and their Rust ports: a store, a fake `claude`, the
environment, one run of a driver as a process (Python's entry or the Rust binary), and what is compared (exit code,
streams, the state folder with its run folders, status and log files, the store and the calls the fake recorded).
What belongs to one driver (its records, its state files, its arguments) stays with that driver's tests
(`settle_world.py`); a later pipeline extends this module only with what two drivers share.

No monkeypatch reaches a Rust process, so the two sides see the same real clock and differ only where a run writes the
time: the run folder's name (`<stamp>-<pid>`), the clock prefix of a log line, `started`, `finished` and `at` of the
status, `last_apply` of the settle state. `snapshot` masks exactly those and nothing else. Paths are rewritten to
`<STATE>` and `<ROOT>` because each world lives in its own folder (and a state folder is named after a hash of
the store path).

The Rust binary sits in a small install of its own (`mem`, the driver binaries and the `mem-py` launcher of this
environment; on Windows in the `Scripts` folder of a venv, where the binary looks for the interpreter), and every
Python start of that install is logged by a `sitecustomize` on `PYTHONPATH`. `python_drivers` tells whether a
driver itself ran in Python, and `native_drivers` whether the Rust binary was started: a test that claims a Rust run
asserts both, because a binary that handed the run to Python would make the parity vacuous."""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sysconfig
import time
import venv
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import memory_cli
from memory_cli.core import jobs, resources
from memory_cli.core.platform import locks
from parity.write_cli_world import place_launcher
from support import process_mode
from support.executables import WINDOWS
from support.isolation import child_basics

if TYPE_CHECKING:
    from collections.abc import Callable

    from support.fakes.claude import FakeClaude

HOOK = (
    "import json, os, sys\n"
    "log = os.environ.get('MEM_TEST_START_LOG')\n"
    "if log:\n"
    "    with open(log, 'a', encoding='utf-8') as f:\n"
    "        f.write(json.dumps(sys.orig_argv[1:]) + '\\n')\n"
)
TIMEOUT = 180
STAMP = re.compile(
    r"\d{8}-\d{6}-(?:[A-Za-z0-9_]{8}|\d+)"
)  # `<stamp>-<pid>`, or `tempfile.mkdtemp`'s `<stamp>-<8 random>`
TEMP = re.compile(r"\.[A-Za-z0-9_]{6,8}\.tmp")  # the random name of a temporary file
CLOCK = re.compile(r"(?m)^\d\d:\d\d:\d\d ")
TIMES = re.compile(r'"(started|finished|at|last_apply)": [0-9][0-9.e+-]*|"t": "[0-9TZ:-]+"')
LOCKED = "<held lock: unreadable>"
IMPLS = ("py", "rs")
LAUNCHER = "mem-py.exe" if WINDOWS else "mem-py"


class Outcome(NamedTuple):
    code: int
    out: str
    err: str


@dataclass
class Install:
    """The binaries of the Rust side and the folder whose `sitecustomize` logs every Python start."""

    bin: Path
    hook: Path
    python_log: Path | None = None

    def binary(self, entry: str) -> Path:
        return self.bin / (f"{entry}.exe" if WINDOWS else entry)


def install(folder: Path, entries: tuple[str, ...] = ("mem-settle",)) -> Install:
    """`mem`, the driver binaries named in `entries` and the launcher, laid out as an install has them."""
    found = process_mode._rust_binaries()
    launcher = Path(sysconfig.get_path("scripts")) / LAUNCHER
    if not launcher.is_file():
        raise RuntimeError(f"the launcher {launcher} is not installed in this environment")
    bin_dir = scripts_folder(folder)
    bin_dir.mkdir(parents=True, exist_ok=True)
    for name in ("mem", *entries):
        shutil.copy2(found[name], bin_dir / found[name].name)
    place_launcher(bin_dir, launcher)
    hook = folder / "hook"
    hook.mkdir()
    (hook / "sitecustomize.py").write_text(HOOK, encoding="utf-8", newline="\n")
    return Install(bin_dir, hook)


def scripts_folder(folder: Path) -> Path:
    """Where the binaries go. Windows: the `Scripts` folder of a venv whose only `.pth` is plain (the outer
    environment's packages and the engine's source), the shape in which the binary reads the interpreter and the
    package off the launcher (`rust/mem/src/installation.rs`: `venv_python`, `pth_entries`)."""
    if not WINDOWS:
        return folder / "bin"
    root = folder / "venv"
    venv.EnvBuilder(with_pip=False, symlinks=False).create(root)
    where = {"base": str(root), "platbase": str(root)}
    site = Path(sysconfig.get_path("purelib", scheme="venv", vars=where))
    outer = {sysconfig.get_path("purelib"), sysconfig.get_path("platlib")}
    engine = Path(memory_cli.__file__).resolve().parents[1]
    (site / "_driver_world.pth").write_text(
        "\n".join([*sorted(outer), str(engine)]) + "\n", encoding="utf-8"
    )
    return root / "Scripts"


@dataclass
class World:
    """One side (`impl`: `py`, `rs`, or `mode`, which follows the harness's routing) of a store and a driver."""

    root: Path
    impl: str
    entry: str
    tools: Install | None
    store: Path
    state: Path
    fake: FakeClaude
    env: dict[str, str]
    commands: list[list[str]] = field(default_factory=list)

    @property
    def starts(self) -> list[list[str]]:
        """The Python starts of this world (the engine's and the fake `claude`'s), one argv each."""
        log = self.root / "starts.log"
        if not log.exists():
            return []
        return [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]

    @property
    def python_drivers(self) -> list[list[str]]:
        """The Python starts of the driver itself (a `mem` child may run in Python: that is no driver)."""
        return [start for start in self.starts if self.entry in start]

    @property
    def native_drivers(self) -> list[list[str]]:
        """The runs this world started with the Rust binary of its install."""
        if self.tools is None:
            return []
        binary = str(self.tools.binary(self.entry))
        return [command for command in self.commands if command[0] == binary]

    @property
    def deferred_to_python(self) -> bool:
        """The driver itself was started in Python."""
        return bool(self.python_drivers)

    @property
    def command(self) -> list[str]:
        if self.impl == "mode":
            return process_mode.mem_command(self.entry)
        if self.impl == "py" or self.tools is None:
            return resources.mem_command(self.entry)
        return [str(self.tools.binary(self.entry))]

    def run(self, *args: str, env: dict[str, str] | None = None) -> Outcome:
        extra = {"MEM_IMPL": "python"} if self.impl == "py" else {}
        command = [*self.command, *args]
        self.commands.append(command)
        done = subprocess.run(
            command,
            env={**self.env, **extra, **(env or {})},
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
            timeout=TIMEOUT,
            cwd=self.root,
        )
        return Outcome(done.returncode, done.stdout, done.stderr)


def ran_natively(world: World) -> bool:
    """The world started the Rust binary of its install and no Python driver: what a flip must prove. An empty log
    of Python starts proves nothing when the hook did not load, so a native run also needs at least one logged start
    (a session of the fake `claude`, which is a Python start, or a `mem` child): without one the answer is an
    error, not a yes."""
    if not world.native_drivers or world.python_drivers:
        return False
    if not world.starts:
        raise AssertionError(
            "the log of Python starts is empty: the hook is not installed in this world, or the run started no "
            "Python (a run with a session starts the fake `claude`), so a hand-over to Python would not show"
        )
    return True


def environment(root: Path, tools: Install | None, fake: FakeClaude) -> dict[str, str]:
    """The whole environment of a driver run: nothing of the caller's, a home and a data folder in `root`, the fake
    `claude` and, with `tools`, the log of every Python start."""
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(root / "home"),
        "MEM_DATA": str(root / "data"),
        "XDG_CONFIG_HOME": str(root / "cfg"),
        "TZ": "UTC",
        # Rust writes UTF-8; without it Python writes the ANSI code page on Windows. Read both as UTF-8.
        "PYTHONUTF8": "1",
        "FAKE_CLAUDE_PLAN": str(fake.plan_file),
        "FAKE_CLAUDE_COUNT": str(fake.count_file),
        "FAKE_CLAUDE_LOG": str(fake.log_file),
    }
    if tools is not None:
        env |= {"PYTHONPATH": str(tools.hook), "MEM_TEST_START_LOG": str(root / "starts.log")}
    return env


def own_temp(root: Path) -> dict[str, str]:
    """A temporary folder inside the world. Without one Windows Python and Rust fall back to different folders."""
    temp = root / "tmp"
    temp.mkdir(exist_ok=True)
    return dict.fromkeys(("TMPDIR", "TEMP", "TMP"), str(temp))


def spellings(path: str) -> list[str]:
    """The ways a path shows up in text: as is, with forward slashes (Windows) and as a JSON string holds it (every
    backslash doubled), longest first so that a longer spelling is never cut by a shorter one."""
    escaped = (json.dumps(path)[1:-1], json.dumps(path, ensure_ascii=False)[1:-1])
    return sorted({path, path.replace("\\", "/"), *escaped}, key=len, reverse=True)


def rule_spelling(path: str) -> str | None:
    """A Windows drive path as a permission rule names it (`Read(//c/Users/...)`), None for any other path."""
    if not re.match(r"[A-Za-z]:[\\/]", path):
        return None
    return "//" + path[0].lower() + path[2:].replace("\\", "/")


def mask_paths(text: str, state: str, root: str) -> str:
    """`text` with the state folder as `<STATE>` and the world's folder as `<ROOT>`, in every spelling. The
    spelling of a permission rule keeps its own label: a rule that names `C:/...` does not work, so it must differ."""
    pairs = [
        (spelled, label)
        for label, path in (("<STATE>", state), ("<ROOT>", root))
        for spelled in spellings(path)
    ]
    pairs += [
        (rule, f"//drive/{label}")
        for label, path in (("<STATE>", state), ("<ROOT>", root))
        if (rule := rule_spelling(path))
    ]
    for spelled, label in sorted(pairs, key=lambda pair: len(pair[0]), reverse=True):
        text = text.replace(spelled, label)
    return text


# the binary looks for `claude` in more places than each Python driver says: Python's lists read as the binary's
CLAUDE_PLACES = "--claude, MEM_CLAUDE, CLAUDE_CODE_EXECPATH or PATH"
PYTHON_CLAUDE_PLACES = (
    "--claude, CLAUDE_CODE_EXECPATH or PATH",
    "use --claude, or CLAUDE_CODE_EXECPATH",
)


def mask_string(world: World, text: str) -> str:
    """One value: the paths, the run folder's stamp, the random name of a temporary file and the list of places a
    missing `claude` was looked for."""
    for listed in PYTHON_CLAUDE_PLACES:
        text = text.replace(listed, CLAUDE_PLACES)
    text = mask_paths(text, str(world.state), str(world.root))
    return TEMP.sub(".<rand>.tmp", STAMP.sub("<RUN>", text))


def mask_value(world: World, value):
    """A decoded JSON value with every string, and every key, masked: the text of its dump would hold each path
    with its backslashes doubled."""
    if isinstance(value, str):
        return mask_string(world, value)
    if isinstance(value, list):
        return [mask_value(world, each) for each in value]
    if isinstance(value, dict):
        return {mask_string(world, key): mask_value(world, each) for key, each in value.items()}
    return value


def norm(world: World, text: str) -> str:
    return CLOCK.sub("<T> ", mask_string(world, text))


def masked(world: World, data: bytes) -> str:
    shown = norm(world, data.decode("latin-1"))
    return TIMES.sub(lambda m: f'"{m.group(1) or "t"}": <t>', shown)


def ends_with(path: str, *names: str) -> bool:
    """The path's last components are `names`, whichever separator it uses."""
    parts = [part for part in re.split(r"[\\/]+", path) if part]
    return parts[-len(names) :] == list(names)


def tree(world: World, folder: Path) -> dict[str, tuple | list[tuple]]:
    """Every entry under `folder`: kind, POSIX permission bits and masked content, by masked relative path. Entries
    that mask to one name (the run folders `<stamp>-<pid>` all read `<RUN>`) keep all their contents, in a list sorted
    by what they hold, not by the stamp or the pid."""
    found: dict[str, list[tuple]] = {}
    if folder.exists():
        for path in [folder, *sorted(folder.rglob("*"))]:
            name = STAMP.sub("<RUN>", path.relative_to(folder).as_posix())
            found.setdefault(name, []).append(entry(world, path))
    return {
        name: entries[0] if len(entries) == 1 else sorted(entries, key=repr)
        for name, entries in found.items()
    }


def mode_of(path: Path) -> int | None:
    """The POSIX permission bits of `path` (none on Windows). Of a run's settings and log only the owner's: the Rust
    drivers write them for the owner alone (asserted in `driver/run.rs`), Python leaves the rest to the umask."""
    if WINDOWS:
        return None
    mode = stat.S_IMODE(path.lstat().st_mode)
    return mode & 0o700 if path.name in {"settings.json", "log.txt"} else mode


def entry(world: World, path: Path) -> tuple[str, int | None, str | None]:
    """Kind, POSIX permission bits (none on Windows) and masked content of one path."""
    mode = mode_of(path)
    if path.is_symlink():
        return ("link", None, norm(world, os.readlink(path)))
    if path.is_dir():
        return ("dir", mode, None)
    try:
        return ("file", mode, masked(world, path.read_bytes()))
    except PermissionError:
        # a held lock file: Windows locks mandatorily, so even its reader is refused
        if WINDOWS and path.suffix == ".lock":
            return ("file", mode, LOCKED)
        raise


def calls(world: World) -> list[dict]:
    """What the fake `claude` recorded, with the world's paths and the run folder's name masked."""
    found = []
    for call in world.fake.calls:
        call["env"].pop("MEM_IMPL", None)
        found.append(mask_value(world, call))
    return found


def snapshot(world: World, outcome: Outcome | None = None) -> dict:
    """The outcome of a call, the state folder (every run folder), the store and the fake's calls."""
    shown = None
    if outcome is not None:
        shown = (outcome.code, norm(world, outcome.out), norm(world, outcome.err))
    return {
        "outcome": shown,
        "state": tree(world, world.state),
        "store": tree(world, world.store),
        "calls": calls(world),
    }


BOUND = 30.0  # every wait in an interrupt case is bounded: a driver that fails to react must not hang the suite


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def wait_for(condition: Callable[[], object], what: str) -> None:
    end = time.monotonic() + BOUND
    while not condition():
        assert time.monotonic() < end, f"timed out waiting for {what}"
        time.sleep(0.05)


def assert_lock_comes_free(folder: Path) -> None:
    """The run lock of `folder` can be taken once a killed tree has gone: `taskkill /T /F` returns before Windows has
    ended the grandchildren, so it is asked for until `BOUND`."""
    taken: list[int] = []

    def take() -> bool:
        lock = jobs.take_run_lock(folder)
        if lock is not None:
            taken.append(lock)
        return bool(taken)

    wait_for(take, "the killed tree to free the run lock")
    locks.release(taken[0])


class Signalled(NamedTuple):
    code: int
    session_gone: bool


def kill_tree_midway(world: World, args: tuple[str, ...], session_pid: Callable[[], int]) -> None:
    """Runs `args` in `world`'s version and, once a session is running, kills the driver with its whole tree (what a
    hook's cleanup does, `taskkill /T /F` on Windows)."""
    driver = subprocess.Popen(
        [*world.command, *args],
        env={**world.env, **({"MEM_IMPL": "python"} if world.impl == "py" else {})},
        cwd=world.root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=not WINDOWS,
    )
    session = 0
    try:
        wait_for(session_pid, "the session to start")
        session = session_pid()
    finally:
        process_mode._kill_tree(driver)  # pyright: ignore[reportPrivateUsage]
        driver.wait(timeout=BOUND)
    if (
        not WINDOWS and session and alive(session)
    ):  # a session in a group of its own outlives the driver
        os.kill(session, signal.SIGKILL)


def signal_run(
    world: World, args: tuple[str, ...], sig: int, session_pid: Callable[[], int]
) -> tuple[Signalled, Callable[[], str]]:
    """Starts the driver with `args`, signals it with `sig` once the session it started is up (`session_pid` returns
    its pid, 0 before), waits for it to end and reports its exit code and whether the session is gone. The second
    value ends what is left (the session and the driver, by pid) and returns what the driver wrote on standard error: the
    caller reads the state first, then calls it."""
    env = {**world.env, **({"MEM_IMPL": "python"} if world.impl == "py" else {})}
    driver = subprocess.Popen(
        [*world.command, *args],
        env=env,
        cwd=world.root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    session = 0

    def cleanup() -> str:
        for pid in (session, driver.pid):
            if pid and alive(pid):
                os.kill(pid, signal.SIGKILL)
        return driver.communicate(timeout=BOUND)[1].decode("utf-8", "replace")

    try:
        wait_for(session_pid, "the session to start")
        session = session_pid()
        driver.send_signal(sig)
        code = driver.wait(timeout=BOUND)
    except BaseException:
        cleanup()
        raise
    return Signalled(code, not alive(session)), cleanup
