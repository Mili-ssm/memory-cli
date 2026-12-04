from types import SimpleNamespace

import pytest
from memory_cli import mem
from memory_cli.core import mem_child
from memory_cli.synthesize import backfill as sb
from memory_cli.synthesize import references as bf
from memory_cli.synthesize import run as sr
from memory_cli.synthesize import topics
from support.fakes import claude as claude_fake
from support.launch import run_entry

A = "../knowledge/computing/attention-replaces-recurrence.md"
B = "../literature/computing/2017-vaswani-attention.md"
ALPHA = (
    f"First plain sentence   here. Second one is backed.[a]({A}) Third has [an inline one]({B}) in it.\n\n"
    "| col | val |\n|---|---|\n| row | x |\n\n"
    f"Sources: [attention]({A}), [vaswani]({B}), experience 2026-11-17"
)
BETA = f"Beta says something plain.\n\nSources: [vaswani]({B})"
GAMMA = "Gamma says one thing. Gamma says another.\n\nSources: experience 2026-11-17"


def text_file(tmp_path, text, name="body.md"):
    path = tmp_path / name
    path.write_text(text, encoding="utf-8")
    return str(path)


@pytest.fixture
def store(hub_root, tmp_path, monkeypatch):
    """The fixture store with a synthesis `attention` (parts Alpha, Beta, Gamma), and `mem_child.mem` run in process."""

    def fake_mem(root, env, *args, stdin=None):
        return run_entry(mem.main, ["--root", str(root), *args], stdin=stdin)

    monkeypatch.setattr(mem_child, "mem", fake_mem)
    assert (
        fake_mem(
            hub_root,
            {},
            "synthesis",
            "new",
            "--title",
            "Attention",
            "--topics",
            "ml",
            "--slug",
            "attention",
            "--summary-file",
            text_file(tmp_path, "How attention works here.\n", "s.md"),
        ).returncode
        == 0
    )
    for name, text in (("Alpha", ALPHA), ("Beta", BETA), ("Gamma", GAMMA)):
        done = fake_mem(
            hub_root,
            {},
            "synthesis",
            "add",
            "s:attention",
            "--section",
            name,
            "--body-file",
            "-",
            stdin=text + "\n",
        )
        assert done.returncode == 0, done.stderr
    return hub_root


def synthesis_text(root):
    return (root / "syntheses" / "attention.md").read_text(encoding="utf-8")


FAILURES = {
    "error": {"error": True, "result": "boom", "cost": 0.01},
    "silent": {"silent": True},
}


@pytest.fixture
def ms():
    """The names the tests read, from the modules that define them (`bf` is `synthesize.references`)."""
    return SimpleNamespace(
        run=topics.run,
        run_backfill=sb.run_backfill,
        done_file=sb.done_file,
        ESTIMATE_PER_BACKFILL=sr.ESTIMATE_PER_BACKFILL,
        bf=bf,
    )


@pytest.fixture
def fake(tmp_path, monkeypatch):
    return claude_fake.install(tmp_path, monkeypatch).binary


def sessions(tmp_path):
    return claude_fake.FakeClaude(tmp_path).argvs


def answer(tmp_path, text):
    """Every session from now on answers `text`."""
    claude_fake.FakeClaude(tmp_path).plan(default={"result": text, "cost": 0.02})


def fail_session(tmp_path, mode):
    """Every session from now on fails as `mode` says (`error` or `silent`)."""
    claude_fake.FakeClaude(tmp_path).plan(default=FAILURES[mode])
