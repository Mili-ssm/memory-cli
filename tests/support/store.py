import datetime
import os
from pathlib import Path
from typing import TypedDict, Unpack

import pytest

TODAY = datetime.date.today()


NOTE = """---
claim: {claim}
topics: [notes]
confidence: medium
level: intermediate
origin: literature
updated: 2026-11-07
---

## Claim

C.

## Evidence

E.
{tail}"""
FULL_TAIL = "\n## Applies when\n\nA.\n\n## Does not apply when\n\nB.\n"


def write_note(root, rel, text):
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def knowledge(claim, body="Body.", topics="[computing]"):
    return (
        f"---\nclaim: {claim}\ntopics: {topics}\nconfidence: low\norigin: experience\n"
        f"updated: 2026-11-07\n---\n\n## Claim\n\n{body}\n"
    )


def add(root, name, claim, body="Body.", topics="[computing]"):
    write_note(root, f"knowledge/computing/{name}.md", knowledge(claim, body, topics))
    return f"knowledge/computing/{name}.md"


def usage_log_path() -> Path:
    return Path(os.environ["MEM_DATA"]) / "usage" / "log.jsonl"


def days_ago(n):
    return (TODAY - datetime.timedelta(days=n)).isoformat()


@pytest.fixture
def gfolder(tmp_path, monkeypatch):
    folder = tmp_path / "gmem"
    monkeypatch.setenv("MEM_MEMORIES", str(folder))
    return folder


class PutFields(TypedDict, total=False):
    kind: str
    status: str
    created: str | None
    observed: int
    body: str
    extra: str


def put(folder, handle, claim, **fields: Unpack[PutFields]):
    kind = fields.get("kind", "lesson")
    status = fields.get("status", "active")
    created = fields.get("created")
    observed = fields.get("observed", 1)
    body = fields.get("body", "")
    extra = fields.get("extra", "")
    folder.mkdir(parents=True, exist_ok=True)
    text = (
        f"---\nkind: {kind}\nclaim: {claim}\ncreated: '{created or days_ago(1)}'\nobserved: {observed}\n"
        f"status: {status}\n{extra}---\n{body}"
    )
    (folder / f"{handle}.md").write_text(text, encoding="utf-8")
    return folder / f"{handle}.md"
