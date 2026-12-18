"""The `memory-cli` wheel: it holds only `memory_cli`, and its eight commands work installed, outside the checkout."""

import json
import os
import shutil
import subprocess
import sys
import tomllib
import zipfile
from pathlib import Path

import pytest
from support import hatch_binaries, installed_jobs
from support.capture import SPEC, lines_for
from support.executables import write_fake
from support.isolation import child_basics
from support.paths import ENGINE
from support.waiting import wait_until

pytestmark = [
    pytest.mark.slow,
    # one worker builds the wheel and the venv once (`--dist loadgroup` in pytest.ini), not each worker that gets a test
    pytest.mark.xdist_group("wheel"),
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
BINARIES = hatch_binaries.read()  # shipped as native binaries, not console scripts
EXIT_USAGE = 2
EXIT_UNSUPPORTED = 78
VERSION = tomllib.loads((ENGINE / "pyproject.toml").read_text(encoding="utf-8"))["project"][
    "version"
]
EXIT_FAKE_MEM = 99
OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"


def _run(argv, *, timeout=300, **kw) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, capture_output=True, text=True, check=False, timeout=timeout, **kw)


@pytest.fixture(scope="module")
def wheel(tmp_path_factory) -> Path:
    """The wheel under test: `MEM_TEST_WHEEL` names a prebuilt one (CI tests the artifact it will release), else build."""
    given = os.environ.get("MEM_TEST_WHEEL")
    if given:
        path = Path(given)
        assert path.is_file(), f"MEM_TEST_WHEEL names a missing file: {given}"
        return path
    out = tmp_path_factory.mktemp("dist")
    # a private cargo target folder: a concurrent build of this checkout (an editable install, another worker) would
    # otherwise race on `rust/target`
    env = {**os.environ, "CARGO_TARGET_DIR": str(out / "target")}
    # 900 s: the release build compiles rustls/ring, and each xdist worker builds the wheel in parallel with the
    # others (a cold CI runner took over 300 s)
    built = _run(
        ["uv", "build", "--wheel", str(ENGINE), "--out-dir", str(out)], timeout=900, env=env
    )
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
    env |= child_basics()
    home = tmp_path / "home"
    home.mkdir()
    env |= {
        "HOME": str(home),
        "USERPROFILE": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "share"),
        "XDG_STATE_HOME": str(home / "state"),
        "MEM_MEMORIES": str(home / "memories"),
        "PYTHONPATH": "",
    }
    return env


def test_the_wheel_holds_only_the_memory_cli_package_and_its_binaries(wheel):
    names = zipfile.ZipFile(wheel).namelist()
    stray = [n for n in names if not n.startswith(("memory_cli/", "memory_cli-"))]
    assert not stray, stray
    assert not [n for n in names if "__pycache__" in n or n.startswith("memory_cli/tests")]
    scripts = {
        n.rsplit("/", 1)[1].removesuffix(".exe")
        for n in names
        if n.startswith("memory_cli-") and ".data/scripts/" in n
    }
    assert scripts == set(
        BINARIES
    )  # the binaries the build hook ships; console scripts are entry points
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
    # a Rust entry prints clap's `Usage:`, a Python one argparse's `usage:`
    assert f"usage: {command}" in done.stdout.replace("Usage:", "usage:")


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


def test_install_command_no_longer_creates_launchers(venv, clean, tmp_path):
    done = _run([str(_scripts(venv) / "mem"), "install-command"], env=clean, cwd=tmp_path)
    assert done.returncode == EXIT_USAGE
    assert "uv tool install memory-cli" in done.stderr


def test_the_installed_mem_reports_its_version_and_protocols(venv, clean, tmp_path):
    done = _run([str(_scripts(venv) / "mem"), "protocol"], env=clean, cwd=tmp_path)
    assert done.returncode == 0, done.stderr
    reported = json.loads(done.stdout)
    assert {k: reported[k] for k in ("version", "protocols")} == {
        "version": VERSION,
        "protocols": [1, 2],
    }
    assert set(reported) == {"version", "protocols", "hook_events"}
    assert all(isinstance(event, str) for event in reported["hook_events"])


def test_an_installed_entry_point_refuses_an_unsupported_protocol(venv, clean, tmp_path):
    env = {**clean, "MEM_REQUIRE_PROTOCOL": "3"}
    done = _run([str(_scripts(venv) / "mem-settle"), "--help"], env=env, cwd=tmp_path)
    assert done.returncode == EXIT_UNSUPPORTED
    assert "the plugin needs 3;" in done.stderr
    assert not done.stdout


def test_a_child_entry_point_uses_the_installed_package_not_a_mem_on_path(venv, clean, tmp_path):
    shim = tmp_path / "shim"
    shim.mkdir()
    write_fake(shim, "mem", f"import sys\nsys.exit({EXIT_FAKE_MEM})\n")
    env = {**clean, "PATH": f"{shim}{os.pathsep}{clean['PATH']}"}
    (tmp_path / "child-store").mkdir()  # `mem_child.mem` runs in the store folder
    code = (
        "import os\nfrom pathlib import Path\nfrom memory_cli.core import mem_child\n"
        "store = Path(os.environ['STORE'])\n"
        "print(mem_child.mem(store, dict(os.environ), 'init', str(store)).returncode)\n"
    )
    done = _run(
        [str(_python(venv)), "-c", code],
        env={**env, "STORE": str(tmp_path / "child-store")},
        cwd=tmp_path,
    )
    assert done.returncode == 0, done.stderr
    assert done.stdout.strip() == "0"  # the fake `mem` would have answered 99


# ---- the background jobs, started from the installed console scripts ----------------------------------------------


def _jobs_env(clean, tmp_path, **extra: str) -> tuple[dict[str, str], installed_jobs.Fake]:
    fake = installed_jobs.Fake(tmp_path)
    return {**clean, **fake.env, **extra}, fake


def _site_packages(venv: Path) -> str:
    """The venv folder that holds the installed `memory_cli`, resolved (macOS maps /var to /private/var)."""
    code = "import memory_cli, pathlib; print(pathlib.Path(memory_cli.__file__).resolve().parent.parent)"
    done = _run([str(_python(venv)), "-P", "-c", code])
    assert done.returncode == 0, done.stderr
    return os.path.realpath(done.stdout.strip())


def _started_from_the_installed_package(venv: Path, pythonpaths: list[str]) -> None:
    """A detached child starts with `resources.child_env()`: the folder of its own `memory_cli` first on `PYTHONPATH`.
    Each session of the child inherited it, so the first entry must be the venv's installed package folder."""
    assert pythonpaths
    for value in pythonpaths:
        assert os.path.realpath(value.split(os.pathsep)[0]) == _site_packages(venv), value


def test_settle_runs_from_the_installed_scripts(venv, clean, tmp_path):
    env, fake = _jobs_env(clean, tmp_path)
    env.pop("MEM_MEMORIES")
    scripts, store = _scripts(venv), tmp_path / "store"
    assert _run([str(scripts / "mem"), "init", str(store)], env=env, cwd=tmp_path).returncode == 0
    installed_jobs.put_note(store / "memories", "old-one", installed_jobs.OLD, "2026-11-01")
    first = _run([str(scripts / "mem"), "--root", str(store), "settle", "log"], env=env)
    assert first.returncode == 0, first.stderr
    installed_jobs.put_note(store / "memories", "new-one", installed_jobs.NEW, "2026-11-16")
    fake.claude.plan(installed_jobs.step(py=installed_jobs.SUPERSEDE_ALL, result="2"))
    done = _run(
        [str(scripts / "mem-settle"), "run", "--store", str(store), "--claude", fake.binary],
        env=env,
        cwd=tmp_path,
    )
    assert done.returncode == 0, done.stderr
    status = json.loads((installed_jobs.settle_state_dir(env, store) / "status.json").read_text())
    assert status["state"] == "ok", status
    assert len(fake.claude.calls) == 1
    assert "status: superseded" in (store / "memories" / "old-one.md").read_text()


def test_corroborate_runs_from_the_installed_scripts(venv, clean, tmp_path):
    env, fake = _jobs_env(clean, tmp_path, MEM_COUNT_TEMP_PROJECTS="1")
    installed_jobs.project_lessons(env, tmp_path)
    fake.claude.plan(
        installed_jobs.step(py=installed_jobs.GROUP_ALL),
        installed_jobs.step(py=installed_jobs.APPROVE_ALL),
    )
    done = _run(
        [str(_scripts(venv) / "mem-corroborate"), "run", "--claude", fake.binary],
        env=env,
        cwd=tmp_path,
    )
    assert done.returncode == 0, done.stderr
    cdir = installed_jobs.corroborate_state_dir(env)
    assert json.loads((cdir / "status.json").read_text())["state"] == "ok"
    (line,) = [json.loads(x) for x in (cdir / "log.jsonl").read_text().splitlines()]
    assert (line["written"], line["links"], line["failed"]) == (1, 2, None)
    assert len(fake.claude.calls) == 2


def _has_a_line(path: Path) -> bool:
    """The file exists and holds one whole line: a detached writer may have created it and not yet written."""
    try:
        return path.read_text(encoding="utf-8").count("\n") > 0
    except OSError:
        return False


def test_capture_starts_the_detached_corroboration_from_the_installed_package(
    venv, clean, tmp_path
):
    env, fake = _jobs_env(
        clean,
        tmp_path,
        MEM_COUNT_TEMP_PROJECTS="1",
        MEM_CAPTURE_DELAY="0",
        CLAUDE_CONFIG_DIR=str(tmp_path / "cfg"),
    )
    env[OPTION] = "true"
    scripts, project = _scripts(venv), tmp_path / "project"
    project.mkdir()
    assert _run(["git", "init", "-q", str(project)]).returncode == 0
    installed_jobs.project_lessons(env, tmp_path)  # two other sessions' lessons the pass can join
    here = {**env, "MEM_PROJECT": str(project)}
    claim = "Always run the validator before a commit."
    remembered = _run(
        [str(scripts / "mem"), "remember", "--kind", "lesson", "--claim", claim],
        env=here,
        cwd=project,
    )
    assert remembered.returncode == 0, remembered.stderr
    transcript = tmp_path / "sessions" / "abc.jsonl"
    transcript.parent.mkdir()
    transcript.write_text(lines_for(SPEC), encoding="utf-8")
    fake.claude.plan(
        installed_jobs.step(**installed_jobs.CANDIDATES),
        installed_jobs.step(py=installed_jobs.GROUP_ALL),
        installed_jobs.step(py=installed_jobs.APPROVE_ALL),
    )
    hook = json.dumps({"transcript_path": str(transcript), "cwd": str(project)})
    done = subprocess.run(
        [str(scripts / "mem-capture"), "auto", "--trigger", "session-end", "--claude", fake.binary],
        input=hook,
        env=here,
        cwd=project,
        capture_output=True,
        text=True,
        check=False,
        timeout=300,
    )
    assert done.returncode == 0, done.stderr
    state = installed_jobs.capture_state_dir(env)
    status = json.loads((state / "status.json").read_text())
    assert status["state"] == "ok", status
    # the detached pass: a process of its own, so wait for its log line
    log = installed_jobs.corroborate_state_dir(env) / "log.jsonl"
    wait_until(
        lambda: _has_a_line(log),
        timeout=60,
        interval=0.1,
        message="the corroboration pass never started",
    )
    pass_line = json.loads(log.read_text().splitlines()[0])
    # the pass saw the two seeded lessons and the one capture wrote, and wrote the one general record
    assert (pass_line["lessons"], pass_line["written"], pass_line["links"]) == (3, 1, 2)
    assert pass_line["failed"] is None
    paths = (
        fake.pythonpaths
    )  # [the capture's own session, then the pass's proposing and verifying sessions]
    assert len(paths) == len(fake.claude.calls) == 3
    _started_from_the_installed_package(venv, paths[1:])
