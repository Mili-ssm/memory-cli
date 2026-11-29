"""The `memory-cli` wheel: it holds only `memory_cli`, and its eight commands work installed, outside the checkout."""

import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

import pytest
from support.paths import ENGINE

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(shutil.which("uv") is None, reason="uv is not installed"),
]

COMMANDS = [
    "mem",
    "mem-auto",
    "mem-capture",
    "mem-corroborate",
    "mem-integrate",
    "mem-research",
    "mem-settle",
    "mem-synthesize",
]
EXIT_USAGE = 2
EXIT_FAKE_MEM = 99


def _run(argv, **kw) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, capture_output=True, text=True, check=False, timeout=300, **kw)


@pytest.fixture(scope="module")
def wheel(tmp_path_factory) -> Path:
    out = tmp_path_factory.mktemp("dist")
    built = _run(["uv", "build", "--wheel", str(ENGINE), "--out-dir", str(out)])
    assert built.returncode == 0, built.stderr
    [path] = out.glob("memory_cli-*.whl")
    return path


@pytest.fixture(scope="module")
def venv(wheel, tmp_path_factory) -> Path:
    root = tmp_path_factory.mktemp("venv") / "env"
    assert _run(["uv", "venv", "--quiet", "--python", sys.executable, str(root)]).returncode == 0
    python = _python(root)
    installed = _run(["uv", "pip", "install", "--quiet", "--python", str(python), str(wheel)])
    assert installed.returncode == 0, installed.stderr
    return root


def _python(venv: Path) -> Path:
    """The venv's interpreter, as `uv` lays it out on this platform."""
    found = _run(["uv", "python", "find", str(venv)])
    assert found.returncode == 0, found.stderr
    return Path(found.stdout.strip())


def _scripts(venv: Path) -> Path:
    code = "import sysconfig; print(sysconfig.get_path('scripts'))"
    return Path(_run([str(_python(venv)), "-c", code]).stdout.strip())


@pytest.fixture
def clean(tmp_path) -> dict[str, str]:
    """Environment of a user outside the checkout: no `MEM_*`, no inherited `XDG_*`, everything under `tmp_path`."""
    env = {k: v for k, v in os.environ.items() if not k.startswith(("MEM_", "XDG_", "PYTHON"))}
    home = tmp_path / "home"
    home.mkdir()
    env |= {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "share"),
        "XDG_STATE_HOME": str(home / "state"),
        "MEM_MEMORIES": str(home / "memories"),
        "PYTHONPATH": "",
    }
    return env


def test_the_wheel_holds_only_the_memory_cli_package(wheel):
    names = zipfile.ZipFile(wheel).namelist()
    stray = [n for n in names if not n.startswith(("memory_cli/", "memory_cli-"))]
    assert not stray, stray
    assert not [n for n in names if "__pycache__" in n or n.startswith("memory_cli/tests")]
    assert "memory_cli/templates/synthesis.md" in names
    assert "memory_cli/integrate/briefs/check-brief.md" in names
    assert "memory_cli/split/briefs/editor-brief.md" in names
    assert "memory_cli/synthesize/briefs/checker-brief.md" in names


def test_the_sdist_carries_the_tests_and_the_wheel_does_not(tmp_path):
    built = _run(["uv", "build", "--sdist", str(ENGINE), "--out-dir", str(tmp_path)])
    assert built.returncode == 0, built.stderr
    [sdist] = tmp_path.glob("memory_cli-*.tar.gz")
    names = _run(["tar", "-tzf", str(sdist)]).stdout.splitlines()
    assert any("/tests/" in n for n in names)
    assert not [n for n in names if "__pycache__" in n]


@pytest.mark.parametrize("command", COMMANDS)
def test_every_command_prints_its_help(venv, clean, tmp_path, command):
    done = _run([str(_scripts(venv) / command), "--help"], env=clean, cwd=tmp_path)
    assert done.returncode == 0, done.stderr
    assert f"usage: {command}" in done.stdout


def test_init_remember_and_search_work_outside_the_checkout(venv, clean, tmp_path):
    mem = str(_scripts(venv) / "mem")
    store = tmp_path / "store"
    assert _run([mem, "init", str(store)], env=clean, cwd=tmp_path).returncode == 0
    claim = "Wheel installs keep the packaged templates."
    remembered = _run(
        [mem, "remember", "--global", "--kind", "decision", "--claim", claim],
        env=clean,
        cwd=tmp_path,
    )
    assert remembered.returncode == 0, remembered.stderr
    found = _run([mem, "--root", str(store), "search", "templates"], env=clean, cwd=tmp_path)
    assert found.returncode == 0, found.stderr
    assert "m:wheel-installs-keep-the-packaged-templates" in found.stdout


def test_install_command_refuses_without_the_plugin(venv, clean, tmp_path):
    done = _run([str(_scripts(venv) / "mem"), "install-command"], env=clean, cwd=tmp_path)
    assert done.returncode == EXIT_USAGE
    assert "requires the plugin launchers" in done.stderr


def test_a_child_entry_point_uses_the_installed_package_not_a_mem_on_path(venv, clean, tmp_path):
    shim = tmp_path / "shim"
    shim.mkdir()
    fake = shim / "mem"
    fake.write_text(f"#!/bin/sh\nexit {EXIT_FAKE_MEM}\n")
    fake.chmod(0o755)
    env = {**clean, "PATH": f"{shim}{os.pathsep}{clean['PATH']}"}
    (tmp_path / "child-store").mkdir()  # `sp.mem` runs in the store folder
    code = (
        "import os\nfrom pathlib import Path\nfrom memory_cli.synthesize import pipeline as sp\n"
        "store = Path(os.environ['STORE'])\n"
        "print(sp.mem(store, dict(os.environ), 'init', str(store)).returncode)\n"
    )
    done = _run(
        [str(_python(venv)), "-c", code],
        env={**env, "STORE": str(tmp_path / "child-store")},
        cwd=tmp_path,
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout.strip() == "0"  # the fake `mem` would have answered 99
