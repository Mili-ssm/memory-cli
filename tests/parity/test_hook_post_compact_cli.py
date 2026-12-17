"""The native `mem hook post-compact` (Task 11d part 2a of the Rust port plan) against Python's.

Each case builds one project (a `.git` folder, a plan file) and a data folder afresh for each side, feeds the hook
input on standard input, and compares exit code, stdout bytes, stderr and every file left behind (the hook log's clock
and duration blanked). Python runs the case; the lone binary (no `mem-py` beside it) must give the same answer by
itself, so an unexpected hand-over fails. The cases the binary cannot match (a character class only Python knows, JSON
only Python reads, a plan name with a NUL) are forwarded after standard input is read: with `mem-py` beside the
binary they equal Python; alone they fail on the missing launcher and write nothing. On Windows only the test that
names it runs: there every hook call goes to Python before standard input is read.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity.post_compact_world import (
    BAD_HOST,
    DEFERRED,
    HELD_LIMIT,
    NATIVE,
    PREFLIGHT,
    block,
    environment,
    project,
    snapshot,
    summary,
    untouched,
)
from parity.write_cli_world import place_launcher

if TYPE_CHECKING:
    from parity.post_compact_world import Result

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows hook call to Python"
)
WINDOWS = pytest.mark.skipif(os.name != "nt", reason="the hand-over of every call is Windows-only")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")


@pytest.fixture(scope="module")
def post_commands(mem_binary, tmp_path_factory):
    """The binary beside its `mem-py` (as an install has it), the lone one, and Python's launcher."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("post-bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("post-lone")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    data: object,
    *,
    cwd: str = "<proj>",
    raw: bytes | None = None,
    env: dict[str, str | None] | None = None,
    args: tuple[str, ...] = ("post-compact",),
    gone_cwd: bool = False,
    hold: bool = False,
) -> Result:
    """One run on a fresh project; `data` is the hook JSON (its `cwd` `<proj>` names the project), `raw` the bytes.
    `gone_cwd` runs in a current folder that has been removed; `hold` leaves standard input open with nothing written
    (the run must end within `HELD_LIMIT`: a call that reads it first waits out the hook's deadline and fails)."""
    proj = project(root)
    if raw is None:
        shaped = (
            {**data, "cwd": cwd.replace("<proj>", str(proj))} if isinstance(data, dict) else data
        )
        raw = json.dumps(shaped).encode()
    full = [*command, "hook", *args]
    if gone_cwd:
        script = '/bin/mkdir "$0/home/gone" && cd "$0/home/gone" && /bin/rmdir ../gone && exec "$@"'
        full = ["/bin/sh", "-c", script, str(root), *full]
    if hold:
        child = subprocess.Popen(
            full,
            env=environment(root, env or {}),
            cwd=root / "home",
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            child.wait(timeout=HELD_LIMIT)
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
        return child.returncode, out, err.decode("utf-8", "replace"), snapshot(root)
    done = subprocess.run(
        full,
        input=raw,
        env=environment(root, env or {}),
        cwd=root / "home",
        capture_output=True,
        timeout=120,
        check=False,
    )
    return done.returncode, done.stdout, done.stderr.decode("utf-8", "replace"), snapshot(root)


def native(commands, tmp_path: Path, data: object = None, **kw) -> Result:
    """Python and the lone binary agree, and the lone binary was never handed over."""
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    assert expected[0] == 0
    return expected


@POSIX
@pytest.mark.parametrize("case", NATIVE, ids=list(NATIVE))
def test_post_compact_is_native_and_byte_equal(case, post_commands, tmp_path):
    data = NATIVE[case]
    cwd = data.get("cwd", "<proj>") if isinstance(data, dict) else "<proj>"
    _, out, _, files = native(post_commands, tmp_path, data, cwd=cwd)
    if case == "missing-plan":
        assert out.startswith(b"The handoff names a plan file that does not exist: missing.md.")
    if case in {"no-summary", "summary-not-text"}:
        assert (out, "data/hooks/log.jsonl" in files) == (b"", False)
    if case == "complete-block":
        assert out == b"" and b'"hook": "post-compact"' in files["data/hooks/log.jsonl"]


@POSIX
@pytest.mark.parametrize("case", ["complete-block", "missing-plan"])
def test_a_sandboxed_session_runs_it_natively(case, post_commands, tmp_path):
    """The sandbox does not defer any more (it was a `DEFERRED` case): the log file the handler writes is compared too,
    and the lone binary wrote it."""
    _, out, _, files = native(post_commands, tmp_path, NATIVE[case], env={"MEM_SANDBOX": "1"})
    assert b'"hook": "post-compact"' in files["data/hooks/log.jsonl"]
    if case == "missing-plan":
        assert out.startswith(b"The handoff names a plan file that does not exist")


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
        b"\xff\xfe",
    ],
    ids=["empty", "blank", "text", "truncated", "list", "bom-object", "binary"],
)
def test_input_that_is_no_object_is_silent(raw, post_commands, tmp_path):
    _, out, _, files = native(post_commands, tmp_path, raw=raw)
    assert out == b"" and "data/hooks/log.jsonl" not in files


@POSIX
def test_a_bom_before_the_object_is_dropped(post_commands, tmp_path):
    raw = b"\xef\xbb\xbf" + json.dumps(summary("no block")).encode()
    _, out, _, files = native(post_commands, tmp_path, raw=raw)
    assert out.startswith(b"The summary has no handoff block") and "data/hooks/log.jsonl" in files


@POSIX
@pytest.mark.parametrize("host", [[], ["--host", "claude"], ["--host=codex"]])
def test_either_host_runs_it(host, post_commands, tmp_path):
    out = native(post_commands, tmp_path, summary("x"), args=("post-compact", *host))[1]
    assert out.startswith(b"The summary has no handoff block")


@POSIX
@pytest.mark.parametrize("value", ["", "1", "2", " 2", "+2", "02", "0_2", "2\t"])
def test_a_protocol_python_serves_runs_native(value, post_commands, tmp_path):
    native(post_commands, tmp_path, summary("x"), env={"MEM_REQUIRE_PROTOCOL": value})


@POSIX
def test_the_hook_log_falls_back_to_the_home_state_folder(post_commands, tmp_path):
    env: dict[str, str | None] = {"MEM_DATA": None}
    files = native(post_commands, tmp_path, summary("x"), env=env)[3]
    assert any(name.endswith("agent-memory/hooks/log.jsonl") for name in files)


@POSIX
def test_a_data_folder_that_cannot_be_written_changes_nothing(post_commands, tmp_path):
    def blocked(root: Path, command: list[str]) -> Result:
        project(root)
        (root / "data").rmdir()
        (root / "data").write_text("a file\n", newline="\n")
        raw = json.dumps(summary("x", cwd=str(root / "proj"))).encode()
        done = subprocess.run(
            [*command, "hook", "post-compact"],
            input=raw,
            env=environment(root, {}),
            cwd=root / "home",
            capture_output=True,
            timeout=120,
            check=False,
        )
        return done.returncode, done.stdout, done.stderr.decode(), snapshot(root)

    assert blocked(tmp_path / "lone", post_commands["lone"]) == blocked(
        tmp_path / "python", post_commands["python"]
    )


@POSIX
@pytest.mark.parametrize("case", DEFERRED, ids=list(DEFERRED))
def test_what_the_binary_cannot_match_is_python_s_with_nothing_written(
    case, post_commands, tmp_path
):
    data, kw, _ = DEFERRED[case]
    expected = side(post_commands["python"], tmp_path / "python", data, **kw)
    assert side(post_commands["rust"], tmp_path / "rust", data, **kw) == expected
    code, out, err, files = side(post_commands["lone"], tmp_path / "lone", data, **kw)
    assert code != 0 and out == b""
    assert "mem-py" in err
    assert not any(name.endswith("log.jsonl") for name in files)
    assert files == untouched(tmp_path / "fresh")


@POSIX
def test_a_gone_current_folder_does_not_matter_when_the_payload_names_the_project(
    post_commands, tmp_path
):
    code, out, err, files = native(
        post_commands, tmp_path, summary(block("exists.md")), gone_cwd=True
    )
    assert (code, out, err) == (0, b"", "")  # the block checks out: nothing printed
    assert any(name.endswith("log.jsonl") for name in files)  # but the hook ran and logged it


@POSIX
def test_a_gone_current_folder_and_no_project_in_the_payload_is_a_hook_line_and_nothing_else(
    post_commands, tmp_path
):
    data = summary(block("exists.md"))
    python = side(post_commands["python"], tmp_path / "python", data, cwd="/nowhere", gone_cwd=True)
    lone = side(post_commands["lone"], tmp_path / "lone", data, cwd="/nowhere", gone_cwd=True)
    assert lone[:2] == python[:2] == (0, b"")  # a hook never fails the host
    assert lone[2].startswith("memory: hook: post-compact: ")
    assert python[2].startswith("memory: hook: post-compact: ")
    assert lone[3] == python[3] == untouched(tmp_path / "fresh")


@POSIX
@pytest.mark.parametrize("case", BAD_HOST, ids=list(BAD_HOST))
def test_a_bad_host_is_refused_natively_before_stdin_with_nothing_written(
    case, post_commands, tmp_path
):
    data, kw = summary("x"), {"args": BAD_HOST[case]}
    expected = side(post_commands["python"], tmp_path / "python", data, **kw)
    assert expected[:3] == (
        0,
        b"",
        "memory: hook: --host takes claude or codex\n".replace("\n", os.linesep),
    )
    assert side(post_commands["lone"], tmp_path / "lone", data, **kw) == expected
    held = side(post_commands["lone"], tmp_path / "held", data, hold=True, **kw)
    assert held[:3] == expected[:3]
    assert expected[3] == untouched(tmp_path / "fresh")


@POSIX
@pytest.mark.parametrize("case", PREFLIGHT, ids=list(PREFLIGHT))
def test_a_refused_protocol_or_clock_pin_is_answered_natively_before_stdin_is_read(
    case, post_commands, tmp_path
):
    data, kw, _ = PREFLIGHT[case]
    expected = side(post_commands["python"], tmp_path / "python", data, **kw)
    assert expected[0] in {2, 78}
    assert side(post_commands["lone"], tmp_path / "lone", data, **kw) == expected
    held = side(post_commands["lone"], tmp_path / "held", data, hold=True, **kw)
    assert held[:3] == expected[:3]
    assert not any(name.endswith("log.jsonl") for name in expected[3])


@POSIX
@pytest.mark.parametrize("case", [c for c, v in DEFERRED.items() if v[2]])
def test_a_call_decided_before_stdin_is_read_does_not_read_it(case, post_commands, tmp_path):
    data, kw, _ = DEFERRED[case]
    code, out, err, _ = side(post_commands["lone"], tmp_path / "lone", data, hold=True, **kw)
    assert code != 0 and out == b"" and "mem-py" in err


@WINDOWS
def test_every_call_goes_to_python_before_stdin_is_read_and_writes_nothing(post_commands, tmp_path):
    data = summary(block("exists.md"))
    expected = side(post_commands["python"], tmp_path / "python", data)
    assert side(post_commands["rust"], tmp_path / "rust", data) == expected
    code, out, err, files = side(post_commands["lone"], tmp_path / "lone", data, hold=True)
    assert code != 0 and out == b"" and "mem-py" in err
    assert files == untouched(tmp_path / "fresh")
