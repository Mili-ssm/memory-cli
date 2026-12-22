"""Differential test of `mem session-index --hook` (the hook's JSON on standard input) against the Python launcher
(Task 11 follow-up of the Rust port plan).

Each case runs one call on the deterministic machine of `memory_search_store` (a data folder of its own per side,
warmed by Python so the day's due-note count and the registry are current unless the case wants a cold start) and
compares exit code, stdout, stderr and every file of the data folder, the hook log with its real-clock fields (`t`,
`ms`) masked.

A binary with no `mem-py` beside it (`lone`) runs every case that must be native: a deferral there fails. The inputs
the binary reads another way than Python (`HANDED_OVER`) run against the binary with `mem-py` beside it, which must
print Python's text and write Python's files, and against the lone one, which must refuse and leave the data folder
as it was. Skipped when the Rust binary or the `mem-py` launcher is missing; Windows hands every call to Python.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from parity import matching_store, memory_search_store, search_store
from parity.write_cli_world import place_launcher

if TYPE_CHECKING:
    from parity.memory_search_store import Machine

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
TODAY = matching_store.TODAY
NOW = 1_800_000_000.0
Result = tuple[int, str, str, dict[str, bytes], dict[str, bytes]]
MASKS = ((re.compile(rb'"t": "[^"]*"'), b'"t": "T"'), (re.compile(rb'"ms": \d+'), b'"ms": 0'))
ON_POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows hook call over"
)


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """Python, the binary with its `mem-py` beside it as an install has it, and the lone one without."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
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
        tmp_path_factory.mktemp("session-index-hook-option"), user_settings=True, broken=False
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
            env[name] = value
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
    cwd: Path | None = None,
    env: dict[str, str | None] | None = None,
    data_files: dict[str, bytes] | None = None,
) -> Result:
    """One call on a data folder of its own (the machine's, warmed by Python, then `data_files` put in it).

    Returns the exit code, stdout, stderr, the data folder after the run and as the run found it."""
    shutil.copytree(machine.home / "state" / "agent-memory", where)
    if warm:
        warmed = subprocess.run(
            [str(LAUNCHER), "session-index"],
            env=environment(machine, where, {}),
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
    before = files_of(where)
    done = subprocess.run(
        [*command, "session-index", *args],
        env=environment(machine, where, env or {}),
        cwd=cwd or machine.project,
        input=stdin,
        stdin=None if stdin is not None else subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=180,
    )
    out = done.stdout.decode("utf-8", "replace")
    return done.returncode, out, done.stderr.decode("utf-8", "replace"), files_of(where), before


def payload(machine: Machine, **fields: Any) -> bytes:
    return json.dumps({"cwd": str(machine.project), "source": "startup", **fields}).encode()


def native(commands, machine, tmp_path, stdin: bytes | None, *args: str, **kw) -> Result:
    """Python and the lone binary agree on everything: the binary answered by itself, `mem-py` absent."""
    python = side(commands["python"], machine, tmp_path / "python", [*args], stdin=stdin, **kw)
    lone = side(commands["lone"], machine, tmp_path / "lone", [*args], stdin=stdin, **kw)
    assert lone[:4] == python[:4]
    assert python[0] == 0
    assert python[1].startswith("memory: the mem command searches")
    return python


def log_lines(result: Result) -> list[dict[str, Any]]:
    log = result[3].get("hooks/log.jsonl", b"")
    return [json.loads(line) for line in log.decode().splitlines()]


def handed_over(commands, machine, tmp_path, stdin: bytes | None, *args: str, **kw) -> Result:
    """The binary with `mem-py` prints Python's text and writes Python's files; the lone one refuses and writes
    nothing."""
    python = side(commands["python"], machine, tmp_path / "python", [*args], stdin=stdin, **kw)
    rust = side(commands["rust"], machine, tmp_path / "rust", [*args], stdin=stdin, **kw)
    assert rust[:4] == python[:4]
    lone = side(commands["lone"], machine, tmp_path / "lone", [*args], stdin=stdin, **kw)
    assert lone[0] != 0
    assert "mem-py" in lone[2]
    assert lone[3] == lone[4]
    return python


# --- the native call ---------------------------------------------------------------------------------------------


@ON_POSIX
def test_a_hook_start_is_native_and_logged(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), "--hook")
    (entry,) = log_lines(out)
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
    assert (entry["hook"], entry["host"], entry["source"]) == ("session-index", "claude", "startup")
    assert entry["chars"] == len(out[1]) - 1  # the text, without the newline `print` adds


@ON_POSIX
def test_the_payload_cwd_locates_the_project(commands, shared, tmp_path):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    here = native(commands, shared, tmp_path / "here", payload(shared), "--hook", cwd=elsewhere)
    without = native(commands, shared, tmp_path / "without", b"{}", "--hook", cwd=elsewhere)
    assert "This project: " in here[1]
    assert here[1] != without[1]


INPUTS = {
    "no-input": None,
    "empty": b"",
    "blank": b"  \n",
    "not-json": b"{not json",
    "truncated": b'{"cwd": "',
    "not-an-object": b"[1, 2]",
    "bom": b"\xef\xbb\xbf" + b'{"source": "bom"}',
    "no-source": b"{}",
    "source-number": b'{"source": 7}',
    "nan-in-the-payload": b'{"cwd": NaN, "source": "nan"}',
    "source-null": b'{"source": null}',
    "source-unicode": json.dumps({"source": 'café \U0001f600 \u2028 "q" \\'}).encode(),
    "source-ascii-escapes": b'{"source": "caf\\u00e9 \\ud83d\\ude00 \\n\\t"}',
    "cwd-missing-folder": b'{"cwd": "/no/such/folder", "source": "resume"}',
    "cwd-empty": b'{"cwd": "", "source": "clear"}',
    "cwd-number": b'{"cwd": 5}',
    "duplicate-keys": b'{"source": "a", "source": "b"}',
    "crlf": b'{"source":\r\n "crlf"}\r\n',
    "big-payload": json.dumps({"source": "x", "pad": "y" * 300_000}).encode(),
    "nested": json.dumps({"a": [{"b": [1, 2.5, None, True]}], "source": "compact"}).encode(),
}


@ON_POSIX
@pytest.mark.parametrize("name", INPUTS)
def test_what_the_host_sends_on_standard_input(name, commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, INPUTS[name], "--hook")
    assert len(log_lines(out)) == 1


@ON_POSIX
@pytest.mark.parametrize(
    ("args", "lists"),
    [
        (["--list", "3", "--hook"], True),
        (["--hook", "--list=2"], True),
        (["--hook", "--hook"], False),
    ],
    ids=lambda v: " ".join(v) if isinstance(v, list) else str(v),
)
def test_the_options_combine_in_any_order(args, lists, commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), *args)
    assert len(log_lines(out)) == 1
    assert ("\n  m:" in out[1]) == lists


@ON_POSIX
def test_a_cold_start_writes_the_due_count_and_the_log(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), "--hook", warm=False)
    assert {"projects.json", "due-counts.json", "hooks/log.jsonl"} <= out[3].keys()
    assert "due-counts.json" not in out[4]


@ON_POSIX
def test_a_sandboxed_hook_start_is_native_and_writes_what_python_writes(commands, shared, tmp_path):
    """`MEM_SANDBOX=1` narrows the scope and skips the registry write: the files compared include the registry."""
    sandboxed = native(
        commands,
        shared,
        tmp_path / "sandboxed",
        payload(shared),
        "--hook",
        env={"MEM_SANDBOX": "1"},
    )
    assert log_lines(sandboxed)[0]["hook"] == "session-index"


@ON_POSIX
def test_the_codex_host_is_logged_as_codex(commands, shared, tmp_path):
    path = os.pathsep.join([str(Path(commands["lone"][0]).parent), os.environ["PATH"]])
    out = native(
        commands,
        shared,
        tmp_path,
        payload(shared),
        "--hook",
        env={"MEM_HOST": "codex", "PATH": path},
    )
    assert log_lines(out)[0]["host"] == "codex"


@ON_POSIX
def test_the_hook_log_appends_and_keeps_earlier_lines(commands, shared, tmp_path):
    earlier = b'{"t": "T", "hook": "x"}\n'
    out = native(
        commands,
        shared,
        tmp_path,
        payload(shared),
        "--hook",
        data_files={"hooks/log.jsonl": earlier},
    )
    assert out[3]["hooks/log.jsonl"].startswith(earlier)
    assert len(log_lines(out)) == 2


@ON_POSIX
def test_a_log_folder_that_is_a_file_costs_the_hook_nothing(commands, shared, tmp_path):
    out = native(commands, shared, tmp_path, payload(shared), "--hook", data_files={"hooks": b"x"})
    assert out[3]["hooks"] == b"x"


@ON_POSIX
def test_the_plugin_root_record_is_kept_when_current(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = native(
        commands,
        shared,
        tmp_path / "run",
        payload(shared),
        "--hook",
        env={"MEM_PLUGIN_ROOT": str(plugin)},
        data_files={"plugin-root": str(plugin).encode()},
    )
    assert out[3]["plugin-root"] == str(plugin).encode()


# --- what is left to Python --------------------------------------------------------------------------------------

HANDED_OVER = {
    "invalid-utf8-in-a-key": b'{"cwd\xff": 1, "source": "k"}',
    "invalid-utf8-after-a-backslash": b'{"source": "a\\\xffb"}',
    "lone-surrogate": b'{"source": "\\ud800"}',
}


NOT_UTF8 = {
    "in-a-text": (b'{"source": "a\xffb\xe2\x82"}', {}, "a\udcffb\udce2\udc82"),
    "outside-a-string": (b'{"source": "x", \xff}', {}, None),
    "strict-stream": (b'{"source": "a\xffb"}', {"PYTHONIOENCODING": "utf-8"}, None),
    "c-locale": (
        b'{"source": "a\xffb"}',
        {"PYTHONUTF8": None, "LC_ALL": "C", "PYTHONCOERCECLOCALE": "0"},
        "a\udcffb",
    ),
}


@ON_POSIX
@pytest.mark.parametrize("name", NOT_UTF8)
def test_input_that_is_not_utf8_is_read_as_python_reads_it(name, commands, shared, tmp_path):
    stdin, env, source = NOT_UTF8[name]
    out = native(commands, shared, tmp_path, stdin, "--hook", env=env)
    assert [line["source"] for line in log_lines(out)] == [source]


@ON_POSIX
@pytest.mark.parametrize("suffix", ["/", "/.", "//./"], ids=["trailing-slash", "dot", "doubled"])
def test_a_folder_python_spells_another_way_is_the_same_project(suffix, commands, shared, tmp_path):
    stdin = json.dumps({"cwd": f"{shared.project}{suffix}", "source": "x"}).encode()
    out = native(commands, shared, tmp_path, stdin, "--hook")
    assert len(log_lines(out)) == 1


@ON_POSIX
@pytest.mark.parametrize("name", HANDED_OVER)
def test_an_input_python_reads_another_way_goes_to_python_with_its_bytes(
    name, commands, shared, tmp_path
):
    stdin = HANDED_OVER[name]
    out = handed_over(commands, shared, tmp_path, stdin, "--hook")
    assert out[0] == 0
    assert len(log_lines(out)) == 1


@ON_POSIX
def test_a_missing_plugin_record_is_written_by_python(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    out = handed_over(
        commands,
        shared,
        tmp_path / "run",
        payload(shared),
        "--hook",
        env={"MEM_PLUGIN_ROOT": str(plugin)},
    )
    assert out[3]["plugin-root"] == str(plugin).encode()


@ON_POSIX
def test_the_codex_host_without_a_launcher_goes_to_python(commands, shared, tmp_path):
    bare = os.pathsep.join(
        p for p in os.environ["PATH"].split(os.pathsep) if not (Path(p) / "mem").exists()
    )
    out = handed_over(
        commands,
        shared,
        tmp_path,
        payload(shared),
        "--hook",
        env={"MEM_HOST": "codex", "PATH": bare},
    )
    assert "memory: mem is not installed as a command" in out[1]


@ON_POSIX
def test_the_codex_host_is_told_the_plugins_mem_natively(commands, shared, tmp_path):
    plugin = tmp_path / "plugin"
    (plugin / "hooks").mkdir(parents=True)
    bare = os.pathsep.join(
        p for p in os.environ["PATH"].split(os.pathsep) if not (Path(p) / "mem").exists()
    )
    out = native(
        commands,
        shared,
        tmp_path,
        payload(shared),
        "--hook",
        env={"MEM_HOST": "codex", "PATH": bare},
        data_files={"plugin-root": str(plugin).encode()},
    )
    assert f"run it as {plugin}/bin/mem, or install" in out[1]


@pytest.mark.skipif(os.name != "nt", reason="Windows only: every hook call goes to Python")
def test_windows_hands_the_hook_call_over(commands, shared, tmp_path):
    handed_over(commands, shared, tmp_path, payload(shared), "--hook")
