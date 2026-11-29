"""Scenes for the background jobs run from an installed wheel: a store, a fake runner plan and the state the job leaves.

The fake `claude` is `support.fakes.claude`: its plan, counter and log are found through `FAKE_CLAUDE_*` in the child
environment. Every planned step also records the command line of the process that started it, so a test can tell which
interpreter ran the job."""

import datetime
import json
from pathlib import Path

from memory_cli.memories import records
from memory_cli.settle import state as settle_state
from support.capture import GOOD
from support.fakes.claude import FakeClaude

TODAY = datetime.date.today()
PARENT_LOG = "parents.log"
RECORD_PARENT = (  # a step's `py`: who started this fake (the job's own interpreter and arguments)
    "import pathlib, subprocess\n"
    "line = subprocess.run(['ps', '-o', 'command=', '-p', str(os.getppid())], capture_output=True, text=True).stdout.strip()\n"
    "with open(pathlib.Path(os.environ['FAKE_CLAUDE_LOG']).with_name('parents.log'), 'a') as f:\n"
    "    f.write(line + '\\n')\n"
)
OLD = "Use the build cache for every release build."
NEW = "Use the build cache for every release build today."
CLAIM = "Hand a subagent the check that tells it the task is done before it starts, and see whether it helps."
LESSON_A = (
    "Brief the subagent with the acceptance check before it starts, so it can tell when it is done."
)
LESSON_B = "Give a subagent the acceptance check first: with it the subagent can tell by itself when it is done."


class Fake:
    """A fake runner in `folder` and the environment that makes the job under test find it."""

    def __init__(self, folder: Path) -> None:
        self.claude = FakeClaude(folder)
        self.claude.install()
        self.env = {
            "FAKE_CLAUDE_PLAN": str(self.claude.plan_file),
            "FAKE_CLAUDE_COUNT": str(self.claude.count_file),
            "FAKE_CLAUDE_LOG": str(self.claude.log_file),
        }
        self.parents_file = folder / PARENT_LOG

    @property
    def binary(self) -> str:
        return str(self.claude.binary)

    @property
    def parents(self) -> list[str]:
        if not self.parents_file.exists():
            return []
        return self.parents_file.read_text(encoding="utf-8").splitlines()


def step(**fields) -> dict:
    """A plan step that also records its parent process."""
    return {**fields, "py": RECORD_PARENT + fields.get("py", "")}


def put_note(folder: Path, handle: str, claim: str, created: str) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{handle}.md").write_text(
        f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: 1\nstatus: active\n---\n",
        encoding="utf-8",
    )


def settle_state_dir(env: dict[str, str], store: Path) -> Path:
    return settle_state.settle_dir(Path(env["XDG_STATE_HOME"]) / "agent-memory", store)


def corroborate_state_dir(env: dict[str, str]) -> Path:
    return Path(env["XDG_STATE_HOME"]) / "agent-memory" / "corroborate"


def capture_state_dir(env: dict[str, str]) -> Path:
    return Path(env["XDG_STATE_HOME"]) / "agent-memory" / "capture"


SUPERSEDE_ALL = (
    "pairs = json.load(open('pairs.json'))\n"
    "json.dump([{'a': p['a'], 'b': p['b'], 'decision': 'supersede', 'reason': 'the newer one corrects it'}"
    " for p in pairs], open('verdicts.json', 'w'))\n"
)
GROUP_ALL = (  # the proposing session: one group with the lessons about the acceptance check
    "ids = [ln.split('\\t')[0] for ln in open('lessons.txt').read().splitlines() if 'acceptance check' in ln]\n"
    f"json.dump({{'groups': [{{'ids': ids, 'claim': {CLAIM!r}, 'context': 'when briefing a subagent'}}]}},"
    " open('groups.json', 'w'))\n"
)
APPROVE_ALL = (  # the verifying session: every group is the same lesson, faithful and general
    "n = sum(1 for ln in open('groups.txt').read().splitlines() if ln.startswith('group '))\n"
    "json.dump({'verdicts': [{'group': i, 'reason': 'both ask for the same', 'same': True, 'faithful': True,"
    " 'general': True} for i in range(1, n + 1)]}, open('verdicts.json', 'w'))\n"
)
CANDIDATES = {"write": {"candidates.json": json.dumps([GOOD])}}


def project_lessons(env: dict[str, str], tmp: Path) -> None:
    """Two project lessons of two sessions, registered, as the corroboration pass reads them."""
    projects = {}
    for name, claim, session in (("alpha-p-a", LESSON_A, "s1"), ("beta-p-b", LESSON_B, "s2")):
        project = tmp / name
        records.project_dir(project).mkdir(parents=True)
        records.write_memory(
            records.project_dir(project),
            "project",
            kind="lesson",
            claim=claim,
            body="b\n",
            today=TODAY,
            sources=[f"session {session}"],
            origin="transcript",
            reach="general",
            weight="light",
        )
        projects[project.name] = {"path": str(project), "seen": TODAY.isoformat()}
    data = Path(env["XDG_STATE_HOME"]) / "agent-memory"
    data.mkdir(parents=True)
    (data / "projects.json").write_text(json.dumps(projects), encoding="utf-8")
    Path(env["MEM_MEMORIES"]).mkdir(parents=True, exist_ok=True)
