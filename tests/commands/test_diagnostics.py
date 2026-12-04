import json
import os
from pathlib import Path

from memory_cli import mem
from memory_cli.commands import diagnostics


def test_diagnostics_reads_store_and_sanitizes_hook_log(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("CODEX_HOME", str(tmp_path / "codex"))
    monkeypatch.setenv("MEM_HOST", "codex")
    store = tmp_path / "store"
    store.mkdir()
    monkeypatch.setenv("MEM_STORE", str(store))
    data = Path(os.environ["MEM_DATA"])
    (data / "hooks").mkdir(parents=True)
    (data / "hooks/log.jsonl").write_text(
        "invalid\n"
        + json.dumps({
            "host": "codex",
            "hook": "session-index",
            "t": "2026-01-01",
            "secret": "do not output",
        })
        + "\n{broken\n"
    )
    assert mem.main(["diagnostics"]) == 0
    out = capsys.readouterr().out
    report = json.loads(out)
    assert report["store"]["source"] == "MEM_STORE"
    assert report["store"]["readable"] is True
    assert report["hooks"]["last_observed"] == {
        "hook": "session-index",
        "time": "2026-01-01T00:00:00",
    }
    assert "do not output" not in out


def test_diagnostics_reads_a_session_start_record_like_a_session_end_one(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("MEM_HOST", "codex")
    monkeypatch.setenv("MEM_STORE", str(tmp_path))
    data = Path(os.environ["MEM_DATA"])
    (data / "hooks").mkdir(parents=True)
    (data / "hooks/log.jsonl").write_text(
        "".join(
            json.dumps({"host": "codex", "hook": hook, "t": day}) + "\n"
            for hook, day in (("session-end", "2026-01-01"), ("session-start", "2026-01-02"))
        )
    )
    assert mem.main(["diagnostics"]) == 0
    assert json.loads(capsys.readouterr().out)["hooks"]["last_observed"] == {
        "hook": "session-start",
        "time": "2026-01-02T00:00:00",
    }


def test_diagnostics_reports_no_plugin_or_manifest_for_standalone(tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(diagnostics, "PLUGIN", tmp_path / "standalone")
    monkeypatch.setenv("MEM_HOST", "codex")
    assert mem.main(["diagnostics"]) == 0
    report = json.loads(capsys.readouterr().out)
    assert report["host"] == "codex"
    assert report["plugin_path"] is None
    assert report["hooks"]["manifest"] is None
    assert report["hooks"]["configured"] == {}


def test_diagnostics_hints_that_host_facts_need_a_hook_only_when_the_host_is_unknown(
    tmp_path, monkeypatch, capsys
):
    for var in ("MEM_HOST", "CODEX_THREAD_ID"):
        monkeypatch.delenv(var, raising=False)
    assert mem.main(["diagnostics"]) == 0
    report = json.loads(capsys.readouterr().out)
    assert report["host"] == "unknown" and "only inside a plugin hook" in report["hint"]
    monkeypatch.setenv("MEM_HOST", "claude")
    assert mem.main(["diagnostics"]) == 0
    assert "hint" not in json.loads(capsys.readouterr().out)
