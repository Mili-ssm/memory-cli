"""The native `mem signal` (Task 12 of the Rust port plan) against Python's.

Python runs each case on a fresh world (a project with a `.memory/` folder, a global folder, a data folder); the lone
binary (no `mem-py` beside it) must give the same stdout, stderr, exit code and files, the hook log line included (its
clock and duration blanked), so an unexpected hand-over fails. What the binary leaves to Python runs with `mem-py`
beside it equal to Python, and alone it writes nothing: files and folders are compared with a fresh world.
"""

from __future__ import annotations

import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from parity import matching_store as store
from parity import post_compact_world as world
from parity.usage_parity import assert_same_outcome, handed_over
from parity.write_cli_world import LAUNCHER

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows hook call to Python"
)
Result = world.Result
HOOK = ("signal", "--hook")
LONG = "long-handle-" + "a" * 28
HUGE = "huge-handle-" + "b" * 200
CLAIMS = {
    "retry-keys": "Retries need idempotency keys on every payment call",
    "cache-order": "Cache flush order matters for shard rebuilds",
    "half-hit": "Alpha omega kiln glaze",
    "named-already": "Vault watch zone yield",
    "ended": "Hash batch watch lock",
    "refuted": "Zone token route queue",
}
PROJECT: dict[str, dict[str, object]] = {
    **{handle: {"claim": claim} for handle, claim in CLAIMS.items()},
    "ended": {"claim": CLAIMS["ended"], "valid_until": store.day(-1)},
    "refuted": {"claim": CLAIMS["refuted"], "status": "refuted", "refuted": store.day(-2)},
    HUGE: {"claim": "Mango papaya guava lychee"},
    "caf\u00e9-keys": {"claim": "Zebra quokka narwhal ibex"},
    **{
        f"{LONG}{n}": {"claim": "Spill probe stream hash route trace"} for n in range(4)
    },  # four strong names of 41 characters: the block drops one to fit
}
GLOBAL: dict[str, dict[str, object]] = {
    "g-queue-spill": {"claim": "Queue spill needs bounded batches in streams"},
    "g-quarantined": {
        "claim": "Trace merge parse shard",
        "origin": "transcript",
        "sources": ["session s1"],
    },
}
STRONG_BRIEF = (
    "Review how retries need idempotency keys on every payment call, the cache flush order for shard rebuilds, "
    "and queue spill with bounded batches in streams. Alpha omega only."
)
BRIEFS = {
    "strong-and-possible": STRONG_BRIEF,
    "possible-only": "Please look at alpha omega.",
    "no-match": "Nothing about the stored memories is in this brief.",
    "named-handle": "retries need idempotency keys on every payment call; vault watch zone yield m:named-already",
    "handle-inside-a-word": "retries need idempotency keys on every payment call; vault watch zone yield xnamed-alreadyx",
    "trim-floor": "Mango papaya guava lychee are all on the list.",
    "trim": "Check spill probe stream hash route trace in the pipeline.",
    "quarantined-only": "Trace merge parse shard in the pipeline.",
    "ended-and-refuted": "Hash batch watch lock, and zone token route queue.",
    "accents-and-emoji": "Café \U0001f600: retries need idempotency keys on every payment call — done",
    "greek-beside-handle": "retries need idempotency keys on every payment call \N{GREEK SMALL LETTER ALPHA}named-already",
    "crlf-lines": "retries need\r\nidempotency keys\r\non every payment call\r\n",
    "blank": "  \n\t ",
}


def hook_input(brief: Any, cwd: str = "<proj>", **tool: Any) -> dict[str, Any]:
    return {
        "tool_name": "Agent",
        "cwd": cwd,
        "tool_input": {"description": "d", "prompt": brief, "subagent_type": "Explore", **tool},
    }


HOOKS: dict[str, Any] = {
    **{name: hook_input(brief) for name, brief in BRIEFS.items()},
    "not-an-agent-call": {**hook_input(STRONG_BRIEF), "tool_name": "Bash"},
    "tool-input-is-text": {**hook_input(STRONG_BRIEF), "tool_input": STRONG_BRIEF},
    "prompt-is-a-number": hook_input(3),
    "no-prompt": {"tool_name": "Agent", "tool_input": {"description": "d"}},
    "no-subagent-type": hook_input(STRONG_BRIEF, subagent_type=None),
    "subagent-type-is-a-number": hook_input(STRONG_BRIEF, subagent_type=7),
    "other-tool-input-values": hook_input(
        STRONG_BRIEF,
        subagent_type="Exploré",
        flag=True,
        count=2**70,
        ratio=1.5,
        nested={"a": [None, "\U0001f600", {}], "b": []},
    ),
    "cwd-is-missing": {k: v for k, v in hook_input(STRONG_BRIEF).items() if k != "cwd"},
    "cwd-is-not-a-folder": hook_input(STRONG_BRIEF, cwd="/no/such/folder/here"),
    "payload-is-a-list": [1, 2],
    "cwd-with-a-trailing-slash": hook_input(STRONG_BRIEF, cwd="<proj>/"),
    "cwd-with-a-dot": hook_input(STRONG_BRIEF, cwd="<proj>/./sub"),
    "unknown-word-class-beside-handle": hook_input(
        "vault watch zone yield \N{HEBREW LETTER ALEF}named-already"
    ),
    "unknown-word-class-after-handle": hook_input(
        "vault watch zone yield named-already\N{HEBREW LETTER ALEF}"
    ),
}
RAW_HOOKS = {
    "empty": b"",
    "not-json": b"not json",
    "truncated": b'{"tool_name": "Agent"',
    "bom-object": b"\xef\xbb\xbf" + json.dumps(hook_input(STRONG_BRIEF)).encode(),
    "repeated-keys": (
        b'{"tool_name": "Agent", "cwd": "<proj>", "tool_input": {"prompt": "x", "prompt": "'
        + STRONG_BRIEF.encode()
        + b'", "subagent_type": "A", "subagent_type": "B"}}'
    ),
    "json-nan": b'{"tool_name": "Agent", "n": NaN, "tool_input": {"prompt": "x"}}',
    "whitespace-around": b" \r\n" + json.dumps(hook_input(STRONG_BRIEF)).encode() + b"\r\n\t ",
}


def make_world(root: Path) -> Path:
    """`root/proj` with its `.memory/` folder, `root/global` and the empty `root/data`; `root/home` is the cwd."""
    proj = world.project(root)
    for folder, memories in ((proj / ".memory", PROJECT), (root / "global", GLOBAL)):
        folder.mkdir()
        for handle, fields in memories.items():
            store.write_memory(folder, handle, fields)
    return proj


def environment(root: Path, extra: dict[str, str | None], scope: str) -> dict[str, str]:
    env: dict[str, str | None] = {
        "MEM_TODAY": store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_PROJECT": str(root / "proj"),
        "MEM_MEMORIES": str(root / "global"),
    }
    if scope == "global-only":
        env["MEM_PROJECT"] = None
    if scope == "project-only":
        env["MEM_MEMORIES"] = str(root / "nowhere")
    return world.environment(root, env | extra)


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    root: Path,
    data: object,
    *,
    args: tuple[str, ...] = HOOK,
    scope: str = "both",
    env: dict[str, str | None] | None = None,
    raw: bytes | None = None,
    gone_cwd: bool = False,
) -> Result:
    """One run on a fresh world; `data` is the hook JSON (a string is the brief of a call without `--hook`), `raw`
    the bytes. `<proj>` in the JSON names the project."""
    proj = make_world(root)
    if raw is None:
        raw = (data if isinstance(data, str) else json.dumps(data)).encode()
    raw = raw.replace(b"<proj>", str(proj).encode())
    full = [*command, *args]
    if gone_cwd:
        script = '/bin/mkdir "$0/home/gone" && cd "$0/home/gone" && /bin/rmdir ../gone && exec "$@"'
        full = ["/bin/sh", "-c", script, str(root), *full]
    done = subprocess.run(
        full,
        input=raw,
        env=environment(root, env or {}, scope),
        cwd=root / "home",
        capture_output=True,
        timeout=120,
        check=False,
    )
    return (
        done.returncode,
        done.stdout,
        done.stderr.decode("utf-8", "replace"),
        world.snapshot(root),
    )


@pytest.fixture(scope="module")
def commands(lone, beside) -> dict[str, list[str]]:
    return {"python": [str(LAUNCHER)], "rust": beside, "lone": lone}


def native(commands, tmp_path: Path, data: object = None, **kw) -> Result:
    """Python and the lone binary agree, and the lone binary was never handed over."""
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["lone"], tmp_path / "lone", data, **kw) == expected
    assert expected[0] == 0
    return expected


def log_lines(files: dict[str, bytes]) -> list[dict[str, Any]]:
    return [json.loads(line) for line in files["data/hooks/log.jsonl"].decode().splitlines()]


@POSIX
@pytest.mark.parametrize("scope", ["both", "project-only", "global-only"])
@pytest.mark.parametrize("case", HOOKS, ids=list(HOOKS))
def test_the_hook_is_native_and_byte_equal(case, scope, commands, tmp_path):
    _, out, err, files = native(commands, tmp_path, HOOKS[case], scope=scope)
    assert not err
    data = HOOKS[case]
    tool = data.get("tool_input") if isinstance(data, dict) else None
    brief = tool.get("prompt") if isinstance(tool, dict) else None
    logged = "data/hooks/log.jsonl" in files
    assert logged == (
        isinstance(brief, str) and bool(brief.strip()) and data["tool_name"] == "Agent"
    )
    if out:
        assert isinstance(brief, str)
        updated = json.loads(out)["hookSpecificOutput"]["updatedInput"]
        assert updated["prompt"].startswith(brief + "\n\n[memory] For information")
        assert len(updated["prompt"]) - len(brief) - 2 <= 400 or case == "trim-floor"


@POSIX
def test_strong_matches_are_named_and_possible_ones_counted(commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, HOOKS["strong-and-possible"])
    prompt = json.loads(out)["hookSpecificOutput"]["updatedInput"]["prompt"]
    assert "m:retry-keys m:cache-order m:g-queue-spill" in prompt.replace("\n", " ")
    assert "3 strong, 1 possibly related" in prompt and "half-hit" not in prompt
    line = log_lines(files)[-1]
    assert (line["hook"], line["strong"], line["possible"], line["subagent_type"]) == (
        "signal",
        3,
        1,
        "Explore",
    )
    assert line["words"] == len(STRONG_BRIEF.split())


@POSIX
def test_the_scopes_decide_which_memories_are_searched(commands, tmp_path):
    counts = {}
    for scope in ("both", "project-only", "global-only"):
        files = native(commands, tmp_path / scope, HOOKS["strong-and-possible"], scope=scope)[3]
        counts[scope] = log_lines(files)[-1]["strong"]
    assert counts == {"both": 3, "project-only": 2, "global-only": 1}


@POSIX
def test_quarantined_global_memories_are_left_out(commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, HOOKS["quarantined-only"])
    assert out == b"" and log_lines(files)[-1]["strong"] == 0


@POSIX
def test_long_names_are_trimmed_to_fit_the_limit(commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, HOOKS["trim"])
    block = json.loads(out)["hookSpecificOutput"]["updatedInput"]["prompt"].split("\n\n", 1)[1]
    assert len(block) <= 400 and block.split("\n")[0].count(" m:") == 2
    assert log_lines(files)[-1]["strong"] == 4


@POSIX
def test_a_single_name_stays_even_when_it_does_not_fit(commands, tmp_path):
    _, out, _, _ = native(commands, tmp_path, HOOKS["trim-floor"])
    block = json.loads(out)["hookSpecificOutput"]["updatedInput"]["prompt"].split("\n\n", 1)[1]
    assert len(block) > 400 and block.split("\n")[0].count(" m:") == 1


@POSIX
def test_a_project_found_by_git_is_searched(commands, tmp_path):
    def run(command: list[str], root: Path) -> Result:
        proj = make_world(root)
        (proj / ".git").rmdir()
        subprocess.run(
            ["git", "init", "-q", str(proj)], check=True, env=world.environment(root, {})
        )
        done = subprocess.run(
            [*command, *HOOK],
            input=json.dumps(hook_input(STRONG_BRIEF, cwd=str(proj / "sub"))).encode(),
            env=environment(root, {"MEM_PROJECT": None}, "both"),
            cwd=root / "home",
            capture_output=True,
            timeout=120,
            check=False,
        )
        return done.returncode, done.stdout, done.stderr.decode(), world.snapshot(root)

    expected = run(commands["python"], tmp_path / "python")
    assert run(commands["lone"], tmp_path / "lone") == expected
    assert log_lines(expected[3])[-1]["strong"] == 3


@POSIX
@pytest.mark.parametrize("name", RAW_HOOKS, ids=list(RAW_HOOKS))
def test_raw_hook_input_is_read_as_python_reads_it(name, commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, raw=RAW_HOOKS[name])
    if name == "repeated-keys":
        updated = json.loads(out)["hookSpecificOutput"]["updatedInput"]
        assert list(updated) == ["prompt", "subagent_type"]
        assert log_lines(files)[-1]["subagent_type"] == "B"
    if name in {"empty", "not-json", "truncated", "bom-object"}:
        assert out == b"" and "data/hooks/log.jsonl" not in files


@POSIX
@pytest.mark.parametrize("scope", ["both", "project-only", "global-only"])
@pytest.mark.parametrize("case", BRIEFS, ids=list(BRIEFS))
def test_the_brief_on_standard_input_prints_the_signal(case, scope, commands, tmp_path):
    _, out, _, files = native(commands, tmp_path, BRIEFS[case], args=("signal",), scope=scope)
    assert "data/hooks/log.jsonl" not in files  # without --hook nothing is logged
    assert out == b"" or out.startswith(b"[memory] For information")


@POSIX
def test_the_signal_block_is_the_three_lines_python_prints(commands, tmp_path):
    out = native(commands, tmp_path, STRONG_BRIEF, args=("signal",))[1]
    lines = out.decode().split("\n")
    assert lines[0] == (
        "[memory] For information: memories related to this task exist (not read yet): "
        "m:retry-keys m:cache-order m:g-queue-spill"
    )
    assert lines[1].startswith("3 strong, 1 possibly related. Read one with: mem show m:<handle>")
    assert lines[3:] == [""]


@POSIX
@pytest.mark.parametrize(
    "args", [("signal", "--ho"), (*HOOK, *HOOK[1:])], ids=["abbreviated", "repeated"]
)
def test_an_abbreviated_or_repeated_hook_flag_is_the_flag(args, commands, tmp_path):
    expected = native(commands, tmp_path / "flag", HOOKS["strong-and-possible"], args=args)
    assert expected[1:3] == native(commands, tmp_path / "full", HOOKS["strong-and-possible"])[1:3]


@POSIX
def test_the_root_option_before_the_command_is_native(commands, tmp_path):
    native(commands, tmp_path, HOOKS["strong-and-possible"], args=("--root", "somewhere", *HOOK))


@POSIX
@pytest.mark.parametrize("value", ["", "1", "2"])
def test_a_protocol_python_serves_runs_native(value, commands, tmp_path):
    native(commands, tmp_path, HOOKS["strong-and-possible"], env={"MEM_REQUIRE_PROTOCOL": value})


@POSIX
def test_a_sandboxed_call_is_answered_natively(commands, tmp_path):
    native(commands, tmp_path, HOOKS["strong-and-possible"], env={"MEM_SANDBOX": "1"})


@POSIX
def test_a_data_folder_that_cannot_be_written_changes_nothing(commands, tmp_path):
    def blocked(root: Path, command: list[str]) -> Result:
        proj = make_world(root)
        (root / "data").rmdir()
        (root / "data").write_text("a file\n", newline="\n")
        done = subprocess.run(
            [*command, *HOOK],
            input=json.dumps(hook_input(STRONG_BRIEF, cwd=str(proj))).encode(),
            env=environment(root, {}, "both"),
            cwd=root / "home",
            capture_output=True,
            timeout=120,
            check=False,
        )
        return done.returncode, done.stdout, done.stderr.decode(), world.snapshot(root)

    expected = blocked(tmp_path / "python", commands["python"])
    assert expected[1] and blocked(tmp_path / "lone", commands["lone"]) == expected


# What the binary hands to Python: `before` is true when it decides before standard input is read.
UNICODE_BRIEF = "Zebra quokka narwhal ibex"
CAFE = "café retries need idempotency keys on every payment call"
DEFERRED: dict[str, tuple[Any, dict[str, Any], bool]] = {
    "unknown-option": (HOOKS["strong-and-possible"], {"args": ("signal", "--bogus")}, True),
    "stray-word": (HOOKS["strong-and-possible"], {"args": (*HOOK, "extra")}, True),
    "equals-form": (HOOKS["strong-and-possible"], {"args": ("signal", "--hook=1")}, True),
    "double-dash": (HOOKS["strong-and-possible"], {"args": ("signal", "--")}, True),
    "root-is-an-option": (HOOKS["strong-and-possible"], {"args": ("--root", "-x", *HOOK)}, True),
    "non-utf8-in-a-key": (
        None,
        {"raw": b'{"tool_name": "Agent", "tool_input": {"\xff": 1, "prompt": "x"}}'},
        False,
    ),
    "bad-byte-after-a-backslash": (
        None,
        {"raw": b'{"tool_name": "Agent", "tool_input": {"prompt": "a\\\xff"}}'},
        False,
    ),
}


@pytest.mark.skipif(os.name != "nt", reason="only Windows hands every call to Python")
@pytest.mark.parametrize("args", [HOOK, ("signal",)], ids=["hook", "plain"])
def test_on_windows_every_call_is_python_s_with_nothing_written(args, commands, tmp_path):
    kw = {"args": args}
    data = hook_input(STRONG_BRIEF) if args == HOOK else STRONG_BRIEF
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    assert side(commands["rust"], tmp_path / "rust", data, **kw) == expected
    code, out, err, _ = side(commands["lone"], tmp_path / "lone", data, **kw)
    assert code != 0 and out == b""
    assert "mem-py" in err


def _agent_call(prompt: bytes, tail: bytes = b"") -> bytes:
    return b'{"tool_name": "Agent", "tool_input": {"prompt": "' + prompt + b'"' + tail + b"}}"


# Input Python reads with a lone surrogate or a big integer: native, with the log line and the printed JSON as Python's
# (`logged`: the hook log gets its line; `printed`: the signal is printed).
ODD_INPUT: dict[str, tuple[Any, dict[str, Any], bool, bool]] = {
    "lone-surrogate-in-the-prompt": (None, {"raw": _agent_call(b"\\ud800")}, True, False),
    "integer-past-128-bits": (
        None,
        {"raw": _agent_call(b"x", b', "n": ' + b"9" * 50)},
        True,
        False,
    ),
    "big-integer-in-a-printed-input": (
        None,
        {"raw": _agent_call(STRONG_BRIEF.encode(), b', "n": -' + b"9" * 50)},
        True,
        True,
    ),
    "non-utf8-input": (None, {"raw": _agent_call(b"\xff")}, True, False),
    "non-utf8-in-a-printed-input": (
        None,
        {
            "raw": _agent_call(
                STRONG_BRIEF.encode() + b" \xff\xe2\x82 ", b', "subagent_type": "a\xfe"'
            )
        },
        True,
        True,
    ),
    "non-utf8-outside-a-string": (None, {"raw": b'{"tool_name": \xff}'}, False, False),
    "non-utf8-in-a-plain-brief": (
        STRONG_BRIEF,
        {"args": ("signal",), "raw": STRONG_BRIEF.encode() + b" \xff"},
        False,
        True,
    ),
    "c-locale-non-ascii-input": (
        None,
        {
            "raw": json.dumps(hook_input(CAFE), ensure_ascii=False).encode(),
            "env": {"PYTHONUTF8": None, "LC_ALL": "C", "LANG": None, "PYTHONCOERCECLOCALE": "0"},
        },
        True,
        True,
    ),
    "c-locale-non-utf8-input": (
        None,
        {
            "raw": _agent_call(STRONG_BRIEF.encode() + b"\xff"),
            "env": {"PYTHONUTF8": None, "LC_ALL": "C", "LANG": None},
        },
        True,
        True,
    ),
    "strict-input-that-is-not-utf8": (
        None,
        {"raw": _agent_call(b"\xff"), "env": {"PYTHONIOENCODING": "utf-8"}},
        False,
        False,
    ),
    "non-ascii-handle-printed-without-hook": (UNICODE_BRIEF, {"args": ("signal",)}, False, True),
}


@POSIX
@pytest.mark.parametrize("case", ODD_INPUT, ids=list(ODD_INPUT))
def test_input_python_reads_with_odd_characters_is_native(case, commands, tmp_path):
    data, kw, logged, printed = ODD_INPUT[case]
    _, out, err, files = native(commands, tmp_path, data, **kw)
    assert not err
    assert ("data/hooks/log.jsonl" in files) == logged
    assert bool(out) == printed


@POSIX
def test_a_lone_surrogate_is_printed_and_logged_as_python_prints_it(commands, tmp_path):
    _, out, _, files = native(
        commands, tmp_path, None, **ODD_INPUT["non-utf8-in-a-printed-input"][1]
    )
    prompt = json.loads(out)["hookSpecificOutput"]["updatedInput"]
    assert prompt["prompt"].startswith(STRONG_BRIEF + " \udcff\udce2\udc82 \n\n[memory]")
    assert prompt["subagent_type"] == "a\udcfe"
    assert b'"subagent_type": "a\\udcfe"' in files["data/hooks/log.jsonl"]


@POSIX
@pytest.mark.parametrize("case", DEFERRED, ids=list(DEFERRED))
def test_what_the_binary_cannot_match_is_python_s_with_nothing_written(case, commands, tmp_path):
    data, kw, _ = DEFERRED[case]
    line = kw.get("args", HOOK)
    expected = side(commands["python"], tmp_path / "python", data, **kw)
    beside = side(commands["rust"], tmp_path / "rust", data, **kw)
    assert_same_outcome(line, beside, expected)
    assert beside[3] == expected[3]
    code, out, err, files = side(commands["lone"], tmp_path / "lone", data, **kw)
    assert handed_over(line, code, err)
    assert code == 0 or out == b""
    assert not any(name.endswith("log.jsonl") for name in files)
    make_world(tmp_path / "fresh")
    assert files == world.snapshot(tmp_path / "fresh")


@POSIX
def test_a_gone_current_folder_does_not_matter_when_the_payload_names_the_project(
    commands, tmp_path
):
    data = HOOKS["strong-and-possible"]
    expected = native(commands, tmp_path, data, gone_cwd=True)
    assert expected[1]  # the signal is printed, not silently lost


@POSIX
def test_a_gone_current_folder_and_no_project_in_the_payload_is_a_line_and_nothing_else(
    commands, tmp_path
):
    data = hook_input(STRONG_BRIEF, cwd="/nowhere")
    python = side(commands["python"], tmp_path / "python", data, gone_cwd=True)
    lone = side(commands["lone"], tmp_path / "lone", data, gone_cwd=True)
    assert lone[:2] == python[:2] == (0, b"")  # Python says nothing; the hook never fails the host
    assert "signal" in lone[2] and "no longer exists" in lone[2]
    assert lone[3] == python[3]


@POSIX
def test_a_non_ascii_handle_is_native_where_python_escapes_it(commands, tmp_path):
    out = native(commands, tmp_path, hook_input(UNICODE_BRIEF))[1]
    assert r"m:caf\u00e9-keys" in out.decode()
