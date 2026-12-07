"""Differential test of the native `mem hook session-index` against the Python launcher (Task 11b of the Rust port plan).

Each case runs one hook call on the deterministic machine of `memory_search_store` (a data folder of its own per side,
warmed by Python so the day's due-note count and the registry are current) and compares exit code, stdout, stderr and
every file the run left in the data folder. The hook log is compared with its real-clock fields (`t`, `ms`) masked
and nothing else.

A binary with no `mem-py` beside it (`lone`) runs every case that must be native: a deferral there fails. The cases
the binary hands over BEFORE reading the input (Codex, a sweep with no interpreter to start it) must leave the machine as
it was and refuse; the starts whose text needs Python AFTER the input is read run `mem-py session-index --hook` as a
child (compared against Python with `mem-py` beside the binary); with no `mem-py` they print the fixed rules text.
Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import sysconfig
import time
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.hooks.session_index import fallback
from parity import matching_store, memory_search_store, search_store

if TYPE_CHECKING:
    from parity.memory_search_store import Machine

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(
        os.name == "nt", reason="the binary hands every Windows hook call to Python"
    ),
]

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
    shutil.copy2(mem_binary, bin_dir / "mem")
    shutil.copy2(LAUNCHER, bin_dir)
    lone_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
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


def test_a_cold_registry_is_answered_by_a_child(commands, shared, tmp_path):
    """No warm start: Python writes the registry and the due-note count, so the binary runs it as a child."""
    out = compared(commands, shared, tmp_path, payload(shared), warm=False, data_files=STATUS)
    assert out[1].startswith(b"memory-cli 0.9.1 ok\nmemory: the mem command")
    assert "projects.json" in out[3]
    assert len(log_lines(out)) == 1


def test_a_child_gets_the_decoded_input_and_the_exports(commands, shared, tmp_path):
    for stdin in (b"\xef\xbb\xbf" + payload(shared, source="bom"), payload(shared, source="a\xe9")):
        out = compared(
            commands,
            shared,
            tmp_path / str(len(stdin)),
            stdin,
            warm=False,
            env={"CLAUDE_PLUGIN_OPTION_LOADED_RULES": "false"},
        )
        assert log_lines(out)[0]["rules"] == 0


def test_a_missing_plugin_record_is_written_by_the_child(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = compared(
        commands, shared, tmp_path / "run", payload(shared), env={"MEM_PLUGIN_ROOT": str(plugin)}
    )
    assert out[3]["plugin-root"] == str(plugin).encode()


def test_json_only_python_reads_goes_to_the_child(commands, shared, tmp_path):
    out = compared(commands, shared, tmp_path, b'{"cwd": NaN, "source": "nan"}')
    assert len(log_lines(out)) == 1


def test_a_start_python_must_answer_prints_the_rules_when_there_is_no_python(
    commands, shared, tmp_path
):
    out = side(
        commands["lone"],
        shared,
        tmp_path / "run",
        [],
        stdin=payload(shared),
        warm=False,
        data_files=STATUS,
    )
    assert out[0] == 0
    assert out[1] == b"memory-cli 0.9.1 ok\n" + fallback("claude").encode() + b"\n"
    assert "hooks/log.jsonl" not in out[3]


def fake_python(folder: Path, binary: Path, body: str) -> list[str]:
    """The binary with a `mem-py` whose interpreter is a script running `body`; the sweep and the child both use it."""
    shutil.copy2(binary, folder / "mem")
    interpreter = folder / "fake-python"
    interpreter.write_text(f"#!/bin/sh\n{body}\n", newline="\n")
    interpreter.chmod(interpreter.stat().st_mode | stat.S_IXUSR)
    (folder / "mem-py").write_text(f"#!{interpreter}\n", newline="\n")
    (folder / "mem-py").chmod(0o755)
    return [str(folder / "mem")]


def test_a_child_that_outlasts_the_limit_gives_the_rules(mem_binary, shared, tmp_path):
    folder = tmp_path / "slow-bin"
    folder.mkdir()
    command = fake_python(folder, mem_binary, "exec sleep 30")
    began = time.monotonic()
    out = side(
        command, shared, tmp_path / "run", [], stdin=payload(shared), warm=False, data_files=STATUS
    )
    elapsed = time.monotonic() - began
    assert 3.5 < elapsed < 8
    assert out[:3] == (0, b"memory-cli 0.9.1 ok\n" + fallback("claude").encode() + b"\n", "")


def test_a_child_that_fails_gives_the_rules(mem_binary, shared, tmp_path):
    folder = tmp_path / "failing-bin"
    folder.mkdir()
    command = fake_python(folder, mem_binary, "echo partial; exit 3")
    out = side(command, shared, tmp_path / "run", [], stdin=payload(shared), warm=False)
    assert out[:3] == (0, fallback("claude").encode() + b"\n", "")


# --- the detached sweep ------------------------------------------------------------------------------------------


def wait_for(path: Path) -> str:
    for _ in range(100):
        if path.is_file() and path.read_text(encoding="utf-8").endswith("end\n"):
            return path.read_text(encoding="utf-8")
        time.sleep(0.05)
    pytest.fail("the sweep never ran")


def test_auto_capture_starts_the_sweep_detached(mem_binary, shared, tmp_path):
    folder = tmp_path / "sweep-bin"
    folder.mkdir()
    seen = tmp_path / "sweep.txt"
    command = fake_python(
        folder,
        mem_binary,
        f'{{ echo "args: $*"; echo "runner: $MEM_RUNNER_OPTION"; echo "store: $MEM_STORE"; '
        f'echo "sid: $(ps -o sid= -p $$ | tr -d " ") pid: $$"; cat; echo; echo end; }} > "{seen}"',
    )
    stdin = b"\xef\xbb\xbf" + payload(shared, source="sweep")
    out = side(
        command,
        shared,
        tmp_path / "run",
        [],
        stdin=stdin,
        env={
            "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true",
            "CLAUDE_PLUGIN_OPTION_RUNNER": "mine",
            "CLAUDE_CODE_EXECPATH": "/opt/claude",
            "MEM_STORE": None,
            "CLAUDE_PLUGIN_OPTION_STORE": str(shared.store),
        },
    )
    assert out[0] == 0
    text = wait_for(seen)
    assert "args: -P -m memory_cli --bin mem-capture sweep --claude /opt/claude\n" in text
    assert "runner: mine\n" in text
    assert f"store: {shared.store}\n" in text
    ids = re.search(r"sid: (\d+) pid: (\d+)", text)
    assert ids is not None
    sid, pid = ids.groups()  # a session of its own
    assert sid == pid
    assert (
        json.loads(text.split("pid: " + pid + "\n", 1)[1].rsplit("\nend\n", 1)[0].strip())["source"]
        == "sweep"
    )


def test_a_sweep_with_no_interpreter_is_handed_over_before_anything_is_read(
    commands, shared, tmp_path
):
    env: dict[str, str | None] = {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true"}
    before = files_of(shared.home / "state" / "agent-memory")
    out = side(
        commands["lone"], shared, tmp_path / "run", [], stdin=payload(shared), warm=False, env=env
    )
    assert out[0] != 0
    assert "mem-py" in out[2]
    assert out[3] == before  # nothing written


@pytest.mark.parametrize(
    ("args", "env"),
    [
        (["--host", "codex"], {}),
        (["--host=codex"], {}),
        ([], {"MEM_HOST": "codex"}),
        (["--host", "claude"], {"MEM_HOST": "codex"}),
        (["--host", "nope"], {}),
    ],
    ids=["codex", "codex-joined", "env-codex", "claude-flag-codex-env", "bad-host"],
)
def test_the_codex_host_and_a_bad_host_are_handed_over(args, env, commands, shared, tmp_path):
    before = files_of(shared.home / "state" / "agent-memory")
    out = side(
        commands["lone"], shared, tmp_path / "run", args, stdin=payload(shared), warm=False, env=env
    )
    assert out[0] != 0
    assert out[3] == before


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
