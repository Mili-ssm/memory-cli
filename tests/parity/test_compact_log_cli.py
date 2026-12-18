"""The native `mem compact-log` (Task 12 `light-commands` of the Rust port plan) against Python's.

`compact-log --hook` is the check of `mem hook post-compact` on input read the way `sys.stdin` reads it, so the
projects, the hook inputs and the snapshot of `test_hook_post_compact_cli` are reused. Python runs each case; the lone
binary (no `mem-py` beside it) must answer by itself, so an unexpected hand-over fails. What the binary leaves to Python
(an unknown character class, JSON only Python reads, a gone current folder, a parse error) runs
with `mem-py` beside it equal to Python, and alone it writes nothing: files and folders are compared with a fresh project.
"""

from __future__ import annotations

import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from parity import post_compact_world as hooks
from parity.usage_parity import assert_same_outcome, handed_over
from parity.write_cli_world import LAUNCHER

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows hook call to Python"
)
WINDOWS = pytest.mark.skipif(os.name != "nt", reason="the hand-over of every call is Windows-only")
Result = hooks.Result
COMMAND = ("compact-log", "--hook")


@pytest.fixture(scope="module")
def commands(lone, beside) -> dict[str, list[str]]:
    return {"python": [str(LAUNCHER)], "rust": beside, "lone": lone}


def profile(root: Path) -> dict[str, str]:
    """On Windows the profile folders, so that no write leaves the snapshot through them."""
    if os.name != "nt":
        return {}
    home = root / "home"
    return {
        "USERPROFILE": str(home),
        "APPDATA": str(home / "AppData" / "Roaming"),
        "LOCALAPPDATA": str(home / "AppData" / "Local"),
    }


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    data: object,
    *,
    cwd: str = "<proj>",
    raw: bytes | None = None,
    env: dict[str, str | None] | None = None,
    args: tuple[str, ...] = COMMAND,
    gone_cwd: bool = False,
    hold: bool = False,
) -> Result:
    """One run on a fresh project; `data` is the hook JSON (its `cwd` `<proj>` names the project), `raw` the bytes.
    `gone_cwd` runs in a current folder that has been removed; `hold` leaves standard input open with nothing written
    (a call that reads it first never ends: the run fails at `HELD_LIMIT`)."""
    proj = hooks.project(root)
    if raw is None:
        shaped = (
            {**data, "cwd": cwd.replace("<proj>", str(proj))} if isinstance(data, dict) else data
        )
        raw = json.dumps(shaped).encode()
    full = [*command, *args]
    if gone_cwd:
        script = '/bin/mkdir "$0/home/gone" && cd "$0/home/gone" && /bin/rmdir ../gone && exec "$@"'
        full = ["/bin/sh", "-c", script, str(root), *full]
    environment = hooks.environment(root, env or {})
    environment |= profile(root)
    if hold:
        child = subprocess.Popen(
            full,
            env=environment,
            cwd=root / "home",
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            child.wait(timeout=hooks.HELD_LIMIT)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            pytest.fail("the call waited for standard input")
        finally:
            assert child.stdin and child.stdout and child.stderr
            child.stdin.close()
        out, err = child.stdout.read(), child.stderr.read()
        for pipe in (child.stdout, child.stderr):
            pipe.close()
        return child.returncode, out, err.decode("utf-8", "replace"), hooks.snapshot(root)
    done = subprocess.run(
        full,
        input=raw,
        env=environment,
        cwd=root / "home",
        capture_output=True,
        timeout=120,
        check=False,
    )
    return (
        done.returncode,
        done.stdout,
        done.stderr.decode("utf-8", "replace"),
        hooks.snapshot(root),
    )


def native(commands, tmp_path: Path, data: object = None, **kw) -> Result:
    """Python and the lone binary agree, and the lone binary was never handed over."""
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    assert expected[0] == 0
    return expected


@POSIX
@pytest.mark.parametrize("data", [hooks.summary(hooks.block("gone.md")), hooks.summary("x"), None])
def test_an_abbreviated_hook_flag_reads_stdin_and_logs_as_the_full_flag(data, commands, tmp_path):
    """`--ho` is `--hook`: the binary reads standard input as Python does and logs the same line."""
    kw: dict[str, Any] = {"args": ("compact-log", "--ho")}
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    assert expected == side(commands["python"], tmp_path / "full", data)


@POSIX
@pytest.mark.parametrize("data", [hooks.summary(hooks.block("gone.md")), hooks.summary("x"), None])
def test_a_repeated_hook_flag_reads_stdin_and_logs_as_the_single_flag(data, commands, tmp_path):
    """A repeated store_true flag is the flag: the binary reads standard input as Python does."""
    kw: dict[str, Any] = {"args": ("compact-log", "--hook", "--hook")}
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    assert expected == side(commands["python"], tmp_path / "full", data)


@POSIX
@pytest.mark.parametrize("case", hooks.NATIVE, ids=list(hooks.NATIVE))
def test_compact_log_hook_is_native_and_byte_equal(case, commands, tmp_path):
    data = hooks.NATIVE[case]
    cwd = data.get("cwd", "<proj>") if isinstance(data, dict) else "<proj>"
    _, out, _, files = native(commands, tmp_path, data, cwd=cwd)
    if case == "missing-plan":
        assert out.startswith(b"The handoff names a plan file that does not exist: missing.md.")
    if case in {"no-summary", "summary-not-text"}:
        assert (out, "data/hooks/log.jsonl" in files) == (b"", False)
    if case == "complete-block":
        assert out == b"" and b'"hook": "post-compact"' in files["data/hooks/log.jsonl"]


@POSIX
def test_the_hook_log_line_is_the_one_python_appends(commands, tmp_path):
    data = hooks.summary(hooks.block("gone.md"), trigger="manual", session_id="s-9")
    _, out, _, files = native(commands, tmp_path, data)
    line = json.loads(files["data/hooks/log.jsonl"].decode().splitlines()[-1])
    assert out and (line["hook"], line["trigger"], line["session"]) == (
        "post-compact",
        "manual",
        "s-9",
    )
    assert line["mismatches"] == 1 and line["marker"] is True


@POSIX
def test_a_sandboxed_hook_call_is_answered_natively(commands, tmp_path):
    native(commands, tmp_path, hooks.summary("x"), env={"MEM_SANDBOX": "1"})


def test_a_sandboxed_call_without_hook_is_answered_natively(commands, tmp_path):
    native(commands, tmp_path, None, env={"MEM_SANDBOX": "1"}, args=("compact-log",))


@pytest.mark.parametrize(
    "data", [hooks.summary(hooks.block("gone.md")), None], ids=["summary", "none"]
)
@pytest.mark.parametrize(
    "gone",
    # the gone folder is made with `/bin/sh`, and Windows cannot delete the current folder of a running process
    [False, pytest.param(True, marks=POSIX)],
    ids=["here", "gone-cwd"],
)
def test_without_hook_it_reads_nothing_prints_nothing_and_logs_nothing(
    data, gone, commands, tmp_path
):
    kw = {"args": ("compact-log",), "gone_cwd": gone}
    _, out, err, files = native(commands, tmp_path, data, **kw)
    assert (out, err) == (b"", "")
    assert files == hooks.untouched(tmp_path / "fresh")
    code, *_ = side(commands["lone"], tmp_path / "held", data, hold=True, **kw)
    assert code == 0


@POSIX
@pytest.mark.parametrize(
    "raw",
    [
        b"",
        b"   \n",
        b"not json",
        b'{"compact_summary": "x"',
        b"[1]",
        b"\xef\xbb\xbf{}",
        b"null",
    ],
    ids=["empty", "blank", "text", "truncated", "list", "bom-object", "null"],
)
def test_input_that_is_no_object_is_silent(raw, commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, raw=raw)
    assert out == b"" and "data/hooks/log.jsonl" not in files


@POSIX
def test_a_bom_is_not_dropped_as_the_hook_drops_it(commands, tmp_path):
    raw = b"\xef\xbb\xbf" + json.dumps(hooks.summary("no block")).encode()
    _, out, _, files = native(commands, tmp_path, raw=raw)  # Python's json refuses the BOM: silent
    assert out == b"" and "data/hooks/log.jsonl" not in files


@POSIX
def test_crlf_between_the_tokens_is_read_as_python_reads_it(commands, tmp_path):
    raw = b'{\r\n"compact_summary": "no block"\r\n}'
    _, out, _, files = native(commands, tmp_path, raw=raw)
    assert out.startswith(b"The summary has no handoff block") and "data/hooks/log.jsonl" in files


@POSIX
def test_the_root_option_before_the_command_is_native(commands, tmp_path):
    args = ("--root", "somewhere", *COMMAND)
    _, out, _, _ = native(commands, tmp_path, hooks.summary("x"), args=args)
    assert out.startswith(b"The summary has no handoff block")


@POSIX
@POSIX
def test_input_that_is_not_ascii_is_read_natively_in_a_c_locale(commands, tmp_path):
    """Python turns its UTF-8 mode on there, so the input is read as UTF-8 whatever the locale says."""
    raw = json.dumps(hooks.summary("caf\u00e9"), ensure_ascii=False).encode()
    env = {"PYTHONUTF8": None, "LC_ALL": "C", "LANG": None, "PYTHONCOERCECLOCALE": "0"}
    native(commands, tmp_path, raw=raw, env=env)


@pytest.mark.parametrize("value", ["", "1", "2"])
def test_a_protocol_python_serves_runs_native(value, commands, tmp_path):
    native(commands, tmp_path, hooks.summary("x"), env={"MEM_REQUIRE_PROTOCOL": value})


@POSIX
def test_the_hook_log_falls_back_to_the_home_state_folder(commands, tmp_path):
    env: dict[str, str | None] = {"MEM_DATA": None}
    files = native(commands, tmp_path, hooks.summary("x"), env=env)[3]
    assert any(name.endswith("agent-memory/hooks/log.jsonl") for name in files)


@POSIX
def test_a_data_folder_that_cannot_be_written_changes_nothing(commands, tmp_path):
    def blocked(root: Path, command: list[str]) -> Result:
        hooks.project(root)
        (root / "data").rmdir()
        (root / "data").write_text("a file\n", newline="\n")
        raw = json.dumps(hooks.summary("x", cwd=str(root / "proj"))).encode()
        done = subprocess.run(
            [*command, *COMMAND],
            input=raw,
            env=hooks.environment(root, {}),
            cwd=root / "home",
            capture_output=True,
            timeout=120,
            check=False,
        )
        return done.returncode, done.stdout, done.stderr.decode(), hooks.snapshot(root)

    assert blocked(tmp_path / "lone", commands["lone"]) == blocked(
        tmp_path / "python", commands["python"]
    )


# What the binary hands to Python: `before` is true when it decides before standard input is read.
DEFERRED: dict[str, tuple[Any, dict[str, Any], bool]] = {
    "ambiguous-option": (hooks.summary("x"), {"args": ("compact-log", "--h")}, True),
    "unknown-option": (hooks.summary("x"), {"args": ("compact-log", "--bogus")}, True),
    "stray-word": (hooks.summary("x"), {"args": ("compact-log", "--hook", "extra")}, True),
    "equals-form": (hooks.summary("x"), {"args": ("compact-log", "--hook=1")}, True),
    "double-dash": (hooks.summary("x"), {"args": ("compact-log", "--")}, True),
    "root-is-an-option": (hooks.summary("x"), {"args": ("--root", "-x", *COMMAND)}, True),
    "non-utf8-input": (None, {"raw": b'{"compact_summary": "\xff"}'}, False),
}


@POSIX
def test_a_gone_current_folder_does_not_matter_when_the_payload_names_the_project(
    commands, tmp_path
):
    _, _, _, files = native(
        commands, tmp_path, hooks.summary(hooks.block("exists.md")), gone_cwd=True
    )
    assert any(name.endswith("log.jsonl") for name in files)


@POSIX
def test_a_gone_current_folder_and_no_project_in_the_payload_is_silent_and_logs_nothing(
    commands, tmp_path
):
    data = hooks.summary(hooks.block("exists.md"))
    _, out, err, files = native(commands, tmp_path, data, cwd="/nowhere", gone_cwd=True)
    assert (out, err) == (b"", "")
    assert files == hooks.untouched(tmp_path / "fresh")


@POSIX
@pytest.mark.parametrize("case", DEFERRED, ids=list(DEFERRED))
def test_what_the_binary_cannot_match_is_python_s_with_nothing_written(case, commands, tmp_path):
    data, kw, _ = DEFERRED[case]
    line = kw.get("args", COMMAND)
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    beside = side(commands["rust"], tmp_path / "rust", data, **kw)
    assert_same_outcome(line, beside, expected)
    assert beside[3] == expected[3]
    code, out, err, files = side(commands["lone"], tmp_path / "lone", data, **kw)
    assert handed_over(line, code, err)
    assert code == 0 or out == b""
    assert not any(name.endswith("log.jsonl") for name in files)
    assert files == hooks.untouched(tmp_path / "fresh")


@POSIX
@pytest.mark.parametrize("case", [*hooks.PREFLIGHT, "no-hook-protocol"])
def test_a_refused_protocol_or_clock_pin_is_answered_natively_before_stdin_is_read(
    case, commands, tmp_path
):
    data, kw, _ = hooks.PREFLIGHT.get(
        case, (None, {"env": {"MEM_REQUIRE_PROTOCOL": "3"}, "args": ("compact-log",)}, True)
    )
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert expected[0] in {2, 78}
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    held = side(commands["lone"], tmp_path / "held", data, hold=True, **kw)
    assert held[:3] == expected[:3]
    assert not any(name.endswith("log.jsonl") for name in expected[3])


@POSIX
@pytest.mark.parametrize("case", [c for c, v in DEFERRED.items() if v[2]])
def test_a_call_decided_before_stdin_is_read_does_not_read_it(case, commands, tmp_path):
    data, kw, _ = DEFERRED[case]
    code, out, err, _ = side(commands["lone"], tmp_path / "lone", data, hold=True, **kw)
    assert handed_over(kw.get("args", COMMAND), code, err)
    assert code == 0 or out == b""


@pytest.mark.parametrize("flag", ["-h", "--help"])
def test_help_is_answered_by_the_binary(flag, commands, tmp_path):
    out = subprocess.run(
        [*commands["lone"], "compact-log", flag],
        env=hooks.environment(tmp_path, {}),
        capture_output=True,
        timeout=120,
        check=False,
    )
    assert out.returncode == 0 and b"--hook" in out.stdout and out.stderr == b""


@POSIX
def test_a_root_whose_home_cannot_be_expanded_is_python_s(commands, tmp_path):
    kw = {"args": ("--root", "~nosuchuser/x", *COMMAND), "env": {"HOME": None}}
    code, out, err, files = side(commands["lone"], tmp_path / "lone", hooks.summary("x"), **kw)
    assert code != 0 and out == b"" and "mem-py" in err
    assert files == hooks.untouched(tmp_path / "fresh")


@WINDOWS
def test_the_hook_check_goes_to_python_before_stdin_is_read_and_writes_nothing(commands, tmp_path):
    data = hooks.summary(hooks.block("exists.md"))
    expected = side(commands["python"], tmp_path / "python", data)
    assert side(commands["rust"], tmp_path / "rust", data) == expected
    code, out, err, files = side(commands["lone"], tmp_path / "lone", data, hold=True)
    assert code != 0 and out == b"" and "mem-py" in err
    assert files == hooks.untouched(tmp_path / "fresh")
