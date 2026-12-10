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
import re
import shutil
import subprocess
import sysconfig
from pathlib import Path
from typing import Any

import pytest

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows hook call to Python"
)
WINDOWS = pytest.mark.skipif(os.name != "nt", reason="the hand-over of every call is Windows-only")

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
HELD_LIMIT = 1.5  # under the hook's own 2 s standard-input deadline: a call that reads first cannot end in time
Result = tuple[int, bytes, str, dict[str, bytes]]
BLOCK = "HANDOFF\ntask: t\nstate: s\nnext: n\nverified: v\nunverified: u\nplan: {plan}\n"


@pytest.fixture(scope="module")
def post_commands(mem_binary, tmp_path_factory):
    """The binary beside its `mem-py` (as an install has it), the lone one, and Python's launcher."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("post-bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    shutil.copy2(LAUNCHER, bin_dir)
    lone_dir = tmp_path_factory.mktemp("post-lone")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


def project(root: Path) -> Path:
    """`root/proj` with a `.git` folder, `exists.md`, `docs/plan.md`, an empty `sub/` and a folder named `docs.md`;
    `root/home` is the cwd."""
    if root.exists():
        shutil.rmtree(root)
    for folder in ("home", "proj/.git", "proj/docs", "proj/docs.md", "proj/sub", "data"):
        (root / folder).mkdir(parents=True)
    for name in ("exists.md", "docs/plan.md"):
        (root / "proj" / name).write_text("plan\n", newline="\n")
    return root / "proj"


def untouched(root: Path) -> dict[str, bytes]:
    """The snapshot of a project nothing has run in."""
    project(root)
    return snapshot(root)


def environment(root: Path, extra: dict[str, str | None]) -> dict[str, str]:
    foreign = ("MEM_", "CLAUDE", "CODEX", "PLUGIN_", "EVAL_", "XDG_", "HOME", "LOCALAPPDATA")
    env = {k: v for k, v in os.environ.items() if not k.startswith(foreign)}
    env |= {"HOME": str(root / "home"), "MEM_DATA": str(root / "data"), "PYTHONUTF8": "1"}
    for name, value in extra.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def snapshot(root: Path) -> dict[str, bytes]:
    """Every file (its bytes) and folder (`b"<folder>"`) under `root`; only the hook log's clock and duration, which
    no run repeats, are blanked."""
    return {
        p.relative_to(root).as_posix(): re.sub(
            rb'"(t|ms)": ("[^"]*"|\d+)', rb'"\1": 0', p.read_bytes()
        )
        if p.is_file() and p.name == "log.jsonl" and p.parent.name == "hooks"
        else p.read_bytes()
        if p.is_file()
        else b"<folder>"
        for p in sorted(root.rglob("*"))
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


def summary(text: str, **more: object) -> dict[str, object]:
    return {"compact_summary": text, **more}


def block(plan: str, extra: str = "") -> str:
    return extra + BLOCK.format(plan=plan)


NATIVE = {
    "complete-block": summary(block("no plan"), trigger="auto", session_id="s-1"),
    "no-block": summary("done"),
    "marker-only": summary("## Handoff\n"),
    "existing-plan": summary(block("exists.md")),
    "existing-plan-in-folder": summary(block("`docs/plan.md`, then more")),
    "existing-plan-from-sub": summary(block("exists.md"), cwd="<proj>/sub"),
    "quoted-plan": summary(block("'exists.md'")),
    "missing-plan": summary(block("missing.md")),
    "missing-plan-long-name": summary(block("x" * 90 + ".md")),
    "plan-outside-project": summary(block("/nowhere/at/all.md")),
    "plan-climbs-out": summary(block("../outside.md")),
    "plan-is-a-folder": summary(block("docs.md"), cwd="<proj>"),
    "plan-url": summary(block("https://example.com/plan.md")),
    "plan-uppercase": summary(block("PLAN.MD")),
    "plan-not-markdown": summary(block("plan.mdx")),
    "plan-placeholder": summary(block("<the plan path>")),
    "unrecorded-items": summary("not yet recorded:\n- a\n- b\n\n" + block("no plan")),
    "unrecorded-one": summary("Not yet recorded: a decision\n" + block("no plan")),
    "unrecorded-none": summary("not yet recorded: none (all recorded)\n" + block("no plan")),
    "unrecorded-with-missing-plan": summary("not yet recorded: x\n" + block("gone.md")),
    "fields-spelled-loosely": summary(
        "**Handoff**\n- **Task**: a\n> NEXT : b\n  plan:** exists.md"
    ),
    "template-echo": summary("HANDOFF\ntask: <the task in progress, in one sentence>\n"),
    "crlf-lines": summary("HANDOFF\r\ntask: a\r\nplan: gone.md\r\n"),
    "unicode-separators": summary("HANDOFF task: a\u0085plan: gone.md\x0bnext: b"),  # ruff: ignore[ambiguous-unicode-character-string] - the characters are the case
    "unicode-text": summary("résumé — café\nHANDOFF\ntask: 中\nplan: café.md"),
    "re-ignorecase-letters": summary("HANDOFF\ntaſk: a\nunverıfied: b\nplan: x.md"),  # ruff: ignore[ambiguous-unicode-character-string] - the characters are the case
    "word-letter-after-md": summary(block("plan.mdé")),
    "symbol-after-md": summary(block("plan.md— gone")),
    "no-summary": {"trigger": "auto"},
    "summary-not-text": {"compact_summary": 3},
    "summary-null": {"compact_summary": None},
    "empty-summary": summary(""),
    "unknown-trigger-and-session": summary("x", trigger="sometimes", session_id="bad id"),
    "long-session-id": summary("x", session_id="a" * 65),
    "payload-is-a-list": [1, 2],
    "project-folder-missing": summary(block("exists.md"), cwd="/no/such/folder/here"),
}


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


GONE = {"gone_cwd": True}
# What the binary hands to Python: `before` is true when it decides before standard input is read.
DEFERRED: dict[str, tuple[Any, dict[str, Any], bool]] = {
    "unknown-word-class-after-md": (summary(block("plan.mdא")), {}, False),
    "unknown-word-class-after-none": (summary("not yet recorded: noneא\n"), {}, False),
    "nul-in-plan": (summary(block("a\x00.md")), {}, False),
    "json-nan": ({"compact_summary": "x", "n": float("nan")}, {}, False),
    "protocol-three": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "3"}}, True),
    "protocol-text": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "x"}}, True),
    "protocol-zeros": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "00"}}, True),
    "protocol-underscore": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "1_0"}}, True),
    "protocol-negative": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "-2"}}, True),
    "sandbox": (summary("x"), {"env": {"MEM_SANDBOX": "1"}}, True),
    "bad-clock-pin": (
        summary("x"),
        {"env": {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "tomorrow"}},
        True,
    ),
    "host-other": (summary("x"), {"args": ("post-compact", "--host", "other")}, True),
    "host-missing-value": (summary("x"), {"args": ("post-compact", "--host")}, True),
    "gone-cwd": (summary(block("exists.md")), GONE, True),
}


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
