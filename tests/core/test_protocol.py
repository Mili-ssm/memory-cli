"""The host contract: `mem protocol`, `MEM_REQUIRE_PROTOCOL` on every entry point, and `MEM_PLUGIN_ROOT`."""

import json
import os
import subprocess
import sys
from importlib.metadata import PackageNotFoundError

import pytest
from memory_cli import mem
from memory_cli.core import protocol, resources
from memory_cli.hooks import registry
from support.paths import ENGINE

REFUSED = 78
SUPPORTED = ", ".join(map(str, protocol.PROTOCOLS))


@pytest.fixture(autouse=True)
def _no_requirement(monkeypatch):
    monkeypatch.delenv(protocol.REQUIRE_ENV, raising=False)


def test_protocol_prints_one_json_line_without_a_store(monkeypatch, capsys):
    monkeypatch.delenv("MEM_STORE", raising=False)
    monkeypatch.setenv("HOME", "/nonexistent")  # no store to find: the command must not look
    assert mem.main(["protocol"]) == 0
    out = capsys.readouterr().out
    assert out.count("\n") == 1
    reported = json.loads(out)
    assert set(reported) == {"version", "protocols", "hook_events"}
    assert reported["version"] == protocol.package_version()
    assert reported["protocols"] == list(protocol.PROTOCOLS)
    assert 2 in protocol.PROTOCOLS  # revision 2: `mem hook` exists


def test_protocol_lists_the_hook_events(monkeypatch, capsys):
    assert mem.main(["protocol"]) == 0
    assert json.loads(capsys.readouterr().out)["hook_events"] == list(protocol.HOOK_EVENTS)


def test_the_listed_hook_events_are_the_registered_handlers():
    """`protocol.HOOK_EVENTS` is a copy, so `commands` need not import `hooks`: this holds it equal."""
    assert list(protocol.HOOK_EVENTS) == sorted(registry.HANDLERS) == registry.events()


def test_the_version_is_unknown_without_package_metadata(monkeypatch):
    def missing(_name):
        raise PackageNotFoundError

    monkeypatch.setattr("importlib.metadata.version", missing)
    assert protocol.package_version() == "unknown"


@pytest.mark.parametrize("value", [None, "", "1"])
def test_mem_runs_when_the_requirement_is_unset_or_supported(monkeypatch, capsys, value):
    if value is not None:
        monkeypatch.setenv(protocol.REQUIRE_ENV, value)
    assert mem.main(["protocol"]) == 0
    assert not capsys.readouterr().err


@pytest.mark.inprocess_only
@pytest.mark.parametrize(
    ("value", "hint"),
    [
        ("3", "run: uv tool install --upgrade memory-cli"),
        ("banana", "run: uv tool install --upgrade memory-cli"),
        ("1.5", "run: uv tool install --upgrade memory-cli"),
        ("0", "update the plugin or install an older memory-cli"),
        ("-3", "update the plugin or install an older memory-cli"),
    ],
)
def test_mem_refuses_an_unsupported_requirement_with_one_line(monkeypatch, capsys, value, hint):
    monkeypatch.setenv(protocol.REQUIRE_ENV, value)
    with pytest.raises(SystemExit) as stop:
        mem.main(["protocol"])
    assert stop.value.code == REFUSED
    captured = capsys.readouterr()
    assert not captured.out
    assert captured.err == (
        f"memory: this mem (memory-cli {protocol.package_version()}) supports protocol {SUPPORTED}, "
        f"the plugin needs {value}; {hint}\n"
    )


def _process(argv, **env) -> subprocess.CompletedProcess[str]:
    full = {**os.environ, **env}
    full.pop(protocol.REQUIRE_ENV, None) if protocol.REQUIRE_ENV not in env else None
    return subprocess.run(
        argv,
        env=resources.child_env(full),
        cwd=ENGINE,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )


@pytest.mark.slow
@pytest.mark.parametrize("value", ["3", "garbage"])
@pytest.mark.parametrize(
    "argv",
    [
        resources.mem_command(),
        resources.mem_command("mem-settle"),
        resources.mem_command("mem-research"),
        [sys.executable, "-m", "memory_cli"],
    ],
    ids=["mem", "mem-settle", "mem-research", "python -m memory_cli"],
)
def test_a_real_entry_refuses_with_exit_78_before_doing_anything(argv, value):
    done = _process([*argv, "protocol"], MEM_REQUIRE_PROTOCOL=value)
    assert done.returncode == REFUSED, done.stderr
    assert not done.stdout
    assert done.stderr.count("\n") == 1 and f"the plugin needs {value};" in done.stderr


@pytest.mark.slow
def test_a_real_entry_runs_when_the_requirement_is_supported():
    done = _process([*resources.mem_command(), "protocol"], MEM_REQUIRE_PROTOCOL="1")
    assert done.returncode == 0, done.stderr
    assert json.loads(done.stdout)["protocols"] == list(protocol.PROTOCOLS)


@pytest.mark.parametrize(
    "entry",
    ["auto", "capture", "corroborate", "integrate", "research", "settle", "synthesize"],
)
def test_every_entry_checks_the_requirement_first(monkeypatch, entry):
    """In process: the check runs before the entry reads its arguments."""
    module = __import__(f"memory_cli.entry.{entry}", fromlist=["main"])
    monkeypatch.setenv(protocol.REQUIRE_ENV, "99")
    with pytest.raises(SystemExit) as stop:
        module.main(["--definitely-not-an-option"])
    assert stop.value.code == REFUSED


def test_plugin_root_honours_mem_plugin_root_with_hooks(tmp_path, monkeypatch):
    (tmp_path / "hooks").mkdir()
    monkeypatch.setenv("MEM_PLUGIN_ROOT", str(tmp_path))
    assert resources.plugin_root() == tmp_path


def test_plugin_root_ignores_mem_plugin_root_without_hooks(tmp_path, monkeypatch):
    monkeypatch.delenv("MEM_PLUGIN_ROOT", raising=False)
    expected = resources.plugin_root()
    monkeypatch.setenv("MEM_PLUGIN_ROOT", str(tmp_path))
    assert resources.plugin_root() == expected
    monkeypatch.setenv("MEM_PLUGIN_ROOT", "")
    assert resources.plugin_root() == expected


def test_plugin_root_falls_back_to_the_state_record_when_it_holds_hooks(tmp_path, monkeypatch):
    monkeypatch.delenv("MEM_PLUGIN_ROOT", raising=False)
    monkeypatch.setattr(resources, "PACKAGE_DIR", tmp_path / "pkg" / "memory_cli")
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    (tmp_path / "data").mkdir()
    recorded = tmp_path / "recorded"
    (tmp_path / "data" / resources.PLUGIN_RECORD).write_text(f"{recorded}\n")
    assert resources.plugin_root() is None  # the record names a folder without hooks/
    (recorded / "hooks").mkdir(parents=True)
    assert resources.plugin_root() == recorded


def test_protocol_works_with_an_absent_store_and_writes_nothing(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("MEM_STORE", str(tmp_path / "no-such-store"))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    assert mem.main(["protocol"]) == 0
    assert json.loads(capsys.readouterr().out)["protocols"] == [1, 2]
    assert list(tmp_path.iterdir()) == []


@pytest.mark.slow
def test_the_valid_path_does_not_import_importlib_metadata():
    code = "import sys; from memory_cli.core import protocol; protocol.require(); assert 'importlib.metadata' not in sys.modules"
    done = _process([sys.executable, "-c", code], MEM_REQUIRE_PROTOCOL="1")
    assert done.returncode == 0, done.stderr


def test_protocol_lists_the_text_hooks(capsys):
    assert mem.main(["protocol"]) == 0
    assert {
        "offload-policy",
        "post-compact",
        "pre-compact",
        "session-end",
        "session-env",
        "session-index",
        "session-start-sync",
        "subagent-start",
    } <= set(json.loads(capsys.readouterr().out)["hook_events"])
