import os
import shutil
import sys
import tempfile
from pathlib import Path

import pytest
from _pytest.junitxml import xml_key  # ruff: ignore[import-private-name] - pytest's public stash key sits in a private module
from support.paths import ENGINE, FIXTURE, PACKAGE

# Resolved on purpose: `pythonpath = ..` in pytest.ini keeps a literal `tests/..`, and `core/resources.py` derives
# the package and plugin folders from its own `__file__`.
sys.path.insert(0, str(ENGINE))

from memory_cli.memories import parents
from support import clock, process_mode, shard
from support.isolation import drop_inherited_env

PRODUCT_PARENT_BUDGET = parents.PARENT_BUDGET_SECONDS  # before `roomy_parent_budget` replaces it

clock.pin_today()  # before any test module computes its TODAY at import

# `bin/mem` runs `uv run --script`: the slow tier needs a uv cache that no other session shares (two suites at
# once from two worktrees raced on the user's real one) and that survives the test HOME. The pytest controller
# creates one per session; xdist workers inherit its path through this variable.
UV_CACHE_VAR = "TEST_UV_CACHE_DIR"
_RUST_KEY = pytest.StashKey[str | None]()


# The safety net under every per-test fixture: a test that calls `monkeypatch.undo()` restores the environment the
# process had before the test, and that must never be the owner's real home, config, state or store.
_NET_KEY = pytest.StashKey[tuple[str, dict[str, str | None]]]()
_NET_SET = ("HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME")
_NET_DROP = (
    "MEM_STORE",
    "MEM_DATA",
    "MEM_PROJECT",
    "MEM_PROJECT_ID",
    "MEM_SANDBOX",
    "LOCALAPPDATA",
)  # the last is the Windows default folder


def _install_safety_net(config: pytest.Config) -> None:
    """Runs in the controller and in every xdist worker (each is its own process)."""
    root = tempfile.mkdtemp(prefix="mem-tests-home-")
    before = {name: os.environ.get(name) for name in (*_NET_SET, *_NET_DROP)}
    config.stash[_NET_KEY] = (root, before)
    real_home = before["USERPROFILE" if os.name == "nt" else "HOME"]
    if real_home:  # rustup and cargo look in the home folder: the wheel build (cargo, run by hatch_build.py) needs the real toolchain
        os.environ.setdefault("RUSTUP_HOME", os.path.join(real_home, ".rustup"))
        os.environ.setdefault("CARGO_HOME", os.path.join(real_home, ".cargo"))
    os.environ["HOME"] = root
    os.environ["USERPROFILE"] = root  # what `Path.home()` reads on Windows
    os.environ["XDG_CONFIG_HOME"] = f"{root}/.config"
    os.environ["XDG_STATE_HOME"] = f"{root}/.local/state"
    os.environ["XDG_DATA_HOME"] = f"{root}/.local/share"
    for name in _NET_DROP:
        os.environ.pop(name, None)


def _remove_safety_net(config: pytest.Config) -> None:
    if _NET_KEY not in config.stash:
        return
    root, before = config.stash[_NET_KEY]
    for name, value in before.items():
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value
    shutil.rmtree(root, ignore_errors=True)


def pytest_configure(config: pytest.Config) -> None:
    _install_safety_net(config)
    if not hasattr(config, "workerinput"):  # the controller, or a run without xdist
        config.stash[_CACHE_KEY] = tempfile.mkdtemp(prefix="mem-tests-uv-cache-")
        os.environ[UV_CACHE_VAR] = config.stash[_CACHE_KEY]
        config.stash[_RUST_KEY] = process_mode.prepare()  # MEM_IMPL=rust: build and lay out `mem`


def pytest_sessionstart(session: pytest.Session) -> None:
    """The junit report names the mode and the shard once (`scripts/port_coverage.py` reads them). The controller
    writes the report, so it alone sets them; the key is pytest's own, absent without `--junitxml`."""
    if hasattr(session.config, "workerinput"):
        return
    xml = session.config.stash.get(xml_key, None)
    if xml is not None:
        xml.add_global_property("mem_impl", process_mode.mode() or "")
        xml.add_global_property("shard", os.environ.get(shard.SHARD_VARIABLE, "1/1"))


@pytest.hookimpl(wrapper=True)
def pytest_runtest_setup(item: pytest.Item):
    process_mode.reset_starts()  # one counter per test: setup, call and teardown add to it
    return (yield)


@pytest.hookimpl(wrapper=True)
def pytest_runtest_teardown(item: pytest.Item, nextitem: pytest.Item | None):
    """Records how many Rust and Python processes this test started, once: the junit writer adds the properties of
    every phase report, so recording per phase would repeat each name. The sum covers every fixture that ran in
    setup (a module-scoped one counts for the first test that builds it), the call, and the teardown, which includes
    the module-scoped fixtures a test's teardown finalizes (the last test of the module). Only session-scoped
    teardown after the last test is lost. A failing setup still tears down, so it shows as a test that started."""
    try:
        return (yield)
    finally:
        rust, python = process_mode.starts()
        item.user_properties.extend([
            ("rust_starts", rust),
            ("python_starts", python),
            ("handover_kinds", ",".join(process_mode.handover_kinds())),
        ])


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    """`PYTEST_SHARD=k/N` (CI): keep only the test files assigned to shard k (`support/shard.py`)."""
    if not (spec := os.environ.get(shard.SHARD_VARIABLE)):
        return
    k, n = shard.parse(spec)

    def name(item: pytest.Item) -> str:
        return item.path.relative_to(config.rootpath).as_posix()

    shard_of = shard.assign({name(item) for item in items}, n)
    kept = [item for item in items if shard_of[name(item)] == k]
    config.hook.pytest_deselected(items=[item for item in items if shard_of[name(item)] != k])
    items[:] = kept


def pytest_unconfigure(config: pytest.Config) -> None:
    if rust_dir := config.stash.get(_RUST_KEY, None):
        shutil.rmtree(rust_dir, ignore_errors=True)
        os.environ.pop(process_mode.RUST_DIR_VAR, None)
    _remove_safety_net(config)
    if _CACHE_KEY in config.stash:
        shutil.rmtree(config.stash[_CACHE_KEY], ignore_errors=True)
        os.environ.pop(UV_CACHE_VAR, None)


_CACHE_KEY = pytest.StashKey[str]()


@pytest.fixture(scope="session")
def session_net(request: pytest.FixtureRequest) -> tuple[str, dict[str, str | None]]:
    """(the session's temporary home, the variables the process had before the session)."""
    return request.config.stash[_NET_KEY]


@pytest.fixture
def today_is(monkeypatch):
    """Move the in-process "today" to a given day for one test."""

    def move(day):
        monkeypatch.setattr(clock, "_day", day)

    return move


@pytest.fixture
def utc_zone():
    """Run in UTC: a golden date derived from a fixed timestamp reads the same on any host zone."""
    before = os.environ.get("TZ")
    clock.set_zone("UTC0")  # the offset form: the Windows C runtime does not know the name alone
    yield
    clock.set_zone(before)


@pytest.fixture
def hub_root(tmp_path: Path) -> Path:
    root = tmp_path / "hub"
    shutil.copytree(FIXTURE, root)
    shutil.copytree(PACKAGE / "templates", root / "templates")
    (root / "mem-store.yaml").write_text(
        "format: 1\n", encoding="utf-8"
    )  # the marker that makes a store writable
    return root


@pytest.fixture(autouse=True)
def lf_fixture_files(monkeypatch):
    """`Path.write_text` called from test code writes LF as is on every system: in text mode Windows writes CRLF,
    which the engine refuses in a note and a merge reads as a conflict. A test that wants CRLF writes bytes.
    A call from `memory_cli` keeps Python's own default: the engine states its newline itself, and a test must
    show it does (`tests/architecture/test_text_encoding.py`).
    `Path.read_text` from test code reads UTF-8, not the Windows code page (cp1252 fails on bytes it cannot map);
    engine reads state their encoding, which the same test enforces."""
    write_text = Path.write_text
    read_text = Path.read_text

    def write_lf(self, data, encoding=None, errors=None, newline=None):
        caller = sys._getframe(1).f_globals.get("__name__", "")
        if newline is None and not caller.startswith("memory_cli"):
            newline = "\n"
        return write_text(self, data, encoding, errors, newline)

    def read_utf8(self, encoding=None, errors=None, **kwargs):  # `newline` exists from Python 3.13
        caller = sys._getframe(1).f_globals.get("__name__", "")
        if encoding is None and not caller.startswith("memory_cli"):
            encoding = "utf-8"
        return read_text(self, encoding, errors, **kwargs)

    monkeypatch.setattr(Path, "write_text", write_lf)
    monkeypatch.setattr(Path, "read_text", read_utf8)


@pytest.fixture(autouse=True)
def roomy_parent_budget(monkeypatch):
    """The product's 0.25 s budget for loading all parents (a session-start limit) drops a parent whole on a loaded runner, and
    a test that reads parents then sees the global record instead. Tests that are about the budget set their own."""
    monkeypatch.setattr(parents, "PARENT_BUDGET_SECONDS", 30.0)


@pytest.fixture
def product_parent_budget(monkeypatch):
    """Put the product's own parent budget back, for the test about that value."""
    monkeypatch.setattr(parents, "PARENT_BUDGET_SECONDS", PRODUCT_PARENT_BUDGET)
    return PRODUCT_PARENT_BUDGET


@pytest.fixture(autouse=True)
def isolated_env(monkeypatch, tmp_path):
    drop_inherited_env(monkeypatch)
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "mem-data"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "mem-config"))
    monkeypatch.setenv(
        "XDG_DATA_HOME", str(tmp_path / "mem-share")
    )  # the default store never lands in the real home
    monkeypatch.delenv("MEM_STORE", raising=False)
    monkeypatch.setenv(
        "UV_CACHE_DIR", os.environ[UV_CACHE_VAR]
    )  # the session's cache, even where a test sets HOME
    # not the repository the tests run in: its own .memory/ would leak into every command that reads project memories
    monkeypatch.setenv("MEM_PROJECT", str(tmp_path / "mem-project"))
    monkeypatch.delenv("MEM_MEMORIES", raising=False)
    # a session sets MEM_* and the plugin options (user config) in its environment; the tests must not read them
    for name in [n for n in os.environ if n.startswith(("MEM_", "CLAUDE_PLUGIN_OPTION_"))]:
        if name not in {"MEM_DATA", "MEM_PROJECT"}:
            monkeypatch.delenv(name, raising=False)


@pytest.fixture(autouse=True)
def process_implementation(request, monkeypatch):
    """`MEM_IMPL=python-process` or `rust`: `mem.main` starts a process (`support/process_mode.py`), and a test
    marked `inprocess_only` is skipped."""
    if not process_mode.enabled():
        return
    if request.node.get_closest_marker(process_mode.MARKER):
        pytest.skip("needs the engine in this process (MEM_IMPL=python-process)")
    # by name: an import of `mem` here would link every test to the whole engine in `scripts/affected.py`
    monkeypatch.setattr("memory_cli.mem.main", process_mode.mem_main)
