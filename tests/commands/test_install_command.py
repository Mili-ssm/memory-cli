"""`mem install-command` (refuses; `--remove` deletes old launchers) and the plugin-root record (ADR 0036)."""

import io
import os
import shlex
import sys
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.commands import hooks, install
from memory_cli.core import resources

USAGE_ERROR = 2


@pytest.fixture
def home(tmp_path, monkeypatch):
    h = tmp_path / "home"
    h.mkdir()
    monkeypatch.setenv("HOME", str(h))
    monkeypatch.delenv("XDG_STATE_HOME", raising=False)
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("PATH", "/usr/bin:/bin")  # no `mem` on PATH
    return h


def _install(bin_dir: Path, *extra: str) -> int:
    return mem.main(["install-command", "--bin-dir", str(bin_dir), *extra])


@pytest.fixture
def plugin(tmp_path, monkeypatch):
    """A plugin folder that the engine takes for the one it runs from."""
    root = tmp_path / "plugin"
    (root / "bin").mkdir(parents=True)
    monkeypatch.setattr(resources, "plugin_root", lambda: root)
    return root


def _launcher(bin_dir: Path, name: str) -> Path:
    """A launcher as an older plugin wrote it: the marker on the second line."""
    bin_dir.mkdir(parents=True, exist_ok=True)
    target = bin_dir / name
    target.write_text(f"#!/usr/bin/env bash\n{install.MARKER}\nexit 127\n")
    return target


def test_install_refuses_with_or_without_a_plugin(tmp_path, home, plugin, monkeypatch, capsys):
    for root in (plugin, None):
        monkeypatch.setattr(resources, "plugin_root", lambda root=root: root)
        assert _install(tmp_path / "bin") == USAGE_ERROR
        assert capsys.readouterr().err == (
            "mem: install-command no longer creates launchers; install the CLI with: uv tool install memory-cli\n"
        )
    assert not (tmp_path / "bin").exists()


def test_remove_deletes_only_launchers_that_carry_the_marker(tmp_path, home, capsys):
    bin_dir = tmp_path / "bin"
    for name in ("mem", "mem-synthesize"):
        _launcher(bin_dir, name)
    foreign = bin_dir / "mem-research"
    foreign.write_text("#!/bin/sh\necho mine\n")
    assert (
        _install(bin_dir, "--remove") == 0
    )  # a chain `--remove; uv tool install` never stops early
    assert "not an agent-memory launcher" in capsys.readouterr().err
    assert sorted(p.name for p in bin_dir.iterdir()) == ["mem-research"]
    assert foreign.read_text() == "#!/bin/sh\necho mine\n"


@pytest.mark.inprocess_only
def test_a_failed_removal_is_reported_and_the_others_still_go(tmp_path, home, monkeypatch, capsys):
    bin_dir = tmp_path / "bin"
    for name in install.LAUNCHERS:
        _launcher(bin_dir, name)
    real_unlink = Path.unlink

    def unlink(self, *args, **kwargs):
        if self.name == "mem-research":
            raise PermissionError(13, "Permission denied")
        real_unlink(self, *args, **kwargs)

    monkeypatch.setattr(Path, "unlink", unlink)
    assert _install(bin_dir, "--remove") == 1
    assert (
        f"mem: could not remove {bin_dir / 'mem-research'}: Permission denied\n"
        in capsys.readouterr().err
    )
    assert [p.name for p in bin_dir.iterdir()] == ["mem-research"]


def test_remove_is_idempotent(tmp_path, home):
    _launcher(tmp_path / "bin", "mem")
    assert _install(tmp_path / "bin", "--remove") == 0
    assert not any((tmp_path / "bin").iterdir())
    assert _install(tmp_path / "bin", "--remove") == 0


def test_record_root_writes_once_and_skips_a_symlink(tmp_path, home, plugin):
    record = tmp_path / "data" / install.RECORD_NAME
    install.record_root()
    assert record.read_text() == str(plugin)
    ino = record.stat().st_ino
    install.record_root()
    assert record.stat().st_ino == ino  # unchanged content: not rewritten
    record.unlink()
    victim = tmp_path / "victim"
    victim.write_text("keep")
    record.symlink_to(victim)
    install.record_root()
    assert victim.read_text() == "keep" and record.is_symlink()


def test_record_root_writes_nothing_without_a_plugin(tmp_path, home, monkeypatch):
    monkeypatch.setattr(resources, "plugin_root", lambda: None)
    install.record_root()
    assert not (tmp_path / "data").exists()


def test_record_root_never_raises(tmp_path, home, plugin):
    (tmp_path / "data").write_text("a file where the folder should be")
    assert install.record_root() is None
    assert (tmp_path / "data").read_text() == "a file where the folder should be"


def test_record_root_refuses_a_symlinked_state_folder(tmp_path, home, plugin):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    (tmp_path / "data").symlink_to(elsewhere)
    install.record_root()
    assert list(elsewhere.iterdir()) == []


def _codex_text(monkeypatch, capsys) -> str:
    monkeypatch.setattr("sys.stdin", io.StringIO("{}"))
    assert mem.main(["session-index", "--hook"]) == 0
    return capsys.readouterr().out


@pytest.mark.inprocess_only
def test_codex_hint_only_for_codex_without_a_command_on_path(
    tmp_path, home, plugin, monkeypatch, capsys
):
    monkeypatch.setenv("MEM_HOST", "codex")
    mem_cmd = shlex.quote(str(plugin / "bin" / "mem"))
    hint = f"memory: mem is not installed as a command; run it as {mem_cmd}, or install the CLI once: uv tool install memory-cli"
    assert hint in _codex_text(monkeypatch, capsys)
    launcher = _launcher(
        home / "bin", "mem.cmd" if sys.platform == "win32" else "mem"
    )  # PATHEXT on Windows
    launcher.chmod(0o755)
    monkeypatch.setenv("PATH", os.pathsep.join([str(launcher.parent), "/usr/bin", "/bin"]))
    assert "not installed as a command" not in _codex_text(monkeypatch, capsys)
    monkeypatch.delenv("MEM_HOST")
    monkeypatch.setenv("PATH", "/usr/bin:/bin")
    assert "not installed as a command" not in _codex_text(monkeypatch, capsys)


@pytest.mark.parametrize(
    ("host", "expected"),
    [(None, "claude"), ("codex", "codex"), ("Codex", "claude"), ("", "claude")],
)
def test_host_is_codex_only_when_the_hook_says_so(monkeypatch, host, expected):
    if host is None:
        monkeypatch.delenv("MEM_HOST", raising=False)
    else:
        monkeypatch.setenv("MEM_HOST", host)
    assert hooks._host() == expected
