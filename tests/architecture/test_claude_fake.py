"""The contract of the shared fake `claude`: what a test relies on when it plans and reads it."""

import json
import subprocess

from support.fakes import claude as claude_fake


def call(fake, env=None):
    return subprocess.run(
        [str(fake.binary), "-p", "x"], capture_output=True, text=True, check=False, env=env
    )


def test_an_unplanned_call_fails_naming_the_step_and_is_not_logged(tmp_path, monkeypatch):
    fake = claude_fake.install(tmp_path, monkeypatch)
    done = call(fake)
    assert done.returncode != 0 and "no step planned for call 1" in done.stderr
    assert fake.calls == []


def test_a_planned_call_answers_and_logs_only_the_allowlisted_environment(tmp_path, monkeypatch):
    fake = claude_fake.install(tmp_path, monkeypatch)
    monkeypatch.setenv("MEM_STORE", "s")
    monkeypatch.setenv("SOME_SECRET", "hunter2")
    fake.plan({"result": "hi"})
    out = call(fake).stdout
    assert json.loads(out)["result"] == "hi"
    (entry,) = fake.calls
    assert entry["env"]["MEM_STORE"] == "s" and "SOME_SECRET" not in entry["env"]
    assert call(fake).returncode != 0  # past the steps, with no default


def test_reading_does_not_reset_and_a_second_install_does(tmp_path, monkeypatch):
    fake = claude_fake.install(tmp_path, monkeypatch)
    fake.plan(default={"result": "a"})
    call(fake)
    assert len(claude_fake.FakeClaude(tmp_path).calls) == 1
    assert call(claude_fake.FakeClaude(tmp_path)).returncode == 0
    claude_fake.install(tmp_path, monkeypatch)
    assert fake.calls == [] and call(fake).returncode != 0
