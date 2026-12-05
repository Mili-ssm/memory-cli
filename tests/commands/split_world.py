import pytest
from memory_cli.core import mem_child
from memory_cli.syntheses import units
from support.launch import inprocess_mem

FIVE = 5
SIX = 6


@pytest.fixture
def world(hub_root, monkeypatch):
    monkeypatch.setattr(mem_child, "mem", inprocess_mem)  # the engine's `mem` calls, run in process
    root = hub_root
    (root / "topics.yaml").write_text("root: {}\nchild:\n  parent: root\nother:\n  parent: root\n")
    folder = root / "knowledge" / "test"
    folder.mkdir()
    syn = root / "syntheses" / "parent.md"
    syn.parent.mkdir(exist_ok=True)
    refs = [f"[n{i}](../knowledge/test/n{i}.md)" for i in range(5)]
    body = "There were 42 cases. " + " ".join(refs) + "\n\nSources: " + ", ".join(refs)
    syn.write_text(
        "---\ntitle: Parent\ntopics: [root]\ncreated: '2026-01-01'\nupdated: '2026-01-01'\n---\n\n## Summary\n\nSummary.\n\n## Before\n\nBefore.\n\n## Part\n\n"
        + body
        + "\n\n## After\n\nAfter.\n"
    )
    for i in range(7):
        topic = "child" if i < FIVE else "root"
        (folder / f"n{i}.md").write_text(
            f"---\ntopics: [{topic}]\nclaim: Claim {i}\npart_of: parent#part\npart_of_hash: {units.fingerprint(body) if i < SIX else 'stale'}\n---\n\nNote.\n"
        )
    return root, body, refs
