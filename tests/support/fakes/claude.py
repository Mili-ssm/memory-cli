"""A fake `claude` for the tests of the sessions the engine starts (`claude -p ... --output-format stream-json`):
it prints the stream's closing `result` event from a plan of steps, and logs every call. A boundary fake: a real
process behind the `--claude` flag or `CLAUDE_CODE_EXECPATH`, which no engine-side seam replaces.

Call number `n` plays step `n` of the plan, then the `default` step once the steps run out; with no `default`, a
call past the steps fails (exit 1, stderr names the step), so a test that forgot to plan an answer fails. A step is a dict:
`result` (the final text, default "done" for a planned step), `error` (the result event is an error), `cost` (`total_cost_usd`,
default 0.03), `usage` (`modelUsage`, default empty: {model: {"costUSD": ...}}), `events` (stream-json lines printed before the result), `copy` and `write` ({file: source path} and
{file: text}, written in the session's folder), `py` (Python run in that folder after them, with `argv` and `os`,
`json`, `shutil`, `sys` in scope: the session's own work, such as answering from a file it reads), `stderr`
(text), `silent` (no output, exit 0), `exit` (a return code other than 0 right after the files: no result) and
`never` (fail before anything is logged: the fake must not be called). Every other call appends
`{argv, env, cwd, files, settings}` to the log file (`env`: `HOME`, the `MEM_*` and `CLAUDE_CODE_DISABLE_*` variables and `CLAUDE_PLUGIN_ROOT` when set, so a test can prove a start removed it): `files` are those in the session's folder before it works,
`settings` the text of the file `--settings` names."""

from __future__ import annotations

import json
from typing import TYPE_CHECKING

from support.executables import WINDOWS, write_fake

if TYPE_CHECKING:
    from pathlib import Path

    import pytest

SCRIPT = """import json, os, shutil, sys
plan = json.load(open(os.environ["FAKE_CLAUDE_PLAN"]))
count_file = os.environ["FAKE_CLAUDE_COUNT"]
n = int(open(count_file).read()) if os.path.exists(count_file) else 0
argv = sys.argv[1:]
steps = plan["steps"]
step = steps[n] if n < len(steps) else plan["default"]
if step is None:
    sys.exit(f"fake claude: no step planned for call {n + 1} (the plan has {len(steps)} and no default)")
if step.get("never"):
    sys.exit("the fake must not be called")
open(count_file, "w").write(str(n + 1))
entry = {"argv": argv, "env": {k: v for k, v in os.environ.items() if k in ("HOME", "CLAUDE_PLUGIN_ROOT") or k.startswith(("MEM_", "CLAUDE_CODE_DISABLE_"))}, "cwd": os.getcwd(), "files": sorted(os.listdir("."))}
if "--settings" in argv:
    entry["settings"] = open(argv[argv.index("--settings") + 1]).read()
with open(os.environ["FAKE_CLAUDE_LOG"], "a") as f:
    f.write(json.dumps(entry) + "\\n")
if step.get("silent"):
    sys.exit(0)
for name, src in step.get("copy", {}).items():
    shutil.copy(src, name)
for name, text in step.get("write", {}).items():
    open(name, "w").write(text)
if step.get("py"):
    exec(step["py"])
if step.get("stderr"):
    print(step["stderr"], file=sys.stderr)
if step.get("exit"):
    sys.exit(step["exit"])
for e in step.get("events", []):
    print(json.dumps(e))
print(json.dumps({"type": "result", "is_error": step.get("error", False), "result": step.get("result", "done"),
                  "total_cost_usd": step.get("cost", 0.03), "modelUsage": step.get("usage", {})}))
"""


class FakeClaude:
    """The paths of a fake in `folder`, and reading its log: building one writes nothing; `install` does."""

    def __init__(self, folder: Path) -> None:
        self.folder = folder
        self.binary = folder / (
            "fake-claude.exe" if WINDOWS else "fake-claude"
        )  # what `install` writes
        self.plan_file = folder / "claude-plan.json"
        self.count_file = folder / "claude-count"
        self.log_file = folder / "claude-log.jsonl"

    def install(self) -> None:
        """Write the script and an empty plan, and forget earlier calls: every call fails until a plan is set."""
        self.binary = write_fake(self.folder, "fake-claude", SCRIPT)
        self.count_file.unlink(missing_ok=True)
        self.log_file.unlink(missing_ok=True)
        self.plan()

    def plan(self, *steps: dict, default: dict | None = None) -> None:
        """The steps by call number, then `default`; with no default an unplanned call fails."""
        plan = {"steps": list(steps), "default": default}
        self.plan_file.write_text(json.dumps(plan), encoding="utf-8")

    @property
    def calls(self) -> list[dict]:
        if not self.log_file.exists():
            return []
        return [json.loads(ln) for ln in self.log_file.read_text(encoding="utf-8").splitlines()]

    @property
    def argvs(self) -> list[list[str]]:
        return [c["argv"] for c in self.calls]


def install(folder: Path, monkeypatch: pytest.MonkeyPatch) -> FakeClaude:
    """A fake `claude` whose plan, count and log are in `folder`, found through the `FAKE_CLAUDE_*` variables."""
    fake = FakeClaude(folder)
    fake.install()
    monkeypatch.setenv("FAKE_CLAUDE_PLAN", str(fake.plan_file))
    monkeypatch.setenv("FAKE_CLAUDE_COUNT", str(fake.count_file))
    monkeypatch.setenv("FAKE_CLAUDE_LOG", str(fake.log_file))
    return fake
