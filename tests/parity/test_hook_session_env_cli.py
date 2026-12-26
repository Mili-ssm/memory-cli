"""Differential test of the native `mem hook session-env` against the Python launcher (Task 11a2 of the Rust port plan).

The handler appends exports to `CLAUDE_ENV_FILE` and keeps the config files `store` and `memories` (and their `.hook`
records) in step with the plugin options. Each case builds one deterministic machine afresh for each side and compares
exit code, stdout, stderr, `CLAUDE_ENV_FILE` and every file and folder the run left behind (bytes and mode).

A binary with no `mem-py` beside it (`lone`) runs every case: all are native, the `mem init` and `mem settle log`
children included (the lone binary starts itself). Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import MEM_NAME, place_launcher

if TYPE_CHECKING:
    from collections.abc import Mapping

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(os.name == "nt", reason="a POSIX shell or raw-byte environment")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
DIR = object()  # a folder in `machine`
Files = dict[str, "bytes | object"]
State = dict[str, tuple[int, bytes]]
Result = tuple[int, bytes, str, State]

STORE = "home/data/agent-memory/store/mem-store.yaml"
CONFIG = "home/config/agent-memory"
ENV_FILE = {"CLAUDE_ENV_FILE": "<root>/session.env"}
READY: Files = {STORE: b"marker\n"}
OPTION_STORE = "CLAUDE_PLUGIN_OPTION_STORE"
OPTION_MEMORIES = "CLAUDE_PLUGIN_OPTION_MEMORIES"
LIMIT = 1 << 20


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """The binary with its `mem-py` beside it, as an install has it, and the lone one without."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / MEM_NAME)
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, lone_dir / MEM_NAME)
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / MEM_NAME)],
        "lone": [str(lone_dir / MEM_NAME)],
    }


def machine(root: Path, files: Files) -> None:
    """The deterministic machine: `home/` and the files given relative to `root` (`DIR`, bytes, or `None` to remove)."""
    if root.exists():
        shutil.rmtree(root)
    (root / "home").mkdir(parents=True)
    (root / "bin").mkdir()
    for name, content in {**READY, **files}.items():
        path = root / name
        if content is None:
            path.unlink(missing_ok=True)
        elif content is DIR:
            path.mkdir(parents=True, exist_ok=True)
        else:
            assert isinstance(content, bytes)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)


def environment(root: Path, extra: Mapping[str, str | None]) -> dict[str, str]:
    foreign = ("MEM_", "CLAUDE", "CODEX", "PLUGIN_", "EVAL_", "XDG_", "HOME", "LOCALAPPDATA")
    env = {k: v for k, v in os.environ.items() if not k.startswith(foreign)}
    home = root / "home"
    env |= {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_DATA_HOME": str(home / "data"),
        "PATH": str(root / "nobin"),  # no `claude` unless a case puts one on it
        "MEM_USAGE_LOG": "0",
        "PYTHONUTF8": "1",
    }
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value.replace("<root>", str(root))
    return env


def snapshot(root: Path) -> State:
    """Every file (mode and bytes) and folder (mode, no bytes) under `root`, the paths relative to it."""
    state: State = {}
    for path in sorted(root.rglob("*")):
        info = path.lstat()
        key = path.relative_to(root).as_posix()
        is_file = stat.S_ISREG(info.st_mode)
        state[key + ("" if is_file else "/")] = (
            stat.S_IMODE(info.st_mode),
            path.read_bytes() if is_file else b"",
        )
    return state


def blanked(root: Path) -> State:
    """`snapshot` with the machine's own path blanked out of the contents."""
    plain = str(root).encode()
    forms = (
        plain.replace(b"\\", b"\\\\"),
        plain,
    )  # bash-quoted (a Windows `\` doubled), then as it is

    def blank(data: bytes) -> bytes:
        for form in forms:
            data = data.replace(form, b"<root>")
        return data

    return {k: (mode, blank(data)) for k, (mode, data) in snapshot(root).items()}


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    args: list[str],
    *,
    files: Files | None = None,
    env: Mapping[str, str | None] | None = None,
    stdin: bytes | None = None,
    gone_cwd: bool = False,
) -> Result:
    """One run of `mem hook session-env ARGS` on a fresh machine; `root` is blanked out of what it printed."""
    machine(root, files or {})
    full = [*command, "hook", "session-env", *args]
    if gone_cwd:  # a current folder that has been removed
        script = '/bin/mkdir "$0/home/gone" && cd "$0/home/gone" && /bin/rmdir ../gone && exec "$@"'
        full = ["/bin/sh", "-c", script, str(root), *full]
    done = subprocess.run(
        full,
        env=environment(root, env or {}),
        cwd=root / "home",
        input=stdin,
        stdin=None if stdin is not None else subprocess.DEVNULL,
        capture_output=True,
        timeout=60,
        check=False,
    )
    err = done.stderr.replace(str(root).encode(), b"<root>").decode("utf-8", "replace")
    return done.returncode, done.stdout, err, blanked(root)


def native(commands, tmp_path: Path, args=(), **kw) -> Result:
    """Python and the lone binary agree on everything: the binary ran the call by itself."""
    python = side(commands["python"], tmp_path / "python", list(args), **kw)
    lone = side(commands["lone"], tmp_path / "lone", list(args), **kw)
    assert lone == python
    assert python[:3] == (0, b"", "")
    return python


def env_file(result: Result) -> bytes:
    return result[3].get("session.env", (0, b""))[1]


def written(result: Result, name: str) -> bytes | None:
    entry = result[3].get(f"{CONFIG}/{name}")
    return None if entry is None else entry[1]


# --- the exports -------------------------------------------------------------------------------------------------

CASES: dict[str, tuple[dict[str, str | None], Files]] = {
    "nothing-set": ({}, {}),
    "config-store-named-before-any-default": ({}, {STORE: None, f"{CONFIG}/store": b"/c\n"}),
    "default-store-spelled-differently": ({"XDG_DATA_HOME": "<root>/home//data"}, {}),
    "default-store-dot-component": ({"XDG_DATA_HOME": "<root>/home/./data"}, {}),
    "default-store-exported": ({}, {}),
    "default-store-xdg-trailing-slash": ({"XDG_DATA_HOME": "<root>/home/data/"}, {}),
    "store-option": ({OPTION_STORE: "<root>/my store"}, {}),
    "memories-option": ({OPTION_MEMORIES: "<root>/mem"}, {}),
    "both-options": ({OPTION_STORE: "/s", OPTION_MEMORIES: "/m"}, {}),
    "store-quoting": ({OPTION_STORE: 'it\'s $HOME "q" `x` !~#&;(){}|<>*?[]\\'}, {}),
    "store-tilde-hash": ({OPTION_STORE: "~/x#y"}, {}),
    "store-tilde-after-colon": ({OPTION_STORE: "a:~b=~c#d"}, {}),
    "store-hash-first": ({OPTION_STORE: "#x"}, {}),
    "store-unicode": ({OPTION_STORE: "/café/☃ \U0001f600"}, {}),
    "store-newline-tab-escape": ({OPTION_STORE: "a\nb\tc\x1b\x07\x08\x0b\x0c\rz\x7f\x01"}, {}),
    "store-quote-in-control-string": ({OPTION_STORE: "a'b\\c\n"}, {}),
    "store-trailing-newline": ({OPTION_STORE: "/s\n"}, {}),
    "store-empty-memories-set": ({OPTION_STORE: "", OPTION_MEMORIES: "/m"}, {}),
    "memories-quoting": ({OPTION_MEMORIES: "/m x/é"}, {}),
    "memories-unicode-line-separator": ({OPTION_MEMORIES: "/m\u2028x"}, {}),
    "config-store-named": ({}, {f"{CONFIG}/store": b"/from config\n"}),
    "config-store-stripped": ({}, {f"{CONFIG}/store": b"  /cfg \t\nsecond\n"}),
    "config-store-crlf": ({}, {f"{CONFIG}/store": b"/cfg\r\n"}),
    "config-store-blank-first-line": ({}, {f"{CONFIG}/store": b"\n/later\n"}),
    "config-store-whitespace-only": ({}, {f"{CONFIG}/store": b"   \n"}),
    "config-store-empty": ({}, {f"{CONFIG}/store": b""}),
    "config-store-not-utf8": ({}, {f"{CONFIG}/store": b"/bad\xff\n"}),
    "config-store-is-a-folder": ({}, {f"{CONFIG}/store/x": b""}),
    "config-store-option-wins": (
        {OPTION_STORE: "/opt"},
        {f"{CONFIG}/store": b"/cfg\n"},
    ),
    "config-store-ours-is-removed-then-default": (
        {},
        {f"{CONFIG}/store": b"/mine\n", f"{CONFIG}/store.hook": b"/mine\n"},
    ),
    "config-store-hand-written-kept": (
        {},
        {f"{CONFIG}/store": b"/mine\n", f"{CONFIG}/store.hook": b"/other\n"},
    ),
    "config-store-without-record-kept": ({}, {f"{CONFIG}/store": b"/mine\n"}),
    "record-without-config-is-removed": ({}, {f"{CONFIG}/store.hook": b"/x\n"}),
    "both-records-removed": (
        {},
        {
            f"{CONFIG}/store": b"/a\n",
            f"{CONFIG}/store.hook": b"/a\n",
            f"{CONFIG}/memories": b"/b\n",
            f"{CONFIG}/memories.hook": b"/b\n",
        },
    ),
    "memories-cleared-hand-written-kept": (
        {},
        {f"{CONFIG}/memories": b"/b\n", f"{CONFIG}/memories.hook": b"/old\n"},
    ),
    "set-overwrites-ours": (
        {OPTION_STORE: "/new"},
        {f"{CONFIG}/store": b"/old\n", f"{CONFIG}/store.hook": b"/old\n"},
    ),
    "set-keeps-hand-written": (
        {OPTION_STORE: "/new"},
        {f"{CONFIG}/store": b"/old\n", f"{CONFIG}/store.hook": b"/other\n"},
    ),
    "set-keeps-file-without-record": ({OPTION_STORE: "/new"}, {f"{CONFIG}/store": b"/old\n"}),
    "set-record-only": ({OPTION_STORE: "/new"}, {f"{CONFIG}/store.hook": b"/old\n"}),
    "set-same-value": (
        {OPTION_MEMORIES: "/m"},
        {f"{CONFIG}/memories": b"/m\n", f"{CONFIG}/memories.hook": b"/m\n"},
    ),
    "set-file-too-large-is-not-ours": (
        {OPTION_STORE: "/new"},
        {f"{CONFIG}/store": b"x" * (LIMIT + 1), f"{CONFIG}/store.hook": b"x" * (LIMIT + 1)},
    ),
    "set-file-at-the-limit-is-ours": (
        {OPTION_STORE: "/new"},
        {f"{CONFIG}/store": b"x" * LIMIT, f"{CONFIG}/store.hook": b"x" * LIMIT},
    ),
    "cleared-file-too-large-kept": (
        {},
        {f"{CONFIG}/memories": b"x" * (LIMIT + 1), f"{CONFIG}/memories.hook": b"x" * (LIMIT + 1)},
    ),
    "set-file-is-a-folder": ({OPTION_STORE: "/new"}, {f"{CONFIG}/store/x": b""}),
    "set-record-is-a-folder": (
        {OPTION_STORE: "/new"},
        {f"{CONFIG}/store": b"/old\n", f"{CONFIG}/store.hook/x": b""},
    ),
    "cleared-record-is-a-folder": (
        {},
        {f"{CONFIG}/memories": b"/b\n", f"{CONFIG}/memories.hook/x": b""},
    ),
    "config-folder-is-a-file": ({OPTION_STORE: "/new"}, {"home/config/agent-memory": b"file"}),
    "config-home-is-a-file": ({OPTION_STORE: "/new"}, {"home/config": b"file"}),
    "no-xdg-config-uses-home": (
        {OPTION_STORE: "/new", "XDG_CONFIG_HOME": None},
        {},
    ),
    "empty-xdg-config-uses-home": (
        {OPTION_STORE: "/new", "XDG_CONFIG_HOME": ""},
        {},
    ),
    "no-home-at-all": (
        {
            OPTION_STORE: "/new",
            OPTION_MEMORIES: "/m",
            "HOME": None,
            "XDG_CONFIG_HOME": None,
            "XDG_DATA_HOME": None,
        },
        {},
    ),
    "no-data-folder-no-default-store": ({"HOME": None, "XDG_DATA_HOME": None}, {}),
    "runner": ({"CLAUDE_PLUGIN_OPTION_RUNNER": "claude -p"}, {}),
    "runner-empty": ({"CLAUDE_PLUGIN_OPTION_RUNNER": ""}, {}),
    "depth-memory": ({"CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH": "memory"}, {}),
    "depth-contrast": ({"CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH": "contrast"}, {}),
    "depth-deep": ({"CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH": "deep"}, {}),
    "depth-other": ({"CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH": "Deep"}, {}),
    "layout-grouped": ({"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "grouped"}, {}),
    "layout-digest": ({"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "digest"}, {}),
    "layout-flat": ({"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "flat"}, {}),
    "claude-execpath": ({"CLAUDE_CODE_EXECPATH": "/opt/claude code/claude"}, {}),
    "claude-execpath-empty": ({"CLAUDE_CODE_EXECPATH": ""}, {}),
    "claude-on-path": ({"PATH": "<root>/bin"}, {"bin/claude": b"#!/bin/sh\n"}),
    "claude-on-path-not-executable": ({"PATH": "<root>/bin"}, {"bin/claude": b"x"}),
    "everything": (
        {
            OPTION_STORE: "<root>/s",
            OPTION_MEMORIES: "<root>/m",
            "CLAUDE_PLUGIN_OPTION_RUNNER": "r",
            "CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH": "deep",
            "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "digest",
            "CLAUDE_CODE_EXECPATH": "/c",
            "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "false",
        },
        {},
    ),
    "auto-settle-not-exactly-true": ({"CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "True"}, {}),
    "sandbox": ({"MEM_SANDBOX": "1", OPTION_STORE: "<root>/s"}, {}),
}


@pytest.mark.parametrize("case", CASES, ids=list(CASES))
def test_session_env_is_native_and_byte_equal(case, commands, tmp_path):
    env, files = CASES[case]
    result = native(commands, tmp_path, env={**ENV_FILE, **env}, files=files)
    if case == "store-quoting":
        assert env_file(result) == (
            rb"export MEM_STORE=it\'s\ \$HOME\ \"q\"\ \`x\`\ \!~#\&\;\(\)\{\}\|\<\>\*\?\[\]\\"
            b"\n"
        )
    if case == "everything":
        assert [line.split(b"=")[0] for line in env_file(result).splitlines()] == [
            b"export MEM_STORE",
            b"export MEM_MEMORIES",
            b"export MEM_RUNNER_OPTION",
            b"export MEM_CLAUDE",
            b"export MEM_RESEARCH_DEPTH",
            b"export MEM_RULES_LAYOUT",
        ]
    if case == "default-store-exported":
        assert env_file(result).startswith(b"export MEM_STORE=")
        assert re.search(rb"agent-memory[/\\]+store", env_file(result))
    if case == "set-overwrites-ours":
        assert written(result, "store") == written(result, "store.hook") == b"/new\n"


def test_the_config_files_follow_the_options_over_two_starts(commands, tmp_path):
    """The two runs each side makes in one machine: set writes, a second start with the option cleared removes."""
    results = {}
    for name in ("python", "lone"):
        root = tmp_path / name
        first = side(commands[name], root, [], env={**ENV_FILE, OPTION_STORE: "/kept"})
        second = subprocess.run(
            [*commands[name], "hook", "session-env"],
            env=environment(root, ENV_FILE),
            cwd=root / "home",
            capture_output=True,
            timeout=60,
            check=False,
        )
        results[name] = (first[:3], second.returncode, second.stdout, second.stderr, blanked(root))
    assert results["lone"] == results["python"]
    state = results["lone"][4]
    assert f"{CONFIG}/store" not in state
    assert f"{CONFIG}/store.hook" not in state


def test_session_env_appends_to_an_existing_env_file(commands, tmp_path):
    result = native(
        commands,
        tmp_path,
        env={**ENV_FILE, OPTION_STORE: "/s"},
        files={"session.env": b"export OLD=1\n"},
    )
    assert env_file(result) == b"export OLD=1\nexport MEM_STORE=/s\n"


@pytest.mark.parametrize(
    ("env", "files"),
    [
        ({}, {}),
        ({"CLAUDE_ENV_FILE": ""}, {}),
        ({"CLAUDE_ENV_FILE": "<root>/missing-folder/session.env"}, {}),
        ({"CLAUDE_ENV_FILE": "<root>/folder"}, {"folder/x": b""}),
        ({"CLAUDE_ENV_FILE": "relative.env"}, {}),
        ({"CLAUDE_ENV_FILE": "<root>/link.env"}, {"target.env": b"kept\n"}),
    ],
    ids=["unset", "empty", "no-folder", "is-a-folder", "relative-to-cwd", "symlink"],
)
def test_the_env_file_path_forms(env, files, commands, tmp_path):
    def build(root: Path) -> None:
        if env.get("CLAUDE_ENV_FILE", "").endswith("link.env"):
            (root / "link.env").symlink_to(root / "target.env")

    results = []
    for name in ("python", "lone"):
        root = tmp_path / name
        machine(root, files)
        build(root)
        done = subprocess.run(
            [*commands[name], "hook", "session-env"],
            env=environment(root, {**env, OPTION_STORE: "/s"}),
            cwd=root / "home",
            capture_output=True,
            timeout=60,
            check=False,
        )
        results.append((done.returncode, done.stdout, done.stderr, blanked(root)))
    assert results[0] == results[1]
    assert results[0][:3] == (0, b"", b"")


@pytest.mark.parametrize(
    "args",
    [["--host", "codex"], ["--host=claude"], ["extra", "words"]],
    ids=["host", "host-joined", "extra-arguments"],
)
def test_the_host_and_extra_arguments_change_nothing(args, commands, tmp_path):
    native(commands, tmp_path, args, env={**ENV_FILE, OPTION_STORE: "/s"})


@pytest.mark.parametrize("value", ["2", "1", " 2", "+2", "02", "0_2", ""])
def test_a_protocol_python_serves_runs_native(value, commands, tmp_path):
    native(commands, tmp_path, env={**ENV_FILE, "MEM_REQUIRE_PROTOCOL": value, OPTION_STORE: "/s"})


def test_a_protocol_python_refuses_is_refused_natively(commands, tmp_path):
    env = {**ENV_FILE, "MEM_REQUIRE_PROTOCOL": "3", OPTION_STORE: "/s"}
    python = side(commands["python"], tmp_path / "python", [], env=env)
    assert python[0] == 78
    assert side(commands["lone"], tmp_path / "lone", [], env=env) == python
    assert "session.env" not in python[3]


def test_standard_input_is_never_read(commands, tmp_path):
    """A host that leaves the pipe open costs the hook nothing: the handler does not wait on it."""
    for name in ("python", "lone"):
        root = tmp_path / name
        machine(root, {})
        child = subprocess.Popen(
            [*commands[name], "hook", "session-env"],
            env=environment(root, {**ENV_FILE, OPTION_STORE: "/s"}),
            cwd=root / "home",
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            assert child.wait(timeout=1.5) == 0  # the deadline of a stdin read is 2 s
        finally:
            child.kill()
            child.communicate()
        assert (root / "session.env").read_bytes() == b"export MEM_STORE=/s\n"


# --- the children ------------------------------------------------------------------------------------------------

INIT = {
    "no-folder": {STORE: None},
    "folder-but-no-marker": {STORE: None, "home/data/agent-memory/store/x": b"1"},
}


@pytest.mark.parametrize("case", INIT, ids=list(INIT))
def test_a_missing_default_store_is_made_by_mem_init(case, commands, tmp_path):
    results = {
        name: side(commands[name], tmp_path / name, [], files=INIT[case], env=ENV_FILE)
        for name in ("python", "lone")
    }
    python, lone = results["python"], results["lone"]
    assert lone[:3] == python[:3] == (0, b"", "")
    assert env_file(lone) == env_file(python)
    assert (STORE in lone[3]) == (STORE in python[3])
    if case == "no-folder":
        assert STORE in lone[3]
        assert env_file(lone).startswith(b"export MEM_STORE=")


@pytest.mark.parametrize("option", [{}, {OPTION_STORE: "/s"}], ids=["default-store", "option"])
def test_auto_settle_exports_and_runs_the_settle_log(option, commands, tmp_path):
    env = {**ENV_FILE, "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE": "true", **option}
    python = side(commands["python"], tmp_path / "python", [], env=env)
    lone = side(commands["lone"], tmp_path / "lone", [], env=env)
    assert lone[:3] == python[:3] == (0, b"", "")
    assert env_file(lone) == env_file(python)
    assert b"export MEM_SETTLE_AUTO=1\nexport MEM_SETTLE_MINUTES=30\n" in env_file(lone)
    settled = [sorted(k for k in result[3] if "settle" in k) for result in (lone, python)]
    assert settled[0] == settled[1]


@POSIX
def test_an_option_that_is_not_text_is_ignored_with_a_line(commands, tmp_path):
    files: Files = {f"{CONFIG}/store": b"/mine\n", f"{CONFIG}/store.hook": b"/mine\n"}
    env = {**ENV_FILE, OPTION_STORE: "/h\udcff"}
    code, out, err, after = side(commands["lone"], tmp_path / "lone", [], files=files, env=env)
    assert (code, out) == (0, b"")
    assert OPTION_STORE in err
    assert after[f"{CONFIG}/store"][1] == b"/mine\n"  # not taken for a cleared option


@POSIX
def test_a_gone_current_folder_is_a_hook_line_on_stderr_and_nothing_else(commands, tmp_path):
    env = {**ENV_FILE, OPTION_STORE: "/s"}
    python = side(commands["python"], tmp_path / "python", [], env=env, gone_cwd=True)
    lone = side(commands["lone"], tmp_path / "lone", [], env=env, gone_cwd=True)
    assert lone[:2] == python[:2] == (0, b"")
    assert lone[2].startswith("memory: hook: session-env: ")
    assert python[2].startswith("memory: hook: session-env: ")
    machine(tmp_path / "before", {})
    assert lone[3] == snapshot(tmp_path / "before")  # no env file, nothing else


def test_a_bad_host_is_refused_natively_and_writes_nothing(commands, tmp_path):
    """`dispatch.run` refuses before the handler: its line on stderr, exit 0, no store or env file touched."""
    args = ["--host", "other"]
    env = {**ENV_FILE, OPTION_STORE: "/s"}
    python = side(commands["python"], tmp_path / "python", args, env=env)
    lone = side(commands["lone"], tmp_path / "lone", args, env=env)
    assert lone == python
    assert python[:3] == (
        0,
        b"",
        "memory: hook: --host takes claude or codex\n".replace("\n", os.linesep),
    )
    machine(tmp_path / "before", {})
    assert lone[3] == snapshot(tmp_path / "before")
