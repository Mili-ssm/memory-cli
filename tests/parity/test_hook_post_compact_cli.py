"""The native `mem hook post-compact` (Task 11d part 2a of the Rust port plan) against Python's.

Each case builds one project (a `.git` folder, a plan file) and a data folder afresh for each side, feeds the hook
input on standard input, and compares exit code, stdout bytes, stderr and every file left behind (the hook log's clock
and duration blanked). Python runs the case; the lone binary (no `mem-py` beside it) must give the same answer by
itself, so an unexpected hand-over fails. The cases the binary cannot match (a character class only Python knows, JSON
only Python reads, a plan name with a NUL) are forwarded after standard input is read: with `mem-py` beside the
binary they equal Python; alone they fail on the missing launcher and write nothing. Skipped on Windows, where
every hook call goes to Python.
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

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(
        os.name == "nt", reason="the binary hands every Windows hook call to Python"
    ),
]

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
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
    """`root/proj` with a `.git` folder, `exists.md`, `docs/plan.md` and an empty `sub/`; `root/home` is the cwd."""
    if root.exists():
        shutil.rmtree(root)
    for folder in ("home", "proj/.git", "proj/docs", "proj/sub", "data"):
        (root / folder).mkdir(parents=True)
    for name in ("exists.md", "docs/plan.md"):
        (root / "proj" / name).write_text("plan\n", newline="\n")
    return root / "proj"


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
    return {
        p.relative_to(root).as_posix(): re.sub(
            rb'"(t|ms)": ("[^"]*"|\d+)', rb'"\1": 0', p.read_bytes()
        )
        for p in sorted(root.rglob("*"))
        if p.is_file()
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
) -> Result:
    """One run on a fresh project; `data` is the hook JSON (its `cwd` `<proj>` names the project), `raw` the bytes."""
    proj = project(root)
    if raw is None:
        shaped = (
            {**data, "cwd": cwd.replace("<proj>", str(proj))} if isinstance(data, dict) else data
        )
        raw = json.dumps(shaped).encode()
    done = subprocess.run(
        [*command, "hook", *args],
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


def test_a_bom_before_the_object_is_dropped(post_commands, tmp_path):
    raw = b"\xef\xbb\xbf" + json.dumps(summary("no block")).encode()
    _, out, _, files = native(post_commands, tmp_path, raw=raw)
    assert out.startswith(b"The summary has no handoff block") and "data/hooks/log.jsonl" in files


@pytest.mark.parametrize("host", [[], ["--host", "claude"], ["--host=codex"]])
def test_either_host_runs_it(host, post_commands, tmp_path):
    out = native(post_commands, tmp_path, summary("x"), args=("post-compact", *host))[1]
    assert out.startswith(b"The summary has no handoff block")


@pytest.mark.parametrize("value", ["", "1", "2", " 2", "+2", "02", "0_2", "2\t"])
def test_a_protocol_python_serves_runs_native(value, post_commands, tmp_path):
    native(post_commands, tmp_path, summary("x"), env={"MEM_REQUIRE_PROTOCOL": value})


def test_the_hook_log_falls_back_to_the_home_state_folder(post_commands, tmp_path):
    env: dict[str, str | None] = {"MEM_DATA": None}
    files = native(post_commands, tmp_path, summary("x"), env=env)[3]
    assert any(name.endswith("agent-memory/hooks/log.jsonl") for name in files)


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
        return done.returncode, done.stdout, done.stderr.decode(), {}

    assert blocked(tmp_path / "lone", post_commands["lone"]) == blocked(
        tmp_path / "python", post_commands["python"]
    )


FORWARDED = {
    "unknown-word-class-after-md": summary(block("plan.mdא")),
    "unknown-word-class-after-none": summary("not yet recorded: noneא\n"),
    "nul-in-plan": summary(block("a\x00.md")),
    "json-nan": {"compact_summary": "x", "n": float("nan")},
}


@pytest.mark.parametrize("case", FORWARDED, ids=list(FORWARDED))
def test_what_the_binary_cannot_match_is_forwarded_with_nothing_written(
    case, post_commands, tmp_path
):
    data = FORWARDED[case]
    expected = side(post_commands["python"], tmp_path / "python", data)
    assert side(post_commands["rust"], tmp_path / "rust", data) == expected
    code, out, err, files = side(post_commands["lone"], tmp_path / "lone", data)
    assert code != 0 and out == b""
    assert "mem-py" in err
    assert not any(name.endswith("log.jsonl") for name in files)


REFUSED = {
    "three": {"MEM_REQUIRE_PROTOCOL": "3"},
    "text": {"MEM_REQUIRE_PROTOCOL": "x"},
    "sandbox": {"MEM_SANDBOX": "1"},
    "bad-clock-pin": {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "tomorrow"},
}


@pytest.mark.parametrize("case", REFUSED, ids=list(REFUSED))
def test_an_environment_python_refuses_goes_to_python_before_stdin_is_read(
    case, post_commands, tmp_path
):
    kw: dict[str, Any] = {"env": REFUSED[case]}
    expected = side(post_commands["python"], tmp_path / "python", summary("x"), **kw)
    assert side(post_commands["rust"], tmp_path / "rust", summary("x"), **kw) == expected
    code, out, err, files = side(post_commands["lone"], tmp_path / "lone", summary("x"), **kw)
    assert code != 0 and out == b"" and "mem-py" in err
    assert not any(name.endswith("log.jsonl") for name in files)


@pytest.mark.parametrize("args", [("post-compact", "--host", "other"), ("post-compact", "--host")])
def test_a_bad_host_goes_to_python(args, post_commands, tmp_path):
    expected = side(post_commands["python"], tmp_path / "python", summary("x"), args=args)
    assert side(post_commands["rust"], tmp_path / "rust", summary("x"), args=args) == expected
    assert "mem-py" in side(post_commands["lone"], tmp_path / "lone", summary("x"), args=args)[2]
