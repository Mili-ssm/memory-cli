"""The hook inputs, projects and snapshots that `test_hook_post_compact_cli` and `test_compact_log_cli` share:
`mem hook post-compact` and `mem compact-log --hook` run one check."""

from __future__ import annotations

import os
import re
import shutil
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pathlib import Path

HELD_LIMIT = 1.5  # under the hook's own 2 s standard-input deadline: a call that reads first cannot end in time
Result = tuple[int, bytes, str, dict[str, bytes]]
BLOCK = "HANDOFF\ntask: t\nstate: s\nnext: n\nverified: v\nunverified: u\nplan: {plan}\n"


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
    "unknown-word-class-after-md": summary(block("plan.mdא")),
    "unknown-word-class-after-none": summary("not yet recorded: noneא\n"),
    "vowel-sign-after-md": summary(block("plan.md\u093e")),
    "vowel-sign-after-none": summary("not yet recorded: none\u093e\n"),
    "nul-in-plan": summary(block("a\x00.md")),
    "json-nan": {"compact_summary": "x", "n": float("nan")},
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


# What the native preflight refuses before standard input is read (exit 78 or 2): the binary answers it as Python does.
PREFLIGHT: dict[str, tuple[Any, dict[str, Any], bool]] = {
    "protocol-three": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "3"}}, True),
    "protocol-text": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "x"}}, True),
    "protocol-zeros": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "00"}}, True),
    "protocol-underscore": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "1_0"}}, True),
    "protocol-negative": (summary("x"), {"env": {"MEM_REQUIRE_PROTOCOL": "-2"}}, True),
    "protocol-too-many-digits": (
        summary("x"),
        {"env": {"MEM_REQUIRE_PROTOCOL": "0" * 5000 + "1"}},
        True,
    ),
    "bad-clock-pin": (
        summary("x"),
        {"env": {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "tomorrow"}},
        True,
    ),
}
# JSON text Python keeps and the reader cannot: the binary hands it to Python after standard input is read
LONE_SURROGATE = {"compact_summary": "\ud800"}
# a bad `--host` is Python's usage refusal, answered natively (`test_a_bad_host_is_refused_natively`)
BAD_HOST = {
    "host-other": ("post-compact", "--host", "other"),
    "host-missing-value": ("post-compact", "--host"),
}
