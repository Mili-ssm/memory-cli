"""Differential test of the native `mem hook session-index` against the Python launcher (Task 11b of the Rust port plan).

Each case runs one hook call on the deterministic machine of `memory_search_store` (a data folder of its own per side,
warmed by Python so the day's due-note count and the registry are current) and compares exit code, stdout, stderr and
every file the run left in the data folder. The hook log is compared with its real-clock fields (`t`, `ms`) masked
and nothing else.

A binary with no `mem-py` beside it (`lone`) runs every case: the hook answers everything itself.
Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sysconfig
import time
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.hooks.session_index import fallback
from parity import matching_store, memory_search_store, search_store
from parity.write_cli_world import MEM_NAME, place_launcher

if TYPE_CHECKING:
    from parity.memory_search_store import Machine

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(os.name == "nt", reason="needs a POSIX shell, shebang or FIFO")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
TODAY = matching_store.TODAY
NOW = 1_800_000_000.0
Result = tuple[int, bytes, str, dict[str, bytes]]
MASKS = ((re.compile(rb'"t": "[^"]*"'), b'"t": "T"'), (re.compile(rb'"ms": \d+'), b'"ms": 0'))


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """Python, the binary with its `mem-py` beside it as an install has it, and the lone one without."""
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


@pytest.fixture(scope="module")
def shared(tmp_path_factory) -> Machine:
    machine = memory_search_store.build(
        tmp_path_factory.mktemp("session-index-hook"), user_settings=True, broken=False
    )
    search_store.build(machine.store, extra=30)
    matching_store.build_notes(machine.store)
    return machine


def environment(machine: Machine, data: Path, extra: dict[str, str | None]) -> dict[str, str]:
    foreign = ("MEM_", "CLAUDE", "CODEX", "PLUGIN_")
    env = {k: v for k, v in os.environ.items() if not k.startswith(foreign)}
    env |= machine.env | {
        "MEM_DATA": str(data),
        "MEM_TODAY": TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": str(NOW),
        "MEM_USAGE_LOG": "0",
        "TZ": "UTC",
        "PYTHONUTF8": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
    }
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value.replace("<project>", str(machine.project)).replace(
                "<data>", str(data)
            )
    return env


def files_of(data: Path) -> dict[str, bytes]:
    """Every file under `data` (the hook log with its real-clock fields masked), by relative path."""
    found = {}
    for path in sorted(data.rglob("*")):
        if path.is_file():
            content = path.read_bytes()
            if path.name == "log.jsonl":
                for pattern, mask in MASKS:
                    content = pattern.sub(mask, content)
            found[path.relative_to(data).as_posix()] = content
    return found


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    machine: Machine,
    where: Path,
    args: list[str],
    *,
    stdin: bytes | None = None,
    warm: bool = True,
    env: dict[str, str | None] | None = None,
    data_files: dict[str, bytes] | None = None,
    fifos: tuple[str, ...] = (),
) -> Result:
    """One hook call on a data folder of its own: the machine's, warmed by Python, then `data_files` put in it."""
    shutil.copytree(machine.home / "state" / "agent-memory", where)
    if warm:
        base = environment(machine, where, {})
        warmed = subprocess.run(
            [str(LAUNCHER), "session-index"],
            env=base,
            cwd=machine.project,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            check=False,
            timeout=180,
        )
        assert warmed.returncode == 0, warmed.stderr
    for name, content in (data_files or {}).items():
        target = where / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)
    for name in fifos:  # a file that blocks every reader: no answer, from either implementation
        (where / name).unlink(missing_ok=True)
        os.mkfifo(where / name)
    done = subprocess.run(
        [*command, "hook", "session-index", *args],
        env=environment(machine, where, env or {}),
        cwd=machine.project,
        input=stdin,
        stdin=None if stdin is not None else subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=180,
    )
    return done.returncode, done.stdout, done.stderr.decode("utf-8", "replace"), files_of(where)


def payload(machine: Machine, **fields: Any) -> bytes:
    return json.dumps({"cwd": str(machine.project), "source": "startup", **fields}).encode()


def native(commands, machine, tmp_path, stdin: bytes | None = None, **kw) -> Result:
    """Python and the lone binary agree on everything: the binary answered by itself, `mem-py` absent."""
    python = side(commands["python"], machine, tmp_path / "python", [], stdin=stdin, **kw)
    lone = side(commands["lone"], machine, tmp_path / "lone", [], stdin=stdin, **kw)
    assert lone == python
    assert python[0] == 0
    return python


def log_lines(result: Result) -> list[dict[str, Any]]:
    log = result[3].get("hooks/log.jsonl", b"")
    return [json.loads(line) for line in log.decode().splitlines()]


# --- the native text ---------------------------------------------------------------------------------------------

STATUS = {"cli-status": b"memory-cli 0.9.1 ok\nsecond line\n"}


def test_a_session_start_is_native_and_logged(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), data_files=STATUS)
    text = out[1].decode()
    assert text.startswith("memory-cli 0.9.1 ok\nmemory: the mem command searches")
    assert text.endswith("\n") and not text.endswith("\n\n")
    (entry,) = log_lines(out)
    assert entry["hook"] == "session-index"
    assert entry["source"] == "startup"
    assert entry["host"] == "claude"
    assert entry["chars"] > 0
    assert list(entry) == [
        "t",
        "hook",
        "host",
        "source",
        "ms",
        "chars",
        "rules",
        "rules_left",
        "rules_chars",
    ]


@pytest.mark.parametrize(
    "cache",
    [
        b"{}",
        b'{"/other": {"date": "2000-01-01", "retests": 1, "rereads": 1}}',
        b'{"/other": {"date": "' + TODAY.isoformat().encode() + b'", "retests": 4, "rereads": 5}}',
        b"{not json",
    ],
    ids=["empty", "stale-day", "other-store-today", "broken"],
)
def test_a_stale_due_cache_is_rewritten_natively(cache, commands, shared, tmp_path):
    """Python's hook keeps the day's due-note count when it misses: the files (bytes) and the mode agree."""
    out = native(
        commands, shared, tmp_path, payload(shared), data_files=STATUS | {"due-counts.json": cache}
    )  # `native` compares every file of the data folder, so the cache bytes agree too
    assert b"Re-read due: " in out[1]
    assert out[3]["due-counts.json"] != cache
    modes = {
        name: (tmp_path / name / "due-counts.json").stat().st_mode & 0o777
        for name in ("python", "lone")
    }
    assert modes["lone"] == modes["python"]


INPUTS = {
    "no-input": None,
    "empty": b"",
    "blank": b"  \n",
    "not-json": b"{not json",
    "not-an-object": b"[1, 2]",
    "bom": b"\xef\xbb\xbf{}",
    "invalid-utf8": b'{"source": "a\xffb"}',
    "no-source": b"{}",
    "source-number": b'{"source": 7}',
    "source-unicode": json.dumps({"source": 'caf\u00e9 \U0001f600 \u2028 "q" \\'}).encode(),
    "source-ascii-escapes": b'{"source": "caf\\u00e9 \\ud83d\\ude00 \\n\\t"}',
    "cwd-missing-folder": b'{"cwd": "/no/such/folder", "source": "resume"}',
    "cwd-empty": b'{"cwd": "", "source": "clear"}',
    "cwd-number": b'{"cwd": 5}',
    "duplicate-keys": b'{"source": "a", "source": "b"}',
    "big-payload": json.dumps({"source": "x", "pad": "y" * 300_000}).encode(),
    "nested": json.dumps({"a": [{"b": [1, 2.5, None, True]}], "source": "compact"}).encode(),
}


@pytest.mark.parametrize("name", INPUTS)
def test_what_the_host_sends_on_standard_input(name, commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, INPUTS[name], data_files=STATUS)
    assert len(log_lines(out)) == 1


def test_no_status_file_and_an_empty_first_line(commands, shared, tmp_path):
    plain = native(commands, shared, tmp_path / "a", payload(shared))
    assert plain[1].startswith(b"memory: the mem command")
    blank = native(
        commands, shared, tmp_path / "b", payload(shared), data_files={"cli-status": b"\nx\n"}
    )
    assert blank[1].startswith(b"memory: the mem command")


OPTIONS = {
    "loaded-rules-off": {"CLAUDE_PLUGIN_OPTION_LOADED_RULES": "false"},
    "loaded-rules-on": {"CLAUDE_PLUGIN_OPTION_LOADED_RULES": "true"},
    "layout-grouped": {"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "grouped"},
    "layout-digest": {"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "digest"},
    "layout-other": {"CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "flat"},
    "store-option": {"CLAUDE_PLUGIN_OPTION_STORE": "<data>/no-such-store"},
    "memories-option": {"CLAUDE_PLUGIN_OPTION_MEMORIES": "<data>/no-memories"},
    "store-unset-default": {"MEM_STORE": None},
    "auto-capture-false": {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "false"},
    "host-flag-env": {"MEM_HOST": "claude"},
    "protocol": {"MEM_REQUIRE_PROTOCOL": "2"},
}


@pytest.mark.parametrize("name", OPTIONS)
def test_the_plugin_options_reach_the_text(name, commands, shared, tmp_path):
    native(commands, shared, tmp_path, payload(shared), env=OPTIONS[name], data_files=STATUS)


def test_loaded_rules_off_logs_no_rules(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), env=OPTIONS["loaded-rules-off"])
    (entry,) = log_lines(out)
    assert (entry["rules"], entry["rules_left"], entry["rules_chars"]) == (0, 0, 0)


CHECKS = {
    "fail-is-forgotten": b"123\tfail\n",
    "fail-crlf": b"123\tfail\r\nmore\n",
    "ok-stays": b"123\tok\n",
    "fail-on-second-line-stays": b"123\tok\n123\tfail\n",
    "not-utf8-stays": b"1\tfail\xff\n",
}


@pytest.mark.parametrize("name", CHECKS)
def test_a_failed_launcher_check_is_forgotten_and_nothing_else(name, commands, shared, tmp_path):
    out = native(
        commands, shared, tmp_path, payload(shared), data_files={"cli-check": CHECKS[name]}
    )
    assert ("cli-check" in out[3]) == (name not in {"fail-is-forgotten", "fail-crlf"})


def test_the_hook_log_appends_and_keeps_earlier_lines(commands, shared, tmp_path):
    earlier = b'{"t": "T", "hook": "x"}\n'
    out = native(
        commands, shared, tmp_path, payload(shared), data_files={"hooks/log.jsonl": earlier}
    )
    assert out[3]["hooks/log.jsonl"].startswith(earlier)
    assert len(log_lines(out)) == 2


def test_a_log_folder_that_is_a_file_costs_the_hook_nothing(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), data_files={"hooks": b"in the way"})
    assert out[3]["hooks"] == b"in the way"


def test_the_plugin_root_record_is_kept_when_current(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = native(
        commands,
        shared,
        tmp_path / "run",
        payload(shared),
        env={"MEM_PLUGIN_ROOT": str(plugin)},
        data_files={"plugin-root": str(plugin).encode()},
    )
    assert out[3]["plugin-root"] == str(plugin).encode()
    standalone = native(commands, shared, tmp_path / "bare", payload(shared))
    assert "plugin-root" not in standalone[3]


# --- the text only Python gives ----------------------------------------------------------------------------------


def compared(commands, machine, tmp_path, stdin, **kw) -> Result:
    """Python and the binary with `mem-py` beside it agree: the child gave Python's text and wrote Python's files."""
    python = side(commands["python"], machine, tmp_path / "python", [], stdin=stdin, **kw)
    rust = side(commands["rust"], machine, tmp_path / "rust", [], stdin=stdin, **kw)
    assert rust == python
    return python


def test_a_cold_start_writes_the_registry_natively(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), warm=False, data_files=STATUS)
    assert out[1].startswith(b"memory-cli 0.9.1 ok\nmemory: the mem command")
    assert "projects.json" in out[3]
    assert len(log_lines(out)) == 1


def test_the_decoded_input_and_the_exports_reach_a_cold_start(commands, shared, tmp_path):
    for stdin in (b"\xef\xbb\xbf" + payload(shared, source="bom"), payload(shared, source="a\xe9")):
        out = native(
            commands,
            shared,
            tmp_path / str(len(stdin)),
            stdin,
            warm=False,
            env={"CLAUDE_PLUGIN_OPTION_LOADED_RULES": "false"},
        )
        assert log_lines(out)[0]["rules"] == 0


def test_a_missing_plugin_record_is_written_natively(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = native(
        commands, shared, tmp_path / "run", payload(shared), env={"MEM_PLUGIN_ROOT": str(plugin)}
    )
    assert out[3]["plugin-root"] == str(plugin).encode()


def test_a_lone_surrogate_in_the_input_is_answered_natively(commands, shared, tmp_path):
    out = side(commands["lone"], shared, tmp_path / "run", [], stdin=b'{"source": "\\ud800"}')
    assert out[0] == 0
    assert out[1].startswith(b"memory: the mem command")
    assert len(log_lines(out)) == 1


def test_an_input_that_cannot_be_read_is_logged_and_the_rules_are_printed(
    commands, shared, tmp_path
):
    """A number out of the float range: the hook says so on standard error and prints the fixed rules."""
    out = side(
        commands["lone"], shared, tmp_path / "run", [], stdin=b'{"n": 1e999}', data_files=STATUS
    )
    assert out[1] == b"memory-cli 0.9.1 ok\n" + fallback("claude").encode() + b"\n"
    assert out[0] == 0
    assert "memory: hook: session-index: " in out[2] and "so it was skipped" in out[2]
    assert "hooks/log.jsonl" not in out[3]


def test_a_part_that_cannot_be_built_is_left_out_with_a_line(commands, shared, tmp_path):
    """A status file holding a value the text cannot carry: its line goes, the rest of the text is printed."""
    status = {"corroborate/status.json": b'{"failure": {"reason": 1.5, "at": 1}}'}
    out = side(
        commands["lone"], shared, tmp_path / "run", [], stdin=payload(shared), data_files=status
    )
    assert out[0] == 0
    assert b"memory: left out the corroboration status: " in out[1]
    assert b"Store: " in out[1]


def test_a_sweep_starts_with_no_interpreter(commands, shared, tmp_path):
    """The lone binary has no `mem-capture` beside it: it runs the sweep itself, which logs the unusable input."""
    out = side(
        commands["lone"],
        shared,
        tmp_path / "run",
        [],
        stdin=payload(shared),
        env={"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true"},
    )
    assert (out[0], out[2]) == (0, "")
    assert out[1].startswith(b"memory: the mem command")
    wait_for(tmp_path / "run" / "capture", "sweep-input")


def wait_for(folder: Path, text: str) -> None:
    for _ in range(200):
        if any(text in p.read_text(encoding="utf-8") for p in folder.glob("*.jsonl")):
            return
        time.sleep(0.05)
    pytest.fail("the sweep never ran")


def path_with_mem(commands) -> str:
    return os.pathsep.join([str(Path(commands["lone"][0]).parent), os.environ["PATH"]])


def path_without_mem() -> str:
    names = ("mem.exe", "mem.cmd", "mem.bat") if os.name == "nt" else ("mem",)
    return os.pathsep.join(
        entry
        for entry in os.environ["PATH"].split(os.pathsep)
        if not any((Path(entry) / name).exists() for name in names)
    )


def codex_native(commands, machine, tmp_path, args: list[str], name: str = "lone", **kw) -> Result:
    """Python and the binary `name` agree on a Codex call."""
    kw = {"stdin": payload(machine), **kw}
    python = side(commands["python"], machine, tmp_path / "python", args, **kw)
    rust = side(commands[name], machine, tmp_path / name, args, **kw)
    assert rust == python
    assert python[0] == 0
    return python


@pytest.mark.parametrize(
    ("args", "env"),
    [
        (["--host", "codex"], {}),
        (["--host=codex"], {}),
        ([], {"MEM_HOST": "codex"}),
        (["--host", "claude"], {"MEM_HOST": "codex"}),
    ],
    ids=["codex", "codex-joined", "env-codex", "claude-flag-codex-env"],
)
def test_the_codex_host_is_native(args, env, commands, shared, tmp_path):
    out = codex_native(
        commands, shared, tmp_path, args, env={**env, "PATH": path_with_mem(commands)}
    )
    assert b"auto memory" not in out[1]
    assert log_lines(out)[0]["host"] == "codex"


@pytest.mark.parametrize(
    "files",
    [
        {"loaded_rules": b" false \r\nrest\n"},
        {"rules_layout": b"digest\n"},
        {"rules_layout": b"\n digest\n", "loaded_rules": b"false\xff\n"},
    ],
    ids=["loaded-rules-crlf-spaces", "rules-layout", "blank-and-not-utf8"],
)
def test_the_codex_option_files_reach_the_text(files, commands, shared, tmp_path):
    config = tmp_path / "config"
    shutil.copytree(shared.env["XDG_CONFIG_HOME"], config)
    (config / "agent-memory").mkdir(exist_ok=True)
    for name, content in files.items():
        (config / "agent-memory" / name).write_bytes(content)
    env = {"XDG_CONFIG_HOME": str(config), "PATH": path_with_mem(commands)}
    codex_native(commands, shared, tmp_path, ["--host", "codex"], env=env)


def test_codex_without_a_mem_command_is_told_the_plugins(commands, shared, tmp_path):
    plugin = tmp_path / "a plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = codex_native(
        commands,
        shared,
        tmp_path,
        ["--host", "codex"],
        env={"PATH": path_without_mem()},
        data_files={"plugin-root": str(plugin).encode()},
    )
    assert f"run it as '{plugin / 'bin' / 'mem'}', or install".encode() in out[1]


@POSIX
def test_codex_without_a_mem_command_is_told_the_one_beside_the_interpreter(
    commands, shared, tmp_path
):
    """The `mem-py` beside the binary names the interpreter and runs nothing, so a hand-over would print nothing."""
    folder = tmp_path / "bin"
    folder.mkdir()
    shutil.copy2(commands["lone"][0], folder / "mem")
    # a shebang-only `mem-py` runs nothing and only names the interpreter: it is laid out in `rust-only` too
    with LAUNCHER.open("rb") as launcher:
        (folder / "mem-py").write_bytes(launcher.readline())
    (folder / "mem-py").chmod(0o755)
    out = codex_native(
        {**commands, "beside": [str(folder / "mem")]},
        shared,
        tmp_path,
        ["--host", "codex"],
        "beside",
        env={"PATH": path_without_mem()},
    )
    assert b"memory: mem is not installed as a command" in out[1]


def test_codex_with_no_plugin_and_no_interpreter_names_the_bare_command(commands, shared, tmp_path):
    out = side(
        commands["lone"],
        shared,
        tmp_path / "run",
        ["--host", "codex"],
        stdin=payload(shared),
        env={"PATH": path_without_mem()},
    )
    assert out[0] == 0
    assert b"memory: mem is not installed as a command; run it as mem, or install" in out[1]


def test_a_bad_host_is_refused_natively_with_nothing_written(commands, shared, tmp_path):
    kw = {"stdin": payload(shared), "warm": False}
    python = side(commands["python"], shared, tmp_path / "python", ["--host", "nope"], **kw)
    assert python[:3] == (
        0,
        b"",
        "memory: hook: --host takes claude or codex\n".replace("\n", os.linesep),
    )
    lone = side(commands["lone"], shared, tmp_path / "lone", ["--host", "nope"], **kw)
    assert lone == python


def test_standard_input_left_open_costs_the_two_second_deadline(commands, shared, tmp_path):
    data = tmp_path / "data"
    shutil.copytree(shared.home / "state" / "agent-memory", data)
    warm = subprocess.run(
        [str(LAUNCHER), "session-index"],
        env=environment(shared, data, {}),
        cwd=shared.project,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=180,
    )
    assert warm.returncode == 0
    with subprocess.Popen(
        [*commands["lone"], "hook", "session-index"],
        env=environment(shared, data, {}),
        cwd=shared.project,
        stdin=subprocess.PIPE,  # never written, never closed
        stdout=subprocess.PIPE,
    ) as process:
        began = time.monotonic()
        assert process.stdout is not None
        out = process.stdout.read()
        process.wait(timeout=30)
        assert process.stdin is not None
        process.stdin.close()
    assert 1.8 < time.monotonic() - began < 6
    assert process.returncode == 0
    assert out.startswith(b"memory: the mem command")


def in_a_gone_folder(command, machine, tmp_path, stdin: bytes) -> tuple[int, bytes, str, bool]:
    """The hook run from a removed folder; the last field says whether the data folder stayed as it was."""
    where = tmp_path / "data"
    shutil.copytree(machine.home / "state" / "agent-memory", where)
    gone = tmp_path / "gone"
    gone.mkdir()
    before = files_of(where)
    script = 'cd "$1" && rmdir "$1" && shift && exec "$@"'
    done = subprocess.run(
        ["sh", "-c", script, "sh", str(gone), *command, "hook", "session-index"],
        env=environment(machine, where, {}),
        input=stdin,
        capture_output=True,
        check=False,
        timeout=60,
    )
    return done.returncode, done.stdout, done.stderr.decode(), files_of(where) == before


@POSIX
def test_a_deleted_current_folder_is_a_line_on_stderr_unless_the_input_names_one(
    commands, shared, tmp_path
):
    lost = in_a_gone_folder(commands["lone"], shared, tmp_path / "lost", b"{}")
    assert lost[:2] == (0, b"")
    assert lost[2].startswith("memory: hook: session-index: ")
    assert lost[3]
    named = in_a_gone_folder(commands["lone"], shared, tmp_path / "named", payload(shared))
    assert named[0] == 0
    assert named[1].startswith(b"memory: the mem command")


def test_a_default_store_python_spells_another_way_is_native(commands, shared, tmp_path):
    """With no store option the marked default store is the store; `<xdg>//` is a path `Path` prints another way."""
    shutil.copytree(shared.store, tmp_path / "xdg" / "x" / "agent-memory" / "store")
    env: dict[str, str | None] = {
        "MEM_STORE": None,
        "CLAUDE_PLUGIN_OPTION_STORE": None,
        "XDG_DATA_HOME": f"{tmp_path}/xdg//x",
    }
    out = native(commands, shared, tmp_path, payload(shared), env=env)
    assert b"Store: " in out[1]


@POSIX
def test_a_text_that_outlasts_the_limit_is_the_rules_as_in_python(commands, shared, tmp_path):
    """The registry is a file nobody can read (no writer on a FIFO): the engine hangs, in either implementation, and
    the hook prints the rules `TIME_LIMIT` after it started."""
    results = []
    for name in ("python", "lone"):
        began = time.monotonic()
        results.append(
            side(
                commands[name],
                shared,
                tmp_path / name,
                [],
                stdin=payload(shared),
                data_files=STATUS,
                fifos=("projects.json",),
            )
        )
        assert 3.5 < time.monotonic() - began < 8
    python, lone = results
    assert (lone[0], lone[1], lone[3]) == (python[0], python[1], python[3])
    assert "session-index: the session text took too long, so it was skipped" in lone[2]
    assert lone[1] == b"memory-cli 0.9.1 ok\n" + fallback("claude").encode() + b"\n"
