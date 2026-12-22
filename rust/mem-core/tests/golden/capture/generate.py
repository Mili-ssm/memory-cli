"""Writes `cases.json`: what the Python functions of `memory_cli/capture/` give for a corpus of transcripts, model
answers and recorded memories, odd ones included.

`rust/mem-core/tests/capture_golden.rs` runs the Rust port over the same inputs and compares. Python 3.12 is the
reference (CI's parity legs): `uv run --python 3.12 python rust/mem-core/tests/golden/capture/generate.py` from the
repository root writes the file; `--check` only compares. Synthetic data only: no real transcript is read.
"""

import argparse
import base64
import datetime
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

REPO = Path(__file__).resolve().parents[5]
sys.path.insert(0, str(REPO))

from memory_cli.capture import apply, prompt
from memory_cli.capture import extract as ex
from memory_cli.memories import records
from memory_cli.memories.model import Memory

OUT = Path(__file__).with_name("cases.json")
FIXTURE = REPO / "tests" / "capture" / "fixtures" / "codex-rollout.jsonl"
SMALL = 700
TODAY = datetime.date(2026, 12, 18)
PARENT_CLAIMS = prompt.parent_claims


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode()


def line(entry) -> bytes:
    return entry if isinstance(entry, bytes) else json.dumps(entry).encode()


def joined(entries, final_newline=True, eol=b"\n") -> bytes:
    data = eol.join(line(e) for e in entries)
    return data + (eol if final_newline else b"")


# --- Claude transcripts -------------------------------------------------------------------------------------


def user(text, kind: str | None = "human", **kw):
    return {
        "type": "user",
        "message": {"content": text},
        **({"origin": {"kind": kind}} if kind else {}),
        **kw,
    }


def queued(text, mode="prompt", **kw):
    return {
        "type": "attachment",
        "attachment": {"type": "queued_command", "commandMode": mode, "prompt": text, **kw},
    }


def agent(*blocks, **kw):
    return {"type": "assistant", "message": {"content": list(blocks)}, **kw}


def text(t):
    return {"type": "text", "text": t}


def use(i, name, **inp):
    return {"type": "tool_use", "id": i, "name": name, "input": inp}


def result(i, content, err=False, **kw):
    return {
        "type": "user",
        "message": {
            "content": [
                {"type": "tool_result", "tool_use_id": i, "content": content, "is_error": err, **kw}
            ]
        },
    }


def flow():
    return [
        user("use tabs,\nnot spaces"),
        agent(text("ok"), use("a", "Bash", command="make test")),
        result("a", "2 failed", err=True),
        agent(use("b", "Bash", command="make test")),
        result("b", "all passed"),
        user("meta", isMeta=True),
        user("summary", isCompactSummary=True),
        user("<system-tag>x", kind=None),
        user("an old prompt", kind=None),
        user("<task-notification>a review\nfound a bug", kind="task-notification"),
        user("report from a peer", kind="peer"),
        user("origin is a string", kind=None, origin="human"),
        {"type": "user", "message": {"content": "x"}, "origin": ["human"]},
        queued("typed while the agent worked"),
        queued("a reminder", isMeta=True),
        queued("<task-notification>done", mode="task-notification"),
        queued("peer text", origin={"kind": "peer"}),
        queued("null origin wins", origin=None),
        {
            "type": "attachment",
            "origin": {"kind": "peer"},
            "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "outer"},
        },
        agent(use("q", "AskUserQuestion", description="which one?")),
        result("q", "the second\noption"),
        agent(use("r", "Read", file_path="x.py")),
        result("r", [{"type": "text", "text": "block one"}, "bare", {"text": "no type"}]),
        result("r", {"not": "a list"}, err=True),
        result("missing-id", "x", err=True),
        result("r", "x", is_error=1),
        result("r", "x", is_error="yes"),
        result("r", "x", is_error=[]),
        result("r", "x", is_error=0.0),
        agent(use("r", "Read", file_path="x.py")),
        result("r", "x"),
        agent({"type": "text", "text": 5}, {"type": "tool_use"}, "stray", 7, None),
        {"type": "assistant", "message": {"content": "plain string assistant"}},
        {"type": "assistant", "message": "not a dict"},
        {"type": "assistant"},
        agent(use("e", "", command="")),
        agent(use("n", None, command=None, file_path="fp", description="d")),
        agent(use("m", "Bash", command=3, file_path=None, description="third")),
        agent({"type": "tool_use", "id": 5, "name": "Bash", "input": "str"}),
        agent({"type": "tool_use", "name": "Bash", "input": {"command": "no id " + "x" * 300}}),
        result(None, "x"),
        result(5, "x", err=True),
        result("r", "x", err=True),
        {"type": "user", "message": {"content": [{"type": "tool_result"}]}},
        {"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": {}}]}},
        {"type": "user", "message": {"content": 5}},
        {"type": "user"},
        {"type": "system", "message": {"content": "x"}},
        {"message": {"content": "no type"}},
        [1, 2],
        5,
        "a string",
        None,
        True,
        {},
        user("   "),
        user(["a", {"type": "text", "text": "b"}, {"type": "image"}, {"type": None, "text": "c"}]),
        user("tabs\tand\u2028sep\x1cfs\x85nel\u00a0nbsp\u3000ideo   spaces"),
        user("x" * 5000),
        user("🙂" * 2100),
        user("é" * 1999 + "🙂y"),
        user(" " * 20000 + "tail after whitespace"),
        user("report " * 400, kind="peer"),
        agent(text("a" * 3000)),
        agent(use("big", "Bash", command="c" * 500)),
        result("big", "e" * 900, err=True),
        user("pair \ud83d\ude00 ok"),
    ]


def odd_lines():
    return [
        user("first"),
        b"not json at all",
        b"",
        b"   ",
        b'{"type": "user", "message": {"content": "unterminated',
        b'{"type":"user","message":{"content":"bad utf8 \xff\xfe and \xe2\x82"}}',
        b'\xef\xbb\xbf{"type":"user","message":{"content":"bom line"}}',
        b'{"type":"user","message":{"content":"nan"}, "x": NaN, "y": Infinity, "z": -Infinity}',
        b'{"type":"user","message":{"content":"big int"}, "n": ' + b"9" * 60 + b"}",
        b'{"type":"user","message":{"content":"huge int"}, "n": ' + b"9" * 5000 + b"}",
        b'{"type":"user","message":{"content":"deep"}, "d": ' + b"[" * 900 + b"]" * 900 + b"}",
        b'{"type":"user","message":{"content":"dup"}, "message": {"content": "last wins"}}',
        b'{"type":"user","message":{"content":"trailing comma",}}',
        b'{"type":"user","message":{"content":"two"}} {"type":"user"}',
        b"\x00\x01",
        user("after the odd ones"),
    ]


def claude_transcripts():
    out = {
        "flow": joined(flow()),
        "odd": joined(odd_lines()),
        "crlf": joined(flow()[:6], eol=b"\r\n"),
        "lone_cr": joined(flow()[:6], eol=b"\r"),
        "mixed_eol": b"\r\n".join(line(e) for e in flow()[:3]) + b"\r" + line(user("cr")) + b"\n",
        "no_final_newline": joined(flow()[:5], final_newline=False),
        "final_cr": joined(flow()[:5], final_newline=False) + b"\r",
        "u2028_in_json": joined([user("a\u2028b"), user("c")]).replace(
            b"\\u2028", "\u2028".encode()
        ),
        "raw_cr_in_string": b'{"type":"user","message":{"content":"a\rb"}}\n'
        + line(user("ok"))
        + b"\n",
        "empty": b"",
        "only_newlines": b"\n\n\n",
        "one_unterminated": line(user("only")),
    }
    many = [user(f"line {i} " + "w" * 230) for i in range(300)]
    out["long"] = joined(many)
    out["long_with_tools"] = joined([
        e
        for i in range(120)
        for e in (
            agent(use(f"t{i}", "Bash", command=f"cmd {i}")),
            result(f"t{i}", "boom " * 40, err=True),
            result(f"t{i}", "fine"),
        )
    ])
    out["oversized_first"] = joined([user("z" * 9000, kind="peer"), user("short")])
    out["tool_names_before_window"] = joined([
        agent(use("a", "Bash", command="x")),
        result("a", "bad", err=True),
        agent(use("b", "Read", file_path="f")),
        result("a", "good"),
        user("after"),
    ])
    return out


# --- Codex rollouts -----------------------------------------------------------------------------------------


def item(kind, payload):
    return {"timestamp": "t", "type": kind, "payload": payload}


def msg(role, *texts, kind="input_text"):
    return item(
        "response_item",
        {"type": "message", "role": role, "content": [{"type": kind, "text": t} for t in texts]},
    )


def call(cid, name, arguments=None, **kw):
    return item(
        "response_item",
        {"type": "function_call", "name": name, "call_id": cid, "arguments": arguments, **kw},
    )


def out_item(cid, output, kind="function_call_output", **kw):
    return item("response_item", {"type": kind, "call_id": cid, "output": output, **kw})


AGENTS = "# AGENTS.md instructions for /home/x/proj\n\n<INSTRUCTIONS>\nrules\n</INSTRUCTIONS>"
INJECTED = [
    AGENTS,
    "# AGENTS.md instructions\n<INSTRUCTIONS>x</INSTRUCTIONS>",
    "  # AGENTS.md instructions  \t\n \n <INSTRUCTIONS></INSTRUCTIONS>  ",
    "# AGENTS.md instructions for /\n<INSTRUCTIONS>x</INSTRUCTIONS>",
    "# AGENTS.md instructions for /a b\t\n\u3000<INSTRUCTIONS>x\n</INSTRUCTIONS> </INSTRUCTIONS>",
    "# AGENTS.md instructions for /a\n<INSTRUCTIONS>x</INSTRUCTIONS> trailing",
    "# AGENTS.md instructions x\n<INSTRUCTIONS>x</INSTRUCTIONS>",
    "# AGENTS.md instructions\n<INSTRUCTIONS></INSTRUCTION>",
    "<environment_context>\n  <cwd>/x</cwd>\n</environment_context>",
    '<environment_context attr="1">x</environment_context>',
    "<environment_context\n>x</environment_context>",
    "<environment_context >x</environment_context>",
    "<environment_context>x</environment_context>y",
    "<environment_context>x</environment_context",
    "<environment_contextx>x</environment_contextx>",
    "<codex_internal_context>x</codex_internal_context>",
    "<external_codex_apps_gmail>x</external_codex_apps_gmail>",
    "<external_codex_apps_>x</external_codex_apps_>",
    "<external_codex_apps_a_1 k='>'>x</external_codex_apps_a_1>",
    "<external_codex_apps_a>x</external_codex_apps_b>",
    "<send_user_message_question_reply>a\nb</send_user_message_question_reply>",
    "<Environment_Context>x</Environment_Context>",
    "<some_other_tag>x</some_other_tag>",
    "<environment_context>x</environment_context>\n<environment_context>y</environment_context>",
    "hello <environment_context>x</environment_context>",
]


def rollout_entries():
    meta = item("session_meta", {"id": "s", "thread_source": "user"})
    entries = [meta, item("turn_context", {"cwd": "/x"})]
    entries += [msg("user", t) for t in INJECTED]
    entries += [
        msg("user", "real words", AGENTS, "more words"),
        msg("user", AGENTS, "<environment_context>x</environment_context>"),
        msg("developer", "dev text"),
        msg("assistant", "answer", "second", kind="output_text"),
        msg("assistant"),
        msg("system", "x"),
        msg("user", "typed with type none"),
        item("response_item", {"type": "message", "role": "user", "content": "string content"}),
        item(
            "response_item",
            {"type": "message", "role": "user", "content": [{"text": 5}, 3, {"text": "ok"}]},
        ),
        item("event_msg", {"type": "user_message", "message": "duplicate"}),
        item("compacted", {"x": 1}),
        item("response_item", "not a dict"),
        item("response_item", {"type": "reasoning"}),
        item("response_item", {"type": "message"}),
        call("c1", "shell", json.dumps({"command": "ls -la"})),
        call("c2", "shell", json.dumps({"file_path": "f.py"})),
        call("c3", "spawn", json.dumps({"message": "do it", "target": "t"})),
        call("c4", "spawn", json.dumps({"message": "", "cmd": "run", "target": "t"})),
        call("c5", "x", json.dumps([1, 2])),
        call("c6", "x", "not json"),
        call("c7", "x", ""),
        call("c8", "x", None),
        call("c9", "x", {"command": "dict args"}),
        call("c10", "x", 5),
        call("c11", "x", "[" * 900 + "]" * 900),
        call("c12", "x", json.dumps({"command": "", "message": "from message"})),
        item(
            "response_item",
            {
                "type": "custom_tool_call",
                "name": "apply_patch",
                "call_id": "p1",
                "input": "*** patch",
            },
        ),
        item(
            "response_item",
            {"type": "custom_tool_call", "name": "apply_patch", "call_id": "p2", "input": ""},
        ),
        item(
            "response_item",
            {
                "type": "custom_tool_call",
                "name": "apply_patch",
                "call_id": "p3",
                "input": 5,
                "arguments": json.dumps({"command": "via args"}),
            },
        ),
        item(
            "response_item",
            {
                "type": "function_call",
                "name": "t",
                "call_id": "p4",
                "input": "ignored",
                "arguments": json.dumps({"command": "args win"}),
            },
        ),
        item(
            "response_item",
            {"type": "function_call", "name": "", "call_id": ["x"], "arguments": "{}"},
        ),
        out_item("c1", "fine output"),
        out_item("c1", "Script failed: boom\nOutput:\nreal error text"),
        out_item("c1", "again fine"),
        out_item("c2", {"output": "dict output", "exit_code": 2}),
        out_item("c2", {"content": "dict content", "exit_code": 0}),
        out_item("c2", {"output": None, "content": "ignored"}),
        out_item(
            "c2", [{"type": "output_text", "text": "list text"}, {"text": "second"}], exit_code=1
        ),
        out_item("c2", "x", exit_code=True),
        out_item("c2", "x", exit_code=False),
        out_item("c2", "x", exit_code="1"),
        out_item("c2", "x", exit_code=1.5),
        out_item("c2", "x", exit_code=99999999999999999999999999999999999999999999),
        out_item("c3", "Process exited with code 0\nOutput:\nfine"),
        out_item("c3", "Process exited with code 1\nOutput:\nfailed text"),
        out_item("c3", "Process exited with code -2\r\nOutput:\nfailed crlf"),
        out_item("c3", "Process exited with code 007"),
        out_item("c3", "Process exited with code 000"),
        out_item("c3", "Process exited with code 1 trailing"),
        out_item("c3", "Process exited with code 1\rOutput:\nx"),
        out_item("c3", "Process exited with code -"),
        out_item("c3", "Process exited with code \u0663"),
        out_item("c3", "  Process exited with code 3"),
        out_item("c4", "ok", is_error=True),
        out_item("c4", "ok", is_error=1),
        out_item("c4", {"output": "nested", "is_error": True}),
        out_item("c4", "Script failed"),
        out_item("c4", "Output:\n"),
        out_item("c4", "Script failed\nOutput:\n"),
        item(
            "response_item",
            {
                "type": "function_call",
                "name": "exec",
                "call_id": "x1",
                "arguments": json.dumps({"command": "run"}),
            },
        ),
        out_item(
            "x1",
            [
                {"type": "input_text", "text": "Script completed\nWall time 0.1 seconds"},
                {
                    "type": "input_text",
                    "text": json.dumps({
                        "chunk_id": 1,
                        "wall_time_seconds": 0.1,
                        "exit_code": 3,
                        "output": "meta out",
                    }),
                },
            ],
        ),
        out_item(
            "x1",
            [
                {"type": "input_text", "text": "Script completed\nWall time 0.1 seconds"},
                {
                    "type": "input_text",
                    "text": json.dumps({
                        "chunk_id": 1,
                        "wall_time_seconds": 0.1,
                        "exit_code": 0,
                        "output": "ok",
                    }),
                },
            ],
        ),
        out_item(
            "x1",
            [
                {"type": "input_text", "text": "Script completed\nWall time 0.1 seconds"},
                {
                    "type": "input_text",
                    "text": json.dumps({"exit_code": 3, "output": "missing keys"}),
                },
            ],
        ),
        out_item(
            "x1",
            [
                {"type": "input_text", "text": "Script completed\nWall time 1"},
                {"type": "input_text", "text": "not json"},
            ],
        ),
        out_item("x1", [{"type": "input_text", "text": "Script completed\nWall time 1"}]),
        out_item("x1", [{"text": "Script completed\nWall time 1"}, {"text": "[" * 1500}]),
        out_item("custom", "x", kind="custom_tool_call_output"),
        out_item(["unhashable"], "x"),
        out_item(None, "x"),
        {"type": "mystery", "payload": {}},
        {"payload": {}},
        {"type": ["session_meta"], "payload": {}},
        item("session_meta", "not a dict"),
        item("token_usage_record", {}),
        item("world_state", {}),
        item("inter_agent_communication_metadata", {}),
    ]
    return entries


def codex_transcripts():
    fixture = FIXTURE.read_bytes()
    sub = [
        item("session_meta", {"thread_source": "subagent"}),
        msg("user", "hidden"),
        call("s", "x", "{}"),
    ]
    mixed_meta = [
        item("session_meta", {"thread_source": None}),
        msg("user", "none source hides"),
        item("session_meta", {}),
        msg("user", "absent source shows"),
        item("session_meta", {"thread_source": "user"}),
        msg("assistant", "reply", kind="output_text"),
    ]
    return {
        "codex_fixture": fixture,
        "codex_all": joined(rollout_entries()),
        "codex_crlf": joined(rollout_entries()[:10], eol=b"\r\n"),
        "codex_subagent": joined(sub),
        "codex_meta_toggle": joined(mixed_meta),
        "codex_odd": joined([item("session_meta", {}), b"{{", b"\xff\xfe", msg("user", "after")]),
        "codex_unterminated": joined(rollout_entries()[:6], final_newline=False),
        "codex_not_first_meta": joined([
            msg("user", "first"),
            item("session_meta", {}),
            msg("user", "second"),
        ]),
    }


def run_extract(data: bytes, since, forward, limit):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "t.jsonl"
        path.write_bytes(data)
        old = ex.EXTRACT_LIMIT
        ex.EXTRACT_LIMIT = limit
        try:
            out, last = ex.extract(path, since, forward)
        finally:
            ex.EXTRACT_LIMIT = old
        return {"text": out, "last": last, "skipped": ex.last_skipped, "more": ex.last_more}


def extract_cases():
    cases = []
    transcripts = {**claude_transcripts(), **codex_transcripts()}
    for name, data in transcripts.items():
        for since, forward, limit in [
            (0, False, ex.EXTRACT_LIMIT),
            (0, True, ex.EXTRACT_LIMIT),
            (0, False, SMALL),
            (0, True, SMALL),
            (3, False, ex.EXTRACT_LIMIT),
            (3, True, SMALL),
            (7, True, 2000),
            (1000, True, SMALL),
            (0, False, 30),
        ]:
            got = run_extract(data, since, forward, limit)
            cases.append({"name": name, "since": since, "forward": forward, "limit": limit, **got})
    # a forward chain: every window starts where the last stopped
    for name in ("long", "flow", "codex_all"):
        data = transcripts[name]
        since = 0
        for _ in range(40):
            got = run_extract(data, since, True, 3000)
            cases.append({"name": name, "since": since, "forward": True, "limit": 3000, **got})
            if not got["more"]:
                break
            since = got["last"]
    return {name: b64(data) for name, data in transcripts.items()}, cases


def extracts_for_validation():
    return [
        run_extract(joined(flow()), 0, False, ex.EXTRACT_LIMIT)["text"],
        run_extract(joined(rollout_entries()), 0, False, ex.EXTRACT_LIMIT)["text"],
    ]


# --- pure text functions ------------------------------------------------------------------------------------

LINE_TEXTS = [
    "",
    "one line",
    "[1] OWNER: a\n[2] OWNER ANSWER: b\n[3] REPORT: c\n[4] AGENT: d\n[5] TOOL Bash: e\n[6] TOOL ERROR Bash: f\n[7] TOOL OK Bash",
    "[1] OWNERS: x\n[2] OWNER_ANSWER: y\n[3] TOOL ERRORS z\n[4] TOOL OKAY\n[5] TOOLS x\n[6] OWNER\n[7] OWNER:x\n[x] OWNER: y\n[] OWNER: y\n[1]OWNER: y\n[1] OWNER\u00e9",
    "[12] TOOL Bash:: x\n[13] TOOL : y\n[14] TOOL ERROR : z\n[15] TOOL ERROR: w\n[16] TOOL a:b: c\n[17] TOOL ERROR a  b: c\n[18] TOOL a\u00a0b: c\n[19] TOOL x:\n[20] TOOL x: \n[21] TOOL x:\t y",
    "[1] OWNER: a   b \t c\n [2] OWNER: lead\n[3] OWNER:  two spaces\n[4] OWNER ANSWER: \n[5] REPORT:\r\n[6] AGENT: tail\r",
    "[1] OWNER: a\n\n\n[2] OWNER: b\n",
    "[\u0663] OWNER: arabic digit\n[1] OWNER: ok",
    "[1] OWNER: " + "x" * 100 + "\n" + "y" * 90,
]


def pure_cases():
    texts = LINE_TEXTS + extracts_for_validation()
    parts = [
        {"text": t, "size": s, "pieces": ex.parts(t, s)}
        for t in texts
        for s in ((1, 10, 100) if len(t) < 3000 else (3000, 40_000))
    ]
    counts = [{"text": t, "counts": ex.counts(t)} for t in texts]
    bodies = [{"text": t, "bodies": ex._bodies(t)} for t in texts]
    signals = [
        "",
        "owner_correction",
        "rework",
        "owner_approval",
        "effective_practice",
        "unknown",
        "OWNER_CORRECTION",
    ]
    outcomes = [{"signal": s, "outcome": ex.outcome(s)} for s in ex.SIGNALS + tuple(signals)]
    return parts, counts, bodies, outcomes


# --- validate -----------------------------------------------------------------------------------------------

EVIDENCE_TEXT = "\n".join([
    "[1] OWNER: we always use tabs in this repository, never spaces, because the linter wants it",
    "[2] AGENT: ok I will switch to tabs and rerun the formatter on every file",
    "[3] TOOL Bash: make format",
    "[4] TOOL ERROR Bash: formatter exited with status 2 on file alpha.py",
    "[5] TOOL OK Bash",
    "[6] REPORT: the review found that the cache key ignores the locale setting entirely",
    "[7] OWNER ANSWER: the second option because it keeps the migration reversible",
    "[8] AGENT: unrelated chatter " + "word " * 30,
])
HANDLES = [
    ("m:tabs", "Use tabs for indentation in this repository because the linter wants them"),
    ("m:cache", "The cache key must include the locale setting so results stay correct"),
    ("g:review", "A review finding should be verified against the code before it is fixed"),
    ("m:same", "Run the formatter before every commit in this repository"),
    ("g:same", "Run the formatter before every commit in this repository"),
]
RECORDED = [
    "Already recorded claim about the formatter and the linter",
    "  Another   RECORDED claim  ",
]
PARENTS = [
    "Use tabs for indentation across every repository of this organisation always",
    "formatter",
    "Verify every finding of a review against the code before acting on it, and record what was checked",
]


def cand(**kw):
    base = {
        "kind": "lesson",
        "signal": "owner_correction",
        "claim": "Use tabs, not spaces, when the linter of the repository demands it",
        "evidence": "we always use tabs in this repository, never spaces",
        "context": "indentation work",
    }
    base.update(kw)
    return {k: v for k, v in base.items() if v is not ...}


def validate_candidates():
    c = cand
    return [
        c(),
        c(kind="pitfall", context=" a  b\tc " * 80),
        c(kind=...),
        c(kind="nope"),
        c(signal="nope"),
        c(signal=...),
        c(reach="general"),
        c(kind="decision", reach="general"),
        c(
            kind="decision",
            reach="project",
            signal="decision_with_reason",
            evidence="the second option because it keeps the migration reversible",
        ),
        c(reach=None),
        c(weight="strong"),
        c(weight="huge"),
        c(form="suggestion"),
        c(form="order"),
        c(claim="short"),
        c(claim="x" * 401),
        c(claim="a  b  " * 3),
        c(claim=5),
        c(claim=...),
        c(evidence="too short"),
        c(evidence="not in the transcript at all, nothing like it here"),
        c(evidence=5),
        c(evidence=...),
        c(evidence="we   always use   tabs in this repository"),
        c(signal="failed_then_passed", evidence="formatter exited with status 2 on file alpha.py"),
        c(
            signal="owner_correction",
            evidence="the review found that the cache key ignores the locale",
        ),
        c(
            signal="verified_review_finding",
            evidence="the review found that the cache key ignores the locale",
        ),
        c(
            signal="owner_request_paid_off",
            evidence="I will switch to tabs and rerun the formatter",
        ),
        c(
            signal="owner_approval",
            evidence="the second option because it keeps the migration reversible",
        ),
        c(
            claim="Use tabs for indentation in this repository because the linter wants them",
            same_as="m:tabs",
        ),
        c(same_as="m:tabs"),
        c(same_as="m:unknown"),
        c(same_as=5),
        c(same_as=None),
        c(
            same_as="g:review",
            claim="A review finding must be verified against the code before it is fixed, always",
        ),
        c(claim="Use tabs for indentation in this repository because the linter wants them"),
        c(claim="Run the formatter before every commit in this repository"),
        c(claim="  run THE formatter before   every commit in this repository "),
        c(claim="Already recorded claim about the formatter and the linter"),
        c(claim="ALREADY   recorded claim about the formatter and the linter"),
        c(claim="Use tabs for indentation across every repository of this organisation always"),
        c(
            claim="Use tabs for indentation across every repository of this organisation always, and spaces in markdown files"
        ),
        c(
            claim="Verify every finding of a review against the code before acting on it, and record what was checked and why"
        ),
        c(claim="Use tabs for indentation in this repository", same_as="m:cache"),
        "a string",
        5,
        None,
        [1],
        {"claim": "no other keys"},
        c(extra="ignored", claim="Another valid claim about the formatter step that runs in CI"),
        c(
            claim="Garc\u00eda caf\u00e9 r\u00e9sum\u00e9 na\u00efve \u00fcber lines in the repository need tabs"
        ),
        c(context=5),
        c(context=...),
        c(
            signal="effective_practice",
            evidence="ok I will switch to tabs and rerun the formatter on every file",
            claim="Switching to tabs and rerunning the formatter early saved one round of review comments",
        ),
    ]


def validate_cases():
    cases = []
    base = validate_candidates()
    texts = extracts_for_validation()
    inputs = [
        (EVIDENCE_TEXT, RECORDED, HANDLES, PARENTS),
        (EVIDENCE_TEXT, [], [], []),
        (EVIDENCE_TEXT, RECORDED, HANDLES[:2], []),
        ("", RECORDED, HANDLES, PARENTS),
    ]
    for extract_text, recorded, handles, parents in inputs:
        lists = [
            base,
            base[:3],
            [base[0]] * 8,
            [base[0], base[0]],
            [
                dict(
                    base[0],
                    claim=f"Distinct claim number {i} about indentation rules in the repository",
                )
                for i in range(8)
            ],
            [],
            "not a list",
            {"a": 1},
            None,
            5,
        ]
        for candidates in lists:
            kept, dropped = ex.validate(candidates, extract_text, recorded, dict(handles), parents)
            cases.append({
                "candidates": json.dumps(candidates),
                "extract": extract_text,
                "recorded": recorded,
                "handles": handles,
                "parents": parents,
                "kept": kept,
                "dropped": dropped,
            })
    # each candidate alone, against the standard inputs, so a failure names one reason
    for one in base:
        kept, dropped = ex.validate([one], EVIDENCE_TEXT, RECORDED, dict(HANDLES), PARENTS)
        cases.append({
            "candidates": json.dumps([one]),
            "extract": EVIDENCE_TEXT,
            "recorded": RECORDED,
            "handles": HANDLES,
            "parents": PARENTS,
            "kept": kept,
            "dropped": dropped,
        })
    for t in texts:
        kept, dropped = ex.validate(base[:5], t, [], {}, [])
        cases.append({
            "candidates": json.dumps(base[:5]),
            "extract": t,
            "recorded": [],
            "handles": [],
            "parents": [],
            "kept": kept,
            "dropped": dropped,
        })
    return cases


# --- prompt -------------------------------------------------------------------------------------------------


def memory(handle, claim, **kw):
    defaults = {
        "scope": "project",
        "path": Path(handle + ".md"),
        "handle": handle,
        "kind": "lesson",
        "claim": claim,
        "created": None,
        "observed": 1,
        "status": "active",
        "context": None,
        "valid_until": None,
        "sources": [],
        "body": "",
        "error": None,
    }
    defaults.update(kw)
    return Memory(**defaults)


class FixedDate(datetime.date):
    @classmethod
    def today(cls):
        return TODAY


class FakeDatetime:  # stands for the `datetime` module inside `prompt`
    date = FixedDate
    timedelta = datetime.timedelta


def d(days_ago):
    return TODAY - datetime.timedelta(days=days_ago)


MEMORY_SPECS = [
    {"handle": "live", "claim": "A live claim\non two lines  ", "created": d(5)},
    {"handle": "live-t", "claim": "Live transcript claim", "created": d(9), "origin": "transcript"},
    {
        "handle": "lapsed-t",
        "claim": "Lapsed transcript claim",
        "origin": "transcript",
        "valid_until": d(10),
    },
    {
        "handle": "lapsed-edge",
        "claim": "Lapsed at the edge",
        "origin": "transcript",
        "valid_until": d(60),
    },
    {
        "handle": "lapsed-over",
        "claim": "Lapsed too long ago",
        "origin": "transcript",
        "valid_until": d(61),
    },
    {"handle": "lapsed-manual", "claim": "Lapsed but not transcript", "valid_until": d(3)},
    {
        "handle": "lapsed-confirmed",
        "claim": "Lapsed but confirmed",
        "origin": "transcript",
        "valid_until": d(3),
        "owner_confirmed": d(30),
    },
    {"handle": "until-today", "claim": "Valid until today", "valid_until": TODAY, "created": d(1)},
    {
        "handle": "refuted",
        "claim": "Refuted claim",
        "status": "refuted",
        "origin": "transcript",
        "valid_until": d(3),
    },
    {"handle": "broken", "claim": "Broken record", "error": "ValueError: bad"},
    {"handle": "empty", "claim": "   \n "},
    {"handle": "same-day-b", "claim": "Same day b", "created": d(5)},
    {"handle": "same-day-a", "claim": "Same day a", "created": d(5)},
    {"handle": "no-created", "claim": "No created date"},
    {"handle": "tab\tclaim", "claim": "Tab\tin\u2028the claim\u00a0here"},
]


def make_memories(specs, scope="project"):
    return [
        memory(
            s["handle"],
            s["claim"],
            **{k: v for k, v in s.items() if k not in {"handle", "claim"}},
            **({"scope": scope} if True else {}),
        )
        for s in specs
    ]


def spec_json(spec):
    return {k: (v.isoformat() if isinstance(v, datetime.date) else v) for k, v in spec.items()}


class Life:
    def __init__(self, days):
        self.days = days

    def of(self, _key):
        return self.days


def parents_of(folders):
    """What `parent_claims` gives when the parent stores hold `folders` (read through the loaders' seams)."""
    queue = list(folders)

    def fake_load(*_a, **_k):
        return queue.pop(0)

    paths = [Path(f"/p{i}") for i in range(len(folders))]
    with (
        mock.patch.object(prompt, "find_parents", return_value=SimpleNamespace(paths=paths)),
        mock.patch.object(records, "load_memories", fake_load),
        mock.patch.object(records, "memory_folder", lambda p, e=None: p),
        mock.patch.object(prompt, "datetime", FakeDatetime),
    ):
        return PARENT_CLAIMS(Path("/x"))


def recorded_of(proj, glob_, folders, lapsed_p, lapsed_g):
    calls = [proj, glob_]

    def fake_load(*_a, **_k):
        return calls.pop(0)

    # lifetimes: project and global are told apart by the argument order of the loader
    lifetimes = [Life(lapsed_p), Life(lapsed_g)]
    with (
        mock.patch.object(records, "load_memories", fake_load),
        mock.patch.object(records, "memory_folder", lambda p, e=None: p),
        mock.patch.object(records, "global_memories_root", return_value=Path("/g")),
        mock.patch.object(prompt, "parent_claims", return_value=parents_of(folders)),
        mock.patch.object(prompt, "datetime", FakeDatetime),
        mock.patch.object(prompt, "load_background", side_effect=lifetimes),
    ):
        return prompt.recorded_lines(Path("/x"))


def parent_claim_cases(parent_a, parent_b):
    cases = []
    for folders in ([parent_a, parent_b], [], [parent_a], [parent_b, parent_a]):
        folders_copy = [list(f) for f in folders]
        cases.append({
            "folders": [[spec_json(s) for s in _specs_of(f)] for f in folders_copy],
            "claims": parents_of(folders_copy),
        })
    return cases


def recorded_cases_of(  # ruff: ignore[too-many-arguments, too-many-positional-arguments] - generator
    project_specs, global_specs, project, glob, parent_a, parent_b
):
    cases = []
    for lapsed_p, lapsed_g in [(60, 60), (0, 5), (None, None)]:
        got_lines, got_handles = recorded_of(
            list(project), list(glob), [list(parent_a), list(parent_b)], lapsed_p, lapsed_g
        )
        cases.append({
            "project": [spec_json(s) for s in project_specs],
            "global": [spec_json(s) for s in global_specs],
            "folders": [
                [spec_json(s) for s in _specs_of(parent_a)],
                [spec_json(s) for s in _specs_of(parent_b)],
            ],
            "lapsed_project": lapsed_p or 0,
            "lapsed_global": lapsed_g or 0,
            "lines": got_lines,
            "handles": list(got_handles.items()),
        })
    return cases


def listed_cases():
    listed = []
    for n in (0, 1, 99, 100, 101, 150, 250):
        lines = [
            "m:a\tone",
            "g:b\ttwo",
            "(general)\tthree",
            *[f"{prompt.PARENT_LINE}p{i}" for i in range(n)],
        ]
        listed.append({"lines": lines, "listed": prompt._listed(lines)})
        mixed = [f"{prompt.PARENT_LINE}x{i}" if i % 3 == 0 else f"m:h{i}\tc" for i in range(n)]
        listed.append({"lines": mixed, "listed": prompt._listed(mixed)})
    return listed


def prompt_cases():
    project_specs = MEMORY_SPECS
    global_specs = [{**s, "handle": "g-" + s["handle"]} for s in MEMORY_SPECS[:10]]
    project = make_memories(project_specs)
    glob = make_memories(global_specs, "global")
    parent_a = make_memories([
        MEMORY_SPECS[0],
        MEMORY_SPECS[11],
        MEMORY_SPECS[12],
        MEMORY_SPECS[13],
        MEMORY_SPECS[8],
    ])
    parent_b = make_memories([MEMORY_SPECS[7], MEMORY_SPECS[1], MEMORY_SPECS[9]])
    return (
        parent_claim_cases(parent_a, parent_b),
        recorded_cases_of(project_specs, global_specs, project, glob, parent_a, parent_b),
        listed_cases(),
    )


_SPEC_BY_ID: dict = {}


def _specs_of(folder):
    by_handle = {s["handle"]: s for s in MEMORY_SPECS}
    return [by_handle[m.handle] for m in folder]


class Rep:
    """A file made of one unit repeated: the golden stores the unit and the count."""

    def __init__(self, unit: bytes, times: int) -> None:
        self.unit, self.times = unit, times

    def data(self) -> bytes:
        return self.unit * self.times


def rules_cases():
    cases = []
    layouts = {
        "none": {},
        "project": {"proj/CLAUDE.md": b"project rules\n\n\n"},
        "all": {
            "proj/CLAUDE.md": b"p claude\n",
            "proj/AGENTS.md": b"p agents\r\nsecond\r\n",
            "cfg/CLAUDE.md": b"user rules\n",
        },
        "blank": {"proj/CLAUDE.md": b"  \n\t\n", "proj/AGENTS.md": b"", "cfg/CLAUDE.md": b"ok\n"},
        "bad_utf8": {"proj/CLAUDE.md": b"caf\xe9 \xff done\n"},
        "huge": {"proj/CLAUDE.md": Rep(b"line of rules\n", 4000), "cfg/CLAUDE.md": b"fine\n"},
        "exact": {"proj/CLAUDE.md": Rep(b"x", 30000), "proj/AGENTS.md": Rep(b"y", 30001)},
        "exact_nl": {"proj/CLAUDE.md": b"x" * 29999 + b"\n\n\n" + b"z" * 10},
        "multibyte": {
            "proj/CLAUDE.md": Rep("\u00e9\u4e2d".encode(), 20000),
            "cfg/CLAUDE.md": Rep("\U0001f642".encode(), 30001),
        },
        "crlf_cut": {"proj/CLAUDE.md": Rep(b"ab\r\n", 15000)},
        "lone_cr": {"proj/CLAUDE.md": Rep(b"ab\rcd\r", 6000)},
        "folder_named_file": {"proj/CLAUDE.md/": b""},
    }
    for name, files in layouts.items():
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "proj").mkdir()
            (root / "cfg").mkdir()
            for rel, data in files.items():
                if rel.endswith("/"):
                    (root / rel).mkdir(parents=True)
                else:
                    (root / rel).write_bytes(data.data() if isinstance(data, Rep) else data)
            os.environ["CLAUDE_CONFIG_DIR"] = str(root / "cfg")
            try:
                got, cut = prompt.rules_text(root / "proj")
            finally:
                del os.environ["CLAUDE_CONFIG_DIR"]
        cases.append({
            "name": name,
            "files": {
                k: ([b64(v.unit), v.times] if isinstance(v, Rep) else b64(v))
                for k, v in files.items()
            },
            "text": got,
            "cut": cut,
        })
    return cases


def session_cases():
    work = Path("/nonexistent-capture-golden/work")
    settings = Path("/nonexistent-capture-golden/settings.json")
    cmd = prompt.session_cmd("claude", work, settings, "sonnet", 0.5)
    return {
        "work": str(work),
        "settings": str(settings),
        "model": "sonnet",
        "budget": 0.5,
        "argv": cmd,
        "brief": prompt.BRIEF,
    }


# --- apply --------------------------------------------------------------------------------------------------


def done(code, stdout) -> subprocess.CompletedProcess:
    return subprocess.CompletedProcess([], code, stdout)


def kept_items():
    base = {
        "kind": "lesson",
        "signal": "owner_correction",
        "reach": "project",
        "weight": "medium",
        "form": "recommendation",
        "claim": "-starts with a dash and has \u201cquotes\u201d",
        "context": "when it applies",
        "evidence": "words from the owner",
        "same_as": None,
    }
    items = [base, *({**base, "signal": sig} for sig in ex.SIGNALS)]
    items.extend([
        {**base, "same_as": "m:abc"},
        {**base, "same_as": "g:xyz"},
        {**base, "kind": "decision", "reach": "project", "weight": "strong", "form": "suggestion"},
        {**base, "claim": "multi\nline\tclaim", "context": ""},
    ])
    return items


def apply_cases():  # ruff: ignore[complex-structure] - one branch per kind of case
    apply.MEM = ["MEM", "--flag"]
    items = kept_items()
    commands = []
    for item in items:
        for day in (None, "2026-12-01", ""):
            row = {"item": item, "day": day, "session": "session abc-123"}
            if item["same_as"] and not item["same_as"].startswith("g:"):
                row["confirm"] = apply._confirm_cmd(item, "session abc-123", day)
            if not item["same_as"]:
                cmd, body = apply._remember_cmd(item, "session abc-123", day)
                row["remember"] = cmd
                row["body"] = body
            row["seen_on"] = apply._seen_on(day)
            commands.append(row)
    results = []
    stdouts = [
        "",
        "m:handle\tremembered\n",
        "m:handle\tsighting\n",
        "m:handle\tcase\n",
        "m:handle\talready counted\n",
        "m:handle\tsomething else\n",
        "m:handle",
        "m:h\tx\ny\tz",
        "   \n\nm:handle\tsighting",
        "other\tsighting",
        "\tsighting",
        "m:handle\u2028x\tcase",
        "m:\tsighting\r\nrest",
        "m:handle \tsighting",
        "x\ty\tsighting",
    ]
    for item in (items[0], items[-4], items[-3]):
        for code in (0, 3, 4, 5, 6, 1, 2, 127, -9):
            for out in stdouts:
                got = apply._mem_result(item, done(code, out))
                results.append({"item": item, "code": code, "stdout": out, "result": list(got)})
    failed = [
        {"code": c, "reason": apply._failed_reason(done(c, ""))}
        for c in (0, 1, 2, 3, 4, 5, 6, 7, -1, 255)
    ]
    return commands, results, failed


def build():
    parts, counts, bodies, outcomes = pure_cases()
    parents, recorded, listed = prompt_cases()
    commands, results, failed = apply_cases()
    transcripts, extract = extract_cases()
    return {
        "transcripts": transcripts,
        "extract": extract,
        "parts": parts,
        "counts": counts,
        "bodies": bodies,
        "outcomes": outcomes,
        "validate": validate_cases(),
        "parent_claims": parents,
        "recorded": recorded,
        "listed": listed,
        "rules": rules_cases(),
        "session": session_cases(),
        "commands": commands,
        "mem_results": results,
        "failed": failed,
        "limits": {"extract": ex.EXTRACT_LIMIT, "marker": ex.LEFT_OUT_MARKER},
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    text = json.dumps(build(), ensure_ascii=True, indent=0, sort_keys=False) + "\n"
    if args.check:
        same = OUT.read_text() == text
        print("up to date" if same else "STALE")
        return 0 if same else 1
    OUT.write_text(text)
    print(f"wrote {OUT} ({len(text)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
