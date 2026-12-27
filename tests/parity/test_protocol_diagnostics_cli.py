"""The native `mem protocol` and `mem diagnostics` (Task 12 `light-commands` of the Rust port plan) against Python's.

Each case builds the same small world (home, data folder, plugin folder, a `bin` folder that is the whole `PATH`) in
one folder per implementation. Python runs it, and the lone binary (no `mem-py` beside it) must print the same bytes
by itself, so an unexpected hand-over fails; the world's folder is masked in what is printed. What the binary leaves to
Python (a form of the log time or the Codex extensions it does not read, a `stat` that fails)
runs with `mem-py` beside it equal to Python, and alone it prints nothing and leaves the world as it was.
"""

from __future__ import annotations

import json
import os
import subprocess
from collections.abc import Callable
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import protocol
from parity.usage_parity import assert_same_outcome, handed_over
from parity.write_cli_world import LAUNCHER

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow
POSIX = pytest.mark.skipif(
    os.name == "nt", reason="the binary hands every Windows diagnostics report to Python"
)
WINDOWS = pytest.mark.skipif(
    os.name != "nt", reason="the hand-over of every report is Windows-only"
)
Result = tuple[int, str, str, dict[str, bytes], dict[str, bytes]]
Setup = Callable[["World"], object]
HOOKS = {
    "SessionStart": [{"hooks": []}],
    "SessionEnd": [],
    "PreCompact": 0,
    "PostCompact": {"a": 1},
}
IS_ROOT = hasattr(os, "geteuid") and os.geteuid() == 0


class World:
    """One implementation's machine: `home`, `data`, `bin` (the `PATH`), `plugin` and the environment of the run."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.restore: list[Path] = []
        for folder in ("home", "data", "bin", "plugin/hooks"):
            (root / folder).mkdir(parents=True)
        self.env: dict[str, str | None] = {
            "HOME": str(root / "home"),
            "MEM_DATA": str(root / "data"),
            "PATH": str(root / "bin"),
            "PYTHONUTF8": "1",
            "MEM_PLUGIN_ROOT": str(root / "plugin"),
        }
        if os.name == "nt":  # Python and the binary cannot start without them
            self.env["USERPROFILE"] = str(root / "home")
            self.env["APPDATA"] = str(root / "home" / "AppData" / "Roaming")
            self.env["LOCALAPPDATA"] = str(root / "home" / "AppData" / "Local")
            self.env["SYSTEMROOT"] = os.environ.get("SYSTEMROOT")

    def write(self, relative: str, text: str | bytes) -> Path:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(text, bytes):
            path.write_bytes(text)
        else:
            path.write_text(text, encoding="utf-8", newline="\n")
        return path

    def tool(self, relative: str, *, mode: int = 0o755) -> Path:
        path = self.write(relative, "#!/bin/sh\n")
        path.chmod(mode)
        return path

    def manifest(self, name: str, text: str | bytes | dict[str, Any]) -> None:
        body = json.dumps({"hooks": text}) if isinstance(text, dict) else text
        self.write(f"plugin/hooks/{name}", body)

    def log(self, *lines: object, tail: str = "\n") -> None:
        text = "\n".join(line if isinstance(line, str) else json.dumps(line) for line in lines)
        self.write("data/hooks/log.jsonl", text + tail)

    def lock(self, folder: Path) -> None:
        folder.chmod(0)
        self.restore.append(folder)

    def unlock(self) -> None:
        for folder in self.restore:
            folder.chmod(0o755)

    def snapshot(self) -> dict[str, bytes]:
        """Every file (its bytes) and folder, read with the locked folders open."""
        self.unlock()
        try:
            return self._walk()
        finally:
            for folder in self.restore:
                folder.chmod(0)

    def _walk(self) -> dict[str, bytes]:
        found: dict[str, bytes] = {}
        for base, folders, files in os.walk(self.root):
            here = self.root.joinpath(base)
            for name in folders:
                found[here.joinpath(name).relative_to(self.root).as_posix()] = b"<folder>"
            for name in files:
                found[here.joinpath(name).relative_to(self.root).as_posix()] = (
                    here.joinpath(name).read_bytes().replace(str(self.root).encode(), b"<root>")
                )
        return found


def stamp(
    hook: str = "session-start", host: str = "claude", t: object = "2026-12-10T10:00:00Z"
) -> dict:
    return {"t": t, "hook": hook, "host": host}


def with_tools(*names: str) -> Setup:
    return lambda w: [w.tool(f"bin/{name}") for name in names] and None


def with_plugin(w: World) -> None:
    w.manifest("hooks.json", HOOKS)
    w.manifest("codex.json", {"SessionStart": [1], "PostCompact": []})


def with_roles(*names: str, home: str = "home/.codex") -> Setup:
    return lambda w: [w.write(f"{home}/agents/{name}.toml", "x\n") for name in names] and None


def store_at(w: World, relative: str = "home/store") -> Path:
    path = w.root / relative
    path.mkdir(parents=True)
    w.write(f"{relative}/mem-store.yaml", "format: 1\n")
    return path


def run(
    command: list[str], root: Path, args: tuple[str, ...], setup: Setup, env: dict[str, str | None]
) -> Result:
    """The code, stdout and stderr (the world's folder masked) and the world before and after the run."""
    world = World(root)
    setup(world)
    environment = {k: v for k, v in (world.env | env).items() if v is not None}
    before = world.snapshot()
    done = subprocess.run(
        [*command, *args],
        env=environment,
        cwd=root / "home",
        capture_output=True,
        timeout=120,
        check=False,
        stdin=subprocess.DEVNULL,
    )
    after = world.snapshot()
    world.unlock()  # the snapshot locks them again; pytest must be able to remove the folders
    out = done.stdout.decode("utf-8", "replace").replace(str(root), "<root>")
    return (
        done.returncode,
        out,
        done.stderr.decode("utf-8", "replace").replace(str(root), "<root>"),
        before,
        after,
    )


def settled(result: Result) -> Result:
    """`result` with a traceback cut to its last line: the launcher's own path in it differs between the copies."""
    code, out, err, before, after = result
    if "Traceback" in err:
        err = err.strip().splitlines()[-1]
    return code, out, err, before, after


@pytest.fixture(scope="module")
def commands(lone, beside) -> dict[str, list[str]]:
    return {"python": [str(LAUNCHER)], "rust": beside, "lone": lone}


def native(
    commands, tmp_path: Path, args: tuple[str, ...], setup: Setup = lambda _w: None, env=None
) -> dict:
    """Python and the lone binary report the same (the binary may add `problems`) and write nothing; the report."""
    env = env or {}
    expected = run(commands["python"], tmp_path / "python", args, setup, env)
    code, out, err, before, after = run(commands["lone"], tmp_path / "lone", args, setup, env)
    assert (code, err, before == after) == (0, "", True), (code, err)
    report = json.loads(out)
    report.pop("problems", None)
    assert (expected[0], report, after) == (code, json.loads(expected[1]), expected[4])
    return report


# What each case sets up, and what it must show (so that a case cannot pass by testing something else).
Case = tuple[tuple[str, ...], Setup, dict[str, str | None], Callable[[dict], object]]
HOST = ("diagnostics", "--host")


def _case(
    args: tuple[str, ...], setup: Setup = lambda _w: None, env=None, check=lambda _r: None
) -> Case:
    return args, setup, env or {}, check


def _site(w: World) -> None:
    with_plugin(w)
    w.tool("bin/uv")
    w.tool("bin/claude")
    w.tool("bin/codex")
    store_at(w)
    w.env["MEM_STORE"] = str(w.root / "home" / "store")
    w.log(stamp("session-end", "claude", "2026-12-09T08:00:00+02:00"), stamp("signal", "codex"))
    with_roles("memory-curator", "memory-synthesizer")(w)


def _record_only(w: World) -> None:
    w.env.pop("MEM_PLUGIN_ROOT")
    w.write("data/plugin-root", str(w.root / "plugin") + "\n")
    with_plugin(w)


def _config_store(w: World) -> None:
    w.write("home/.config/agent-memory/store", "~/configured//store/\n")
    w.env["XDG_CONFIG_HOME"] = str(w.root / "home" / ".config")


def _default_store(w: World) -> None:
    store_at(w, "home/.local/share/agent-memory/store")


def _unreadable(w: World) -> None:
    w.lock(store_at(w))
    w.env["MEM_STORE"] = str(w.root / "home" / "store")


def _many_lines(w: World) -> None:
    old = [stamp("session-end", "claude")]
    filler = [stamp("session-end", "codex") for _ in range(1000)]
    w.log(*old, *filler)


def _crlf(w: World) -> None:
    w.write("data/hooks/log.jsonl", json.dumps(stamp("post-compact")) + "\r\n{bad\r\n")


NATIVE: dict[str, Case] = {
    "sandboxed-session": _case(("diagnostics",), with_plugin, {"MEM_SANDBOX": "1"}),
    "flag-abbreviated": _case(
        ("diagnostics", "--ho", "claude"), with_plugin, check=lambda r: r["host"] == "claude"
    ),
    "flag-equals-form": _case(
        ("diagnostics", "--host=claude"), with_plugin, check=lambda r: r["host"] == "claude"
    ),
    "flag-claude": _case((*HOST, "claude"), with_plugin, check=lambda r: r["host"] == "claude"),
    "flag-codex": _case(
        (*HOST, "codex"),
        with_plugin,
        check=lambda r: r["hooks"]["configured"]["PostCompact"] is False,
    ),
    "mem-host-claude": _case(("diagnostics",), with_plugin, {"MEM_HOST": "claude"}),
    "mem-host-codex": _case(("diagnostics",), with_plugin, {"MEM_HOST": "codex"}),
    "codex-thread": _case(
        ("diagnostics",), with_plugin, {"CODEX_THREAD_ID": "t-1"}, lambda r: r["host"] == "codex"
    ),
    "mem-host-unknown-name": _case(
        ("diagnostics",), with_plugin, {"MEM_HOST": "vim", "CODEX_THREAD_ID": "t"}
    ),
    "mem-host-empty": _case(
        ("diagnostics",), with_plugin, {"MEM_HOST": "", "CODEX_THREAD_ID": "t"}
    ),
    "flag-over-env": _case((*HOST, "claude"), with_plugin, {"MEM_HOST": "codex"}),
    "unknown-host-hint": _case(("diagnostics",), with_plugin, check=lambda r: "hint" in r),
    "no-plugin": _case((*HOST, "claude"), lambda w: w.env.pop("MEM_PLUGIN_ROOT")),
    "plugin-without-hooks-folder": _case(
        (*HOST, "claude"), lambda w: w.env.update(MEM_PLUGIN_ROOT=str(w.root / "home"))
    ),
    "plugin-recorded": _case(
        (*HOST, "claude"), _record_only, check=lambda r: r["plugin_path"] is not None
    ),
    "plugin-path-spelling": _case(
        (*HOST, "claude"),
        lambda w: [with_plugin(w), w.env.update(MEM_PLUGIN_ROOT=str(w.root) + "//plugin/./")],
    ),
    "manifest-of-the-other-host": _case(
        (*HOST, "codex"),
        lambda w: w.manifest("hooks.json", HOOKS),
        check=lambda r: r["hooks"]["manifest"] is None,
    ),
    "manifest-malformed": _case((*HOST, "claude"), lambda w: w.manifest("hooks.json", "{nope")),
    "manifest-list": _case((*HOST, "claude"), lambda w: w.manifest("hooks.json", "[1]")),
    "manifest-hooks-null": _case(
        (*HOST, "claude"), lambda w: w.manifest("hooks.json", '{"hooks": null}')
    ),
    "manifest-hooks-list": _case(
        (*HOST, "claude"), lambda w: w.manifest("hooks.json", '{"hooks": []}')
    ),
    "manifest-without-hooks": _case((*HOST, "claude"), lambda w: w.manifest("hooks.json", "{}")),
    "manifest-truthiness": _case(
        (*HOST, "claude"),
        lambda w: w.manifest(
            "hooks.json",
            '{"hooks": {"SessionStart": 0.0, "SessionEnd": "x", "SubagentStart": "", "PreCompact": [0], "PostCompact": false}}',
        ),
        check=lambda r: r["hooks"]["configured"]["SessionEnd"] is True,
    ),
    "manifest-not-utf8": _case(
        (*HOST, "claude"), lambda w: w.manifest("hooks.json", b'{"hooks": "\xff"}')
    ),
    "manifest-bom": _case(
        (*HOST, "claude"), lambda w: w.manifest("hooks.json", b'\xef\xbb\xbf{"hooks": {}}')
    ),
    "manifest-is-a-folder": _case(
        (*HOST, "claude"),
        lambda w: [w.manifest("codex.json", "{}"), (w.root / "plugin/hooks/hooks.json").mkdir()],
    ),
    "roles-in-home": _case(
        ("diagnostics",),
        with_roles("memory-curator", "memory-recorder"),
        check=lambda r: r["roles"]["installed"]["memory-curator"] is True,
    ),
    "roles-in-codex-home": _case(
        ("diagnostics",),
        lambda w: [
            with_roles("memory-researcher", home="elsewhere")(w),
            w.env.update(CODEX_HOME=str(w.root / "elsewhere")),
        ],
        check=lambda r: r["roles"]["installed"]["memory-researcher"] is True,
    ),
    "role-is-a-folder": _case(
        ("diagnostics",),
        lambda w: (w.root / "home/.codex/agents/memory-curator.toml").mkdir(parents=True),
    ),
    "no-home": _case(
        ("diagnostics",),
        lambda w: [w.tool("bin/codex"), w.env.update(HOME=None)],
        check=lambda r: not any(r["roles"]["installed"].values()),
    ),
    "store-unset": _case(
        ("diagnostics",), check=lambda r: (r["store"]["path"], r["store"]["source"]) == (None, None)
    ),
    "store-from-env": _case(
        ("diagnostics",),
        lambda w: [store_at(w), w.env.update(MEM_STORE=str(w.root / "home/store"))],
        check=lambda r: r["store"]["readable"] is True,
    ),
    "store-missing": _case(
        ("diagnostics",),
        lambda w: w.env.update(MEM_STORE=str(w.root / "nowhere")),
        check=lambda r: r["store"]["readable"] is False,
    ),
    "store-is-a-file": _case(
        ("diagnostics",),
        lambda w: [w.write("afile", "x"), w.env.update(MEM_STORE=str(w.root / "afile"))],
    ),
    "store-from-root-option": _case(
        ("--root", "relative/store", "diagnostics"),
        check=lambda r: r["store"]["source"] == "--root",
    ),
    "store-root-equals-form": _case(("--root=some//where/./x/", "diagnostics")),
    "store-root-over-env": _case(
        ("--root", "x", "diagnostics"), lambda w: w.env.update(MEM_STORE="/y")
    ),
    "store-empty-root": _case(
        ("--root", "", "diagnostics"), lambda w: w.env.update(MEM_STORE="/y")
    ),
    "store-from-config": _case(
        ("diagnostics",), _config_store, check=lambda r: r["store"]["source"] == "config file"
    ),
    "store-default": _case(
        ("diagnostics",), _default_store, check=lambda r: r["store"]["source"] == "default"
    ),
    "store-tilde": _case(("diagnostics",), lambda w: w.env.update(MEM_STORE="~/in-home")),
    "store-non-ascii": _case(
        ("diagnostics",), lambda w: w.env.update(MEM_STORE=str(w.root / "café \U0001f600"))
    ),
    "dependencies-found": _case(
        ("diagnostics",),
        with_tools("uv", "claude", "codex"),
        check=lambda r: all(r["dependencies"].values()),
    ),
    "dependencies-absent": _case(
        ("diagnostics",), check=lambda r: not any(r["dependencies"].values())
    ),
    "dependencies-not-executable": _case(
        ("diagnostics",), lambda w: [w.tool("bin/uv", mode=0o644), w.tool("bin/claude", mode=0o600)]
    ),
    "dependencies-folder-named-like-a-tool": _case(
        ("diagnostics",), lambda w: (w.root / "bin/uv").mkdir()
    ),
    "dependencies-path-spelling": _case(
        ("diagnostics",),
        lambda w: [
            with_tools("uv", "claude", "codex")(w),
            w.env.update(PATH=f"{w.root}//bin/:{w.root}/bin"),
        ],
    ),
    "dependencies-relative-path-entries": _case(
        ("diagnostics",),
        lambda w: [
            w.tool("home/uv"),
            w.tool("home/bin/claude"),
            w.env.update(PATH=f":.:bin:../home:{w.root}/nowhere"),
        ],
        check=lambda r: r["dependencies"]["uv"] is None,
    ),
    "dependencies-path-unset": _case(("diagnostics",), lambda w: w.env.update(PATH=None)),
    "dependencies-path-order": _case(
        ("diagnostics",),
        lambda w: [
            w.tool("home/uv"),
            w.tool("bin/uv"),
            w.env.update(PATH=f"{w.root}/home:{w.root}/bin"),
        ],
    ),
    "codex-from-mem-codex": _case(
        ("diagnostics",),
        lambda w: [
            w.tool("elsewhere/mycodex"),
            w.env.update(MEM_CODEX=str(w.root / "elsewhere/mycodex")),
        ],
        check=lambda r: r["dependencies"]["codex"].endswith("mycodex"),
    ),
    "codex-mem-codex-not-executable": _case(
        ("diagnostics",),
        lambda w: [
            w.tool("elsewhere/mycodex", mode=0o644),
            w.tool("bin/codex"),
            w.env.update(MEM_CODEX=str(w.root / "elsewhere/mycodex")),
        ],
        check=lambda r: r["dependencies"]["codex"].endswith("bin/codex"),
    ),
    "codex-mem-codex-missing": _case(
        ("diagnostics",), lambda w: w.env.update(MEM_CODEX=str(w.root / "gone"))
    ),
    "codex-mem-codex-as-written": _case(
        ("diagnostics",), lambda w: [w.tool("home/x/codex"), w.env.update(MEM_CODEX="x//codex")]
    ),
    "codex-vscode-without-extension": _case(
        ("diagnostics",),
        lambda w: [
            (w.root / "home/.vscode/extensions/other-1.0").mkdir(parents=True),
            (w.root / "home/.vscode-server").mkdir(),
        ],
    ),
    "last-hook": _case(
        (*HOST, "claude"),
        _site,
        check=lambda r: r["hooks"]["last_observed"]["hook"] == "session-end",
    ),
    "last-hook-of-the-other-host": _case(
        (*HOST, "codex"), _site, check=lambda r: r["hooks"]["last_observed"]["hook"] == "signal"
    ),
    "last-hook-offset-is-kept": _case(
        (*HOST, "claude"),
        _site,
        check=lambda r: r["hooks"]["last_observed"]["time"].endswith("+02:00"),
    ),
    "last-hook-unknown-host": _case(
        ("diagnostics",), lambda w: w.log(stamp(host="unknown", hook="signal"))
    ),
    "last-hook-none-for-host": _case(
        (*HOST, "claude"),
        lambda w: w.log(stamp(host="codex")),
        check=lambda r: r["hooks"]["last_observed"] is None,
    ),
    "last-hook-skips-other-hooks": _case(
        (*HOST, "claude"),
        lambda w: w.log(
            stamp("session-start"),
            stamp("pre-compact"),
            stamp("session-index", t="2026-01-01T00:00:00Z"),
            stamp("nonsense"),
        ),
        check=lambda r: r["hooks"]["last_observed"]["hook"] == "session-index",
    ),
    "last-hook-skips-bad-lines": _case(
        (*HOST, "claude"),
        lambda w: w.log(
            stamp("signal"),
            "{bad",
            "[1]",
            "3",
            '"x"',
            "",
            {"hook": "signal", "host": "claude"},
            stamp(t=3),
            {"t": "2026-01-01T00:00:00Z", "hook": ["signal"], "host": "claude"},
        ),
        check=lambda r: r["hooks"]["last_observed"]["hook"] == "signal",
    ),
    "last-hook-text-times": _case(
        (*HOST, "claude"),
        lambda w: w.log(stamp(t="2026-12-10T10:00:00"), stamp(t="2026-12-10T10:00:00-00:00")),
    ),
    "last-hook-without-final-newline": _case(
        (*HOST, "claude"), lambda w: w.log(stamp("signal"), tail="")
    ),
    "last-hook-crlf": _case(
        (*HOST, "claude"),
        _crlf,
        check=lambda r: r["hooks"]["last_observed"]["hook"] == "post-compact",
    ),
    "last-hook-beyond-the-tail": _case(
        (*HOST, "claude"), _many_lines, check=lambda r: r["hooks"]["last_observed"] is None
    ),
    "last-hook-log-is-a-folder": _case(
        (*HOST, "claude"), lambda w: (w.root / "data/hooks/log.jsonl").mkdir(parents=True)
    ),
    "last-hook-without-log": _case((*HOST, "claude")),
    "last-hook-data-unset": _case(
        (*HOST, "claude"), lambda w: w.env.update(MEM_DATA=None, HOME=str(w.root / "home"))
    ),
    "protocol-served": _case(("diagnostics",), env={"MEM_REQUIRE_PROTOCOL": "2"}),
    "everything": _case((*HOST, "claude"), _site, check=lambda r: r["store"]["readable"] is True),
}


@POSIX
@pytest.mark.parametrize("case", NATIVE, ids=list(NATIVE))
def test_diagnostics_is_native_and_byte_equal(case, commands, tmp_path):
    args, setup, env, check = NATIVE[case]
    report = native(commands, tmp_path, args, setup, env)
    assert check(report) in {None, True}


@POSIX
@pytest.mark.skipif(IS_ROOT, reason="root may enter any folder")
def test_a_store_the_process_cannot_enter_is_not_readable(commands, tmp_path):
    report = native(commands, tmp_path, ("diagnostics",), _unreadable)
    assert report["store"]["readable"] is False


@POSIX
@pytest.mark.skipif(not hasattr(os, "symlink"), reason="needs symlinks")
def test_a_symlinked_manifest_is_read_through(commands, tmp_path):
    def link(w: World) -> None:
        w.write("elsewhere/real.json", json.dumps({"hooks": {"SessionStart": [1]}}))
        (w.root / "plugin/hooks/hooks.json").symlink_to(w.root / "elsewhere/real.json")

    report = native(commands, tmp_path, (*HOST, "claude"), link)
    assert report["hooks"]["configured"]["SessionStart"] is True


@POSIX
def test_the_report_has_python_s_keys_in_order(commands, tmp_path):
    report = native(commands, tmp_path, (*HOST, "claude"), _site)
    assert list(report) == ["plugin_path", "host", "hooks", "roles", "store", "dependencies"]
    assert list(report["hooks"]) == ["manifest", "configured", "trust", "last_observed"]
    assert list(report["hooks"]["configured"]) == [
        "SessionStart",
        "SessionEnd",
        "SubagentStart",
        "PreCompact",
        "PostCompact",
    ]
    assert list(report["roles"]["installed"]) == [
        "memory-curator",
        "memory-recorder",
        "memory-researcher",
        "memory-status-checker",
        "memory-synthesizer",
    ]
    assert list(report["store"]) == ["path", "source", "readable"]
    assert list(report["dependencies"]) == ["uv", "claude", "codex"]


def _vscode(w: World) -> None:
    for version in ("1.2.3", "1.10.0", "1.9.9"):
        w.tool(
            f"home/.vscode-server/extensions/openai.chatgpt-{version}-linux-x64/bin/linux-x64/codex"
        )


def _unsearchable_hooks(w: World) -> None:
    with_plugin(w)
    w.lock(w.root / "plugin/hooks")


def _unsearchable_roles(w: World) -> None:
    w.write("home/.codex/agents/memory-curator.toml", "x\n")
    w.lock(w.root / "home/.codex")


# Lines the parser refuses: the setup, the arguments and the environment of each case.
REFUSED: dict[str, tuple[tuple[str, ...], Setup, dict[str, str | None]]] = {
    "bad-choice": ((*HOST, "vim"), with_plugin, {}),
    "missing-value": (("diagnostics", "--host"), with_plugin, {}),
    "repeated-option": ((*HOST, "claude", *HOST, "codex"), with_plugin, {}),
    "stray-word": (("diagnostics", "extra"), with_plugin, {}),
    "double-dash": (("diagnostics", "--"), with_plugin, {}),
    "root-is-an-option": (("--root", "-x", "diagnostics"), with_plugin, {}),
}
# Odd machines the binary still reports on.
ODD: dict[str, tuple[tuple[str, ...], Setup, dict[str, str | None]]] = {
    "log-line-not-utf8": (
        (*HOST, "claude"),
        lambda w: w.write(
            "data/hooks/log.jsonl", json.dumps(stamp()).encode() + b'\n{"x": "\xff"}\n'
        ),
        {},
    ),
    "root-user-home": (("diagnostics",), with_plugin, {"MEM_STORE": "~root/store"}),
    "root-tilde-without-home": (("--root", "~/x", "diagnostics"), with_plugin, {"HOME": None}),
    "vscode-extensions": (("diagnostics",), _vscode, {}),
    "no-home-no-codex": (("diagnostics",), with_plugin, {"HOME": None}),
    "log-time-with-fraction": (
        (*HOST, "claude"),
        lambda w: w.log(stamp(t="2026-12-10T10:00:00.250000Z")),
        {},
    ),
    "log-time-date-only": ((*HOST, "claude"), lambda w: w.log(stamp(t="2026-12-10")), {}),
    "log-time-impossible": (
        (*HOST, "claude"),
        lambda w: w.log(stamp("signal"), stamp(t="2026-02-30T10:00:00Z")),
        {},
    ),
    "log-time-non-ascii-of-25-bytes": (
        (*HOST, "claude"),
        lambda w: w.log(
            stamp("signal"),
            '{"t": "2026-12-10T10:00:0é+00:0", "hook": "session-end", "host": "claude"}',
        ),
        {},
    ),
    "log-line-nan": ((*HOST, "claude"), lambda w: w.log(stamp(), '{"x": NaN}'), {}),
    "log-line-lone-surrogate": (
        (*HOST, "claude"),
        lambda w: w.log(stamp(), '{"x": "\\ud800"}'),
        {},
    ),
    "manifest-nan": (
        (*HOST, "claude"),
        lambda w: w.manifest("hooks.json", '{"hooks": {"SessionStart": NaN}}'),
        {},
    ),
    "store-path-with-nul": (
        ("diagnostics",),
        lambda w: w.write("home/.config/agent-memory/store", "a\0b\n"),
        {"XDG_CONFIG_HOME": "<home>/.config"},
    ),
}
if not IS_ROOT:
    ODD |= {
        "hooks-folder-cannot-be-searched": ((*HOST, "claude"), _unsearchable_hooks, {}),
        "roles-folder-cannot-be-searched": (("diagnostics",), _unsearchable_roles, {}),
    }


def _fill(env: dict[str, str | None], root: Path) -> dict[str, str | None]:
    return {k: v.replace("<home>", str(root / "home")) if v else v for k, v in env.items()}


@POSIX
@pytest.mark.parametrize("case", REFUSED, ids=list(REFUSED))
def test_a_line_the_parser_refuses_writes_nothing(case, commands, tmp_path):
    args, setup, env = REFUSED[case]
    code, _, err, before, after = run(commands["lone"], tmp_path / "lone", args, setup, env)
    assert handed_over(list(args), code, err)
    assert before == after


@POSIX
@pytest.mark.parametrize("case", ODD, ids=list(ODD))
def test_an_odd_machine_is_reported_with_nothing_written(case, commands, tmp_path):
    args, setup, env = ODD[case]
    code, out, err, before, after = run(
        commands["lone"], tmp_path / "lone", args, setup, _fill(env, tmp_path / "lone")
    )
    assert code == 0, (code, err)
    assert "store" in json.loads(out) and before == after


@WINDOWS
@pytest.mark.parametrize("args", [("diagnostics",), (*HOST, "claude")])
def test_windows_reports_are_native_and_write_nothing(args, commands, tmp_path):
    """No plugin folder; the value of a key that prints a path differs between the two worlds."""
    env: dict[str, str | None] = {"MEM_PLUGIN_ROOT": None}
    nothing: Setup = lambda _w: None
    python = run(commands["python"], tmp_path / "python", args, nothing, env)
    code, out, err, before, after = run(commands["lone"], tmp_path / "lone", args, nothing, env)
    assert (code, before == after) == (0, True), err
    ours, theirs = json.loads(out), json.loads(python[1])
    ours.pop("problems", None)
    assert ours.keys() == theirs.keys()
    paths = {
        key
        for key in theirs
        if str(tmp_path / "python")
        in json.dumps(theirs[key], ensure_ascii=False).replace("\\\\", "\\")
    }
    assert {k: v for k, v in ours.items() if k not in paths} == {
        k: v for k, v in theirs.items() if k not in paths
    }


@pytest.mark.parametrize("flag", ["-h", "--help"])
@pytest.mark.parametrize("command", ["protocol", "diagnostics"])
def test_help_is_answered_by_the_binary(command, flag, commands, tmp_path):
    done = subprocess.run(
        [*commands["lone"], command, flag], capture_output=True, timeout=120, check=False, env={}
    )
    assert done.returncode == 0 and done.stderr == b""
    assert (b"--host" in done.stdout) == (command == "diagnostics")
    assert done.stdout.startswith(b"print the" if command == "protocol" else b"report local")


# `mem protocol`


def protocol_run(
    command: list[str], root: Path, args: tuple[str, ...], env: dict[str, str | None]
) -> Result:
    return run(command, root, args, lambda _w: None, env)


def test_protocol_prints_what_python_prints(commands, tmp_path):
    expected = protocol_run(commands["python"], tmp_path / "python", ("protocol",), {})
    assert protocol_run(commands["lone"], tmp_path / "lone", ("protocol",), {}) == expected
    assert expected[0] == 0 and not expected[2]


def test_the_binary_prints_the_revisions_python_holds(commands, tmp_path):
    """The two lists live twice (`core/protocol.py` and `mem::protocol`): the binary's must be Python's."""
    _, out, _, _, _ = protocol_run(commands["lone"], tmp_path, ("protocol",), {})
    printed = json.loads(out)
    assert printed["protocols"] == list(protocol.PROTOCOLS)
    assert printed["hook_events"] == list(protocol.HOOK_EVENTS)
    assert printed["version"] == protocol.package_version()
    assert list(printed) == ["version", "protocols", "hook_events"]


@pytest.mark.parametrize("args", [("--root", "x", "protocol"), ("--root=x", "protocol")])
@pytest.mark.parametrize(
    "env",
    [
        {},
        {"MEM_SANDBOX": "1"},
        {"MEM_REQUIRE_PROTOCOL": "2"},
        {"MEM_REQUIRE_PROTOCOL": "1"},
        {"MEM_STORE": "~nosuchuser/x"},
    ],
)
def test_protocol_ignores_the_store(args, env, commands, tmp_path):
    expected = protocol_run(commands["python"], tmp_path / "python", args, env)
    assert protocol_run(commands["lone"], tmp_path / "lone", args, env) == expected
    assert expected[0] == 0


PROTOCOL_DEFERRED: dict[str, tuple[tuple[str, ...], dict[str, str | None]]] = {
    "abbreviated-help": (("protocol", "--he"), {}),
    "stray-word": (("protocol", "extra"), {}),
    "double-dash": (("protocol", "--"), {}),
    "unknown-option": (("protocol", "--bogus"), {}),
}


@pytest.mark.parametrize("case", PROTOCOL_DEFERRED, ids=list(PROTOCOL_DEFERRED))
def test_protocol_what_the_binary_cannot_match_is_python_s(case, commands, tmp_path):
    args, env = PROTOCOL_DEFERRED[case]
    python = protocol_run(commands["python"], tmp_path / "python", args, env)
    beside = settled(protocol_run(commands["rust"], tmp_path / "rust", args, env))
    assert_same_outcome(list(args), beside[:3], settled(python)[:3])
    assert beside[3:] == settled(python)[3:]
    code, _, err, before, after = protocol_run(commands["lone"], tmp_path / "lone", args, env)
    assert handed_over(list(args), code, err)
    assert before == after
