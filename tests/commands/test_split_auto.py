"""`entry.split_auto.run_locked` with a fake `headless.run_raw` that answers from a queue (no real Claude)."""

import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.core import headless, mem_child
from memory_cli.entry import split_auto
from split_world import world  # ruff: ignore[unused-import]
from support.isolation import child_basics

pytestmark = pytest.mark.slow

PARENT = "General introduction.\n\nSources: [n5](../knowledge/test/n5.md)"
GROUP = "cd" * 16
FAKE_COST = 0.02
EXIT_INJECTED = 77


def stream(answer, cost=FAKE_COST, known=True):
    event = {"type": "result", "is_error": False, "result": answer, "modelUsage": {}}
    if known:
        event["total_cost_usd"] = cost
    return json.dumps(event)


class Fake:
    """Answers each session from a queue of callables or strings; records the argv of every session."""

    def __init__(self, monkeypatch, *steps):
        self.steps, self.argvs = list(steps), []
        monkeypatch.setattr(split_auto.headless, "run_raw", self)

    def __call__(self, cmd, **_kw):
        self.argvs.append(cmd)
        step = self.steps.pop(0)
        return headless.Raw(str(step(cmd) if callable(step) else step), False)


def digest_in(cmd):
    found = re.search(r'"digest": "([0-9a-f]{64})"', cmd[cmd.index("-p") + 1])
    assert found
    return found.group(1)


def editor(body, **over):
    data = {"parent_text": PARENT, "child_heading": "Details", "child_text": body, **over}
    return stream(json.dumps(data))


def approve_text(cmd):
    return json.dumps({"digest": digest_in(cmd), "verdict": "approve"})


def approve(cmd):
    return stream(approve_text(cmd))


def snapshot(root):
    skip = {".split-recovery"}  # the lock file a split attempt leaves
    return {p: p.read_bytes() for p in root.rglob("*") if p.is_file() and not skip & set(p.parts)}


def run(root):
    return split_auto.run_locked(root, "claude", 1.0)


def test_valid_proposal_applies_and_undo_restores(world, monkeypatch):
    root, body, _ = world
    fake = Fake(monkeypatch, editor(body), approve)
    before = snapshot(root)
    result = run(root)
    assert result.group and result.undo
    assert not result.failures and result.cost_known
    assert result.cost == pytest.approx(2 * FAKE_COST)
    assert re.fullmatch(r"[0-9a-f]{32}", result.group)
    assert result.undo == f"mem synthesis split --undo {result.group}"
    assert (root / "syntheses/child.md").exists()
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()
    models = [c[c.index("--model") + 1] for c in fake.argvs]
    assert models == ["sonnet", "haiku"]
    for argv in fake.argvs:
        assert not argv[argv.index("--tools") + 1]
    undone = mem_child.mem(root, child_basics(), "synthesis", "split", "--undo", result.group)
    assert undone.returncode == 0
    after = snapshot(root)
    skip = {".split-history", ".split-recovery"}
    assert {p: b for p, b in after.items() if not skip & set(p.parts)} == before


def abstain(cmd):
    return stream(json.dumps({"digest": digest_in(cmd), "verdict": "abstain"}))


def test_checker_abstention_is_a_recorded_decision_not_a_failure(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), abstain)
    before = snapshot(root)
    result = run(root)
    assert result.group is None and result.declined and not result.failures
    declined = split_auto.state_folder(root) / split_auto.DECLINED
    assert len(json.loads(declined.read_text())) == 1
    skip = {declined}
    assert {p: b for p, b in snapshot(root).items() if p not in skip} == before


def test_declined_candidate_is_skipped_while_its_snapshot_is_unchanged(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), abstain)
    run(root)
    fake = Fake(monkeypatch)  # any session would pop from an empty queue
    again = run(root)
    assert not fake.argvs and not again.failures and again.cost == 0 and not again.declined


def test_declined_candidate_is_proposed_again_after_its_snapshot_changes(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), abstain)
    run(root)
    note = root / "knowledge/test/n5.md"
    before = mem_child.mem(
        root, child_basics(), "synthesis", "split", "--candidate", "s:parent#part", "child"
    )
    note.write_text(note.read_text() + "\nA new line.\n")
    after = mem_child.mem(
        root, child_basics(), "synthesis", "split", "--candidate", "s:parent#part", "child"
    )
    if (
        json.loads(before.stdout)["proposal"]["expected"]
        == json.loads(after.stdout)["proposal"]["expected"]
    ):
        pytest.skip("this edit does not change the snapshot")
    fake = Fake(monkeypatch, editor(body), abstain)
    assert run(root).declined and not fake.steps


def test_wrong_digest_does_not_apply(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), stream(json.dumps({"digest": "0" * 64, "verdict": "approve"})))
    before = snapshot(root)
    result = run(root)
    assert result.group is None and result.failures
    assert snapshot(root) == before


def test_stale_snapshot_is_refused(world, monkeypatch):
    root, body, _ = world

    def change_store(_cmd):
        note = root / "knowledge/test/n5.md"
        note.write_text(note.read_text().replace("[root]", "[child]"))
        return editor(body)

    Fake(monkeypatch, change_store, approve)
    result = run(root)
    assert result.group is None and any("preview refused" in f for f in result.failures)
    assert not (root / "syntheses/child.md").exists()


def test_refused_proposal_is_declined_for_its_snapshot(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body, parent_text="The details live elsewhere.\n\nSources: none"))
    before = snapshot(root)
    result = run(root)
    assert result.declined and any("preview refused" in f for f in result.failures)
    assert snapshot(root) == before
    again = Fake(monkeypatch)  # an unchanged snapshot is not proposed, nor paid for, again
    second = run(root)
    assert (again.argvs, second.failures, second.group) == ([], [], None)


def test_ambiguous_candidate_starts_no_session(world, monkeypatch):
    root, _, _ = world
    for i in range(5):
        p = root / f"knowledge/test/n{i}.md"
        p.write_text(p.read_text().replace("[child]", "[child, other]"))
    fake = Fake(monkeypatch)
    before = snapshot(root)
    result = run(root)
    assert fake.argvs == [] and not result.failures and result.group is None
    assert snapshot(root) == before
    log = next(split_auto.state_folder(root).glob("*/log.txt")).read_text()
    assert "skipped" in log


def test_no_candidate_is_logged_not_failed(world, monkeypatch):
    root, _, _ = world
    (root / "knowledge/test/n0.md").write_text(
        (root / "knowledge/test/n0.md").read_text().replace("[child]", "[root]")
    )
    fake = Fake(monkeypatch)
    result = run(root)
    assert fake.argvs == [] and not result.failures


def test_unknown_editor_spend_stops_before_the_checker(world, monkeypatch):
    root, body, _ = world
    fake = Fake(monkeypatch, stream(editor_text(body), known=False), approve)
    result = run(root)
    assert len(fake.argvs) == 1 and result.group is None
    assert not result.cost_known and result.failures


def editor_text(body):
    return json.dumps({"parent_text": PARENT, "child_heading": "Details", "child_text": body})


def test_spend_above_remaining_stops(world, monkeypatch):
    root, body, _ = world
    fake = Fake(monkeypatch, stream(editor_text(body), cost=5.0), approve)
    result = run(root)
    assert len(fake.argvs) == 1 and result.group is None and "budget spent" in result.failures


def test_oversized_input_is_refused_before_a_session(world, monkeypatch):
    root, _, _ = world
    monkeypatch.setattr(split_auto.integrate, "MAX_INPUT_BYTES", 10)
    fake = Fake(monkeypatch)
    result = run(root)
    assert fake.argvs == [] and any("refused" in f for f in result.failures)


def write_intent(root, group, part="s:parent#part"):
    folder = split_auto.state_folder(root)
    folder.mkdir(parents=True, exist_ok=True)
    (folder / split_auto.INTENT).write_text(
        json.dumps({"group": group, "part": part, "topic": "child", "digest": "x"})
    )
    return folder / split_auto.INTENT


def test_committed_group_is_reported_not_reapplied(world, monkeypatch, tmp_path):
    root, body, _ = world
    proposal = json.loads(
        mem_child.mem(
            root, child_basics(), "synthesis", "split", "--candidate", "s:parent#part", "child"
        ).stdout
    )["proposal"]
    proposal.update(parent_text=PARENT, child_heading="Details", child_text=body)
    file = tmp_path / "p.json"
    file.write_text(json.dumps(proposal))
    assert (
        mem_child.mem(
            root, child_basics(), "synthesis", "split", "--apply", str(file), "--group", GROUP
        ).returncode
        == 0
    )
    intent = write_intent(
        root, GROUP
    )  # the run stopped after the commit, before deleting the intent
    fake = Fake(monkeypatch)
    after_commit = snapshot(root)
    result = run(root)
    assert fake.argvs == [] and not result.failures
    assert result.group == GROUP and (result.undo or "").endswith(GROUP)
    assert not intent.exists() and snapshot(root) == after_commit


def prepared_file(root, body, tmp_path):
    proposal = json.loads(
        mem_child.mem(
            root, child_basics(), "synthesis", "split", "--candidate", "s:parent#part", "child"
        ).stdout
    )["proposal"]
    proposal.update(parent_text=PARENT, child_heading="Details", child_text=body)
    file = tmp_path / "p.json"
    file.write_text(json.dumps(proposal))
    return file


def crash_apply(root, file, group):
    """A real `--apply` killed mid-write: leaves a pending `.split-recovery` journal."""
    code = (
        "import os, sys\nfrom memory_cli.core import safe_io\nfrom memory_cli import mem\nold = safe_io.replace_file\nn = 0\n"
        "def replace(*a, **kw):\n global n\n n += 1\n if n == 3: os._exit(77)\n return old(*a, **kw)\n"
        "safe_io.replace_file = replace\nsys.exit(mem.main(sys.argv[1:]))\n"
    )
    engine = Path(mem.__file__).parent.parent
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            code,
            "--root",
            str(root),
            "synthesis",
            "split",
            "--apply",
            str(file),
            "--group",
            group,
        ],
        env={**os.environ, "PYTHONPATH": str(engine)},
        cwd=engine,
        check=False,
    )
    assert result.returncode == EXIT_INJECTED


def test_pending_journal_is_recovered(world, monkeypatch, tmp_path):
    root, body, _ = world
    before = snapshot(root)
    crash_apply(root, prepared_file(root, body, tmp_path), GROUP)
    status = mem_child.mem(root, child_basics(), "synthesis", "split", "--status")
    assert json.loads(status.stdout)["pending"]
    intent = write_intent(root, GROUP)
    real, after_recover = mem_child.mem, []

    def spy(store, env, *args, **kw):
        found = real(store, env, *args, **kw)
        if args[:3] == ("synthesis", "split", "--recover"):
            assert found.returncode == 0
            after_recover.append(snapshot(root))
        return found

    monkeypatch.setattr(mem_child, "mem", spy)
    Fake(monkeypatch, editor(body), approve)
    result = run(root)
    assert after_recover == [before]
    assert not json.loads(real(root, child_basics(), "synthesis", "split", "--status").stdout)[
        "pending"
    ]
    assert not intent.exists() and result.group and result.group != GROUP


def test_intent_without_receipt_is_reconciled_before_a_new_split(world, monkeypatch):
    root, body, _ = world
    intent = write_intent(root, GROUP)
    Fake(monkeypatch, editor(body), approve)
    result = run(root)
    assert result.group and result.group != GROUP and not result.failures
    assert not intent.exists()
    assert not (root / ".split-history" / f"{GROUP}.json").exists()


def failing_apply(monkeypatch, apply_first):
    """`--apply` returns exit 2; with `apply_first` the real apply runs before (a commit whose exit was lost)."""
    real = mem_child.mem

    def spy(store, env, *args, **kw):
        if args[:3] == ("synthesis", "split", "--apply"):
            if apply_first:
                real(store, env, *args, **kw)
            return subprocess.CompletedProcess(args, 2, "", "boom")
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", spy)


def test_failed_apply_that_committed_is_reported_as_committed(world, monkeypatch):
    root, body, _ = world
    failing_apply(monkeypatch, apply_first=True)
    Fake(monkeypatch, editor(body), approve)
    result = run(root)
    assert result.group and result.undo and not result.failures
    assert (root / "syntheses/child.md").exists()
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()


def test_failed_apply_that_did_not_commit_is_a_visible_failure(world, monkeypatch):
    root, body, _ = world
    failing_apply(monkeypatch, apply_first=False)
    Fake(monkeypatch, editor(body), approve)
    before = snapshot(root)
    result = run(root)
    assert result.group is None and any("--apply failed" in f for f in result.failures)
    assert snapshot(root) == before
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()


def test_intent_removal_failure_keeps_the_committed_group(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), approve)
    real = Path.unlink

    def unlink(self, *a, **kw):
        if self.name == split_auto.INTENT:
            raise OSError("denied")
        return real(self, *a, **kw)

    monkeypatch.setattr(Path, "unlink", unlink)
    result = run(root)
    assert result.group and result.undo and any("not removed" in f for f in result.failures)
    assert (root / "syntheses/child.md").exists()


def test_unknown_checker_spend_applies_nothing(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), lambda c: stream(approve_text(c), known=False))
    before = snapshot(root)
    result = run(root)
    assert result.group is None and not result.cost_known and result.failures
    assert snapshot(root) == before
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()


def test_checker_spend_above_remaining_applies_nothing(world, monkeypatch):
    root, body, _ = world
    Fake(monkeypatch, editor(body), lambda c: stream(approve_text(c), cost=5.0))
    before = snapshot(root)
    result = run(root)
    assert result.group is None and "budget spent" in result.failures
    assert snapshot(root) == before
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()


def test_store_changed_after_the_checker_approved_is_refused(world, monkeypatch):
    root, body, _ = world

    def approve_then_change(cmd):
        note = root / "knowledge/test/n5.md"
        note.write_text(note.read_text().replace("[root]", "[child]"))
        return approve(cmd)

    Fake(monkeypatch, editor(body), approve_then_change)
    result = run(root)
    changed = snapshot(root)
    assert result.group is None and any("--apply failed" in f for f in result.failures)
    assert not (root / "syntheses/child.md").exists()
    assert not split_auto.state_folder(root).joinpath(split_auto.INTENT).exists()
    assert snapshot(root) == changed


def test_failed_recover_is_a_visible_failure(world, monkeypatch):
    root, _, _ = world
    intent = write_intent(root, GROUP)

    def spy(store, env, *args, **kw):
        out = json.dumps({"pending": True, "groups": []}) if args[2] == "--status" else ""
        return subprocess.CompletedProcess(args, 0 if args[2] == "--status" else 2, out, "boom")

    monkeypatch.setattr(mem_child, "mem", spy)
    fake = Fake(monkeypatch)
    result = run(root)
    assert fake.argvs == [] and result.failures and intent.exists()


def test_malformed_intent_is_kept_and_visible(world, monkeypatch):
    root, _, _ = world
    folder = split_auto.state_folder(root)
    folder.mkdir(parents=True)
    (folder / split_auto.INTENT).write_text("{not json")
    fake = Fake(monkeypatch)
    result = run(root)
    assert fake.argvs == [] and any("malformed" in f for f in result.failures)
    assert (folder / split_auto.INTENT).read_text() == "{not json"


def test_digest_covers_the_proposal():
    case = {"part": "p", "topic": "t", "parent_text": "a", "child_heading": "h", "child_text": "c"}
    assert (
        split_auto.digest_of(case)
        == hashlib.sha256(
            b'{"child_heading":"h","child_text":"c","parent_text":"a","part":"p","topic":"t"}'
        ).hexdigest()
    )
    assert split_auto.digest_of({**case, "child_text": "d"}) != split_auto.digest_of(case)
