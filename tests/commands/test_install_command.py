"""`mem install-command` and the plugin-root record it follows (ADR 0036), run against a fake plugin folder."""

import io
import os
import shlex
import shutil
import subprocess
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.commands import hooks, install
from memory_cli.core import resources

EXEC_MODE = 0o755
NOT_FOUND = 127
USAGE_ERROR = 2
BASH = shutil.which("bash") or "bash"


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


def _fake_plugin(root: Path, tag: str) -> None:
    (root / "bin").mkdir(parents=True)
    for name in install.LAUNCHERS:
        exe = root / "bin" / name
        exe.write_text(f'#!/usr/bin/env bash\necho "{name}:{tag}:$*"\n')
        exe.chmod(0o755)


@pytest.fixture
def plugin(tmp_path, monkeypatch):
    """A plugin folder with launchers that the engine takes for the one it runs from."""
    root = tmp_path / "plugin"
    _fake_plugin(root, "p")
    monkeypatch.setattr(resources, "plugin_root", lambda: root)
    return root


def _run_launcher(launcher: Path, home: Path, tmp_path: Path):
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "MEM_DATA": str(tmp_path / "data")}
    return subprocess.run(
        [BASH, str(launcher), "a", "b"], env=env, capture_output=True, text=True, check=False
    )


def _run_guarded(launcher: Path, home: Path, tmp_path: Path):
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "MEM_DATA": str(tmp_path / "data")}
    return subprocess.run(
        ["timeout", "5", BASH, str(launcher)], env=env, capture_output=True, text=True, check=False
    )


def test_install_refuses_without_a_plugin_but_remove_still_works(
    tmp_path, home, plugin, monkeypatch, capsys
):
    bin_dir = tmp_path / "bin"
    assert _install(bin_dir) == 0  # installed while the plugin exists
    capsys.readouterr()
    monkeypatch.setattr(resources, "plugin_root", lambda: None)  # standalone: no plugin folder
    other = tmp_path / "other"
    assert _install(other) == USAGE_ERROR
    assert "requires the plugin launchers" in capsys.readouterr().err
    assert not other.exists()
    shutil.rmtree(plugin / "bin")  # a plugin folder without launchers is the same refusal
    monkeypatch.setattr(resources, "plugin_root", lambda: plugin)
    assert _install(other) == USAGE_ERROR
    assert _install(bin_dir, "--remove") == 0
    assert not any(bin_dir.iterdir())


def test_install_writes_an_executable_launcher_with_the_marker(tmp_path, home, plugin, capsys):
    bin_dir = tmp_path / "bin"
    assert _install(bin_dir) == 0
    out = capsys.readouterr()
    for name in install.LAUNCHERS:
        target = bin_dir / name
        assert os.access(target, os.X_OK) and target.stat().st_mode & 0o777 == EXEC_MODE
        assert target.read_text().splitlines()[1] == install.MARKER
        assert str(target) in out.out
    assert "not on PATH" in out.err
    assert _install(bin_dir) == 0  # idempotent


def test_install_refuses_a_foreign_file_and_remove_keeps_it(tmp_path, home, plugin, capsys):
    target = tmp_path / "bin" / "mem"
    target.parent.mkdir()
    target.write_text("#!/bin/sh\necho mine\n")
    assert _install(target.parent) == 1
    assert _install(target.parent, "--remove") == 1
    assert target.read_text() == "#!/bin/sh\necho mine\n"
    assert "not an agent-memory launcher" in capsys.readouterr().err


def test_a_foreign_file_blocks_only_its_own_launcher(tmp_path, home, plugin):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "mem-research").write_text("#!/bin/sh\necho mine\n")
    assert _install(bin_dir) == 1
    assert (bin_dir / "mem-research").read_text() == "#!/bin/sh\necho mine\n"
    assert (bin_dir / "mem").exists() and (bin_dir / "mem-synthesize").exists()
    assert _install(bin_dir, "--remove") == 1
    assert not (bin_dir / "mem").exists() and not (bin_dir / "mem-synthesize").exists()
    assert (bin_dir / "mem-research").exists()


def test_remove_deletes_our_launcher_and_is_idempotent(tmp_path, home, plugin):
    assert _install(tmp_path / "bin") == 0
    assert _install(tmp_path / "bin", "--remove") == 0
    assert not any((tmp_path / "bin").iterdir())
    assert _install(tmp_path / "bin", "--remove") == 0


@pytest.mark.slow
def test_each_launcher_runs_its_own_plugin_command(tmp_path, home, plugin):
    assert _install(tmp_path / "bin") == 0
    for name in install.LAUNCHERS:
        assert _run_launcher(tmp_path / "bin" / name, home, tmp_path).stdout == f"{name}:p:a b\n"


@pytest.mark.slow
@pytest.mark.parametrize(
    ("name", "suffix"),
    [("recorded", ""), ("recorded", "\n"), ("recorded", "\r\n"), ("with space", "\n")],
)
def test_launcher_follows_the_record_then_the_embedded_root_then_fails(
    tmp_path, home, plugin, name, suffix
):
    embedded, recorded = plugin, tmp_path / name
    _fake_plugin(recorded, "recorded")
    assert _install(tmp_path / "bin") == 0
    launcher = tmp_path / "bin" / "mem"
    (tmp_path / "data").mkdir()
    record = tmp_path / "data" / install.RECORD_NAME
    record.write_bytes(f"{recorded}{suffix}".encode())
    assert _run_launcher(launcher, home, tmp_path).stdout == "mem:recorded:a b\n"
    shutil.rmtree(recorded)  # the record points at a removed copy
    assert _run_launcher(launcher, home, tmp_path).stdout == "mem:p:a b\n"
    shutil.rmtree(embedded)
    r = _run_launcher(launcher, home, tmp_path)
    assert r.returncode == NOT_FOUND and "mem: no plugin copy found" in r.stderr
    assert f"{embedded}/bin/mem install-command" in r.stderr


@pytest.mark.slow
def test_launcher_reads_the_record_from_xdg_state_without_mem_data(tmp_path, home, plugin):
    recorded = tmp_path / "recorded"
    _fake_plugin(recorded, "recorded")
    assert _install(tmp_path / "bin") == 0
    state = tmp_path / "xdg" / "agent-memory"
    state.mkdir(parents=True)
    (state / install.RECORD_NAME).write_text(str(recorded))
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "XDG_STATE_HOME": str(tmp_path / "xdg")}
    r = subprocess.run(
        [BASH, str(tmp_path / "bin" / "mem"), "x"],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert r.stdout == "mem:recorded:x\n"


@pytest.mark.slow
def test_launcher_skips_a_candidate_that_loops_back_to_itself(tmp_path, home, plugin):
    assert _install(tmp_path / "bin") == 0
    launcher = tmp_path / "bin" / "mem"
    (plugin / "bin" / "mem").unlink()
    (plugin / "bin" / "mem").symlink_to(launcher)  # same file as the running launcher
    assert _run_guarded(launcher, home, tmp_path).returncode == NOT_FOUND
    (plugin / "bin" / "mem").unlink()  # a copy of the launcher: carries the marker
    shutil.copy(launcher, plugin / "bin" / "mem")
    assert _run_guarded(launcher, home, tmp_path).returncode == NOT_FOUND


@pytest.mark.slow
def test_launcher_survives_a_root_with_shell_metacharacters(tmp_path, home):
    root = tmp_path / 'we"ird $x `y` z'
    launcher = tmp_path / "mem"
    launcher.write_text(install.launcher_text(root))
    assert subprocess.run([BASH, "-n", str(launcher)], check=False).returncode == 0
    r = _run_guarded(launcher, home, tmp_path)
    assert r.returncode == NOT_FOUND
    assert f"with {root}/bin/mem install-command" in r.stderr


def test_launcher_text_names_the_command_the_marker_and_the_root(tmp_path):
    text = install.launcher_text(tmp_path / "a b", "mem-research")
    lines = text.splitlines()
    assert lines[0] == "#!/usr/bin/env bash" and lines[1] == install.MARKER
    assert f"emb={shlex.quote(str(tmp_path / 'a b'))}" in lines
    assert '"$cand/bin/mem-research"' in text and install.RECORD_NAME in text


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


def test_codex_hint_only_for_codex_without_a_launcher(tmp_path, home, plugin, monkeypatch, capsys):
    monkeypatch.setenv("MEM_HOST", "codex")
    mem_cmd = shlex.quote(f"{plugin}/bin/mem")
    hint = f"memory: mem is not installed as a command; run it as {mem_cmd}, or install it once: {mem_cmd} install-command"
    assert hint in _codex_text(monkeypatch, capsys)
    assert _install(home / ".local" / "bin") == 0  # installed but off PATH: still no `mem` command
    capsys.readouterr()
    assert hint in _codex_text(monkeypatch, capsys)
    monkeypatch.setenv("PATH", f"{home / '.local' / 'bin'}:/usr/bin:/bin")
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
