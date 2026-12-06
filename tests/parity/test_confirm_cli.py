"""Differential test of the native `mem confirm` / `mem observe` against the Python launcher (Task 12a2 of the Rust port plan).

One machine (a project in a git repository, a store with global memories, a data folder) is built once. Each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary, so both start from
the same bytes and the same paths. Compared: exit code, stdout, stderr; every file under the machine (records in the
canonical tagged form, types and key order kept, with the byte-equality rate reported; `.curation-log`, the usage
log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK` + `MEM_TEST_NOW`). The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing and
hands the call over (its lone run names the missing launcher and the machine stays as it was), and that `mem-py`
beside it gives Python's answer. A last test runs Python and Rust `confirm` on one memory in a loop and checks that
no `observed` increment is lost. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import concurrent.futures
import datetime
import json
import os
import shutil
import stat
import subprocess
import sys
import sysconfig
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import frontmatter
from memory_cli.memories import write
from parity import yaml_canon
from support.paths import ENGINE

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
TODAY = datetime.date(2026, 12, 6)
NOW = "1796544000"  # 2026-12-06T08:00:00Z
IGNORED = {"memory-write.lock"}
# what each run leaves: the records' canonical forms differ in bytes (not in types) only where `yaml::dump` documents it
BYTE_RATE: dict[str, int] = {"bytes": 0, "types": 0}


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", observed: int | None = 2, **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}"]
    if observed is not None:
        lines.append(f"observed: {observed}")
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


FINDING: dict[str, Any] = {"kind": "finding", "sources": "\n- https://example.org/a"}
RECORDS: dict[str, str] = {
    "live-lesson": record("A live lesson"),
    "live-finding": record("A finding without end", **FINDING),
    "finding-soon": record("A finding ending soon", valid_until=day(10), **FINDING),
    "finding-later": record("A finding ending later", valid_until=day(300), **FINDING),
    "state-ended": record("A state that ended", kind="state", valid_until=day(-3)),
    "state-cold": record("A state long past", kind="state", valid_until=day(-45)),
    "state-forgotten-age": record("A state past forget_after", kind="state", valid_until=day(-90)),
    "manual-ended": record("Manual and past", valid_until=day(-5), valid_until_set="manual"),
    "manual-future": record("Manual and ahead", valid_until=day(40), valid_until_set="manual"),
    "manual-none-state": record(
        "State with no end by hand", kind="state", valid_until_set="manual"
    ),
    "forgotten": record("A forgotten one", status="forgotten", forgotten=day(-9)),
    "refuted": record("A refuted one", status="refuted", refuted=day(-9)),
    "decision": record("A decision", kind="decision", observed=7),
    "pitfall": record("A pitfall", kind="pitfall", observed=1),
    "last-date": record("Last observed as a date", last_observed=day(-4)),
    "last-string": record("Last observed as a string", last_observed=f"'{day(-4)}'"),
    "no-observed": record("No observed key", observed=None),
    "big-observed": record("A large count", observed=99999999999999999999999),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "bom": "﻿" + record("A BOM record"),
    "unicode": record("Café ñandú — 日本語 ✓"),
    "extra-keys": record("Keys the engine does not know", color="blue", short="'A short form'"),
    "transcript": record(
        "A transcript lesson", origin="transcript", sources="\n- session s1", weight="light"
    ),
    "transcript-ended": record(
        "A transcript lesson ended",
        origin="transcript",
        sources="\n- session s1\n- session s2",
        valid_until=day(-3),
    ),
    "moved": record("A moved memory", moved_to="'../elsewhere/live-lesson'"),
    "moved-bare": record("Moved with no folder", moved_to="live-lesson"),
    "both-scopes": record("In both scopes"),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "broken": "---\nclaim: [oops\n---\n",
    "no-frontmatter": "no frontmatter at all\n",
    "ae": record("Under a name with a dash", kind="constraint"),
}
GLOBAL_ONLY = {
    "g-lesson": record("A global lesson"),
    "g-finding": record("A global finding", valid_until=day(5), **FINDING),
    "g-quarantined": record(
        "A global transcript lesson still unconfirmed",
        origin="transcript",
        sources="\n- session s1",
    ),
    "g-manual": record("Global manual end", valid_until=day(-2), valid_until_set="manual"),
}


@dataclass
class Machine:
    root: Path
    env: dict[str, str] = field(default_factory=dict)

    @property
    def project(self) -> Path:
        return self.root / "home" / "proj"

    @property
    def store(self) -> Path:
        return self.root / "home" / "store"

    @property
    def data(self) -> Path:
        return self.root / "home" / "data"

    @property
    def elsewhere(self) -> Path:
        return self.root / "home" / "elsewhere"


def build(root: Path) -> Machine:
    home = root / "home"
    machine = Machine(root)
    machine.env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "MEM_STORE": str(machine.store),
        "MEM_DATA": str(machine.data),
        "MEM_TODAY": TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": NOW,
        "PYTHONUTF8": "1",
    }
    machine.elsewhere.mkdir(parents=True)
    machine.project.mkdir(parents=True)
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-C", str(machine.project)]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "commit", "-q", "--allow-empty", "-m", "x"], check=True, capture_output=True
    )
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
        if name in {"live-lesson", "both-scopes", "finding-soon", "transcript"}:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL_ONLY.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    # records the engine's own writer made, and one the CLI wrote and rewrote
    for scope, folder in (("project", project_folder), ("global", global_folder)):
        write.write_memory(
            folder,
            scope,
            kind="pitfall",
            claim=f"Engine written in {scope}",
            body="Why it matters.\n",
            today=TODAY - datetime.timedelta(days=3),
            context="where it applies",
        )
        write.write_memory(
            folder,
            scope,
            kind="finding",
            claim=f"Engine written finding in {scope}",
            body="",
            today=TODAY - datetime.timedelta(days=3),
            sources=["https://example.org/b"],
        )
    cli(machine, "remember", "--global", "--kind", "lesson", "--claim", "CLI written lesson")
    cli(machine, "observe", "--global", "cli-written-lesson", today=day(-1))
    cli(machine, "remember", "--kind", "decision", "--claim", "CLI written project decision")
    cli(machine, "observe", "cli-written-project-decision", today=day(-2))
    return machine


def cli(machine: Machine, *args: str, today: str | None = None) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= machine.env | {"PYTHONPATH": str(ENGINE), "MEM_SANDBOX": "1", "MEM_USAGE_LOG": "0"}
    env["MEM_TODAY"] = today or day(-3)
    done = subprocess.run(
        [sys.executable, "-m", "memory_cli", *args],
        capture_output=True,
        text=True,
        env=env,
        cwd=machine.project,
        check=False,
        timeout=120,
    )
    assert done.returncode == 0, (args, done.stderr)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("confirm-cli"))


@pytest.fixture(scope="module")
def lone(mem_binary, tmp_path_factory) -> list[str]:
    """The binary with no `mem-py` beside it: a call it defers fails, so a passing case ran natively."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, folder / "mem")
    return [str(folder / "mem")]


@pytest.fixture(scope="module")
def beside(mem_binary, tmp_path_factory) -> list[str]:
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    folder = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, folder / "mem")
    shutil.copy2(LAUNCHER, folder)
    return [str(folder / "mem")]


@dataclass
class Call:
    args: list[str]
    env: dict[str, str] = field(default_factory=dict)
    where: str = "project"


Run = tuple[int, str, str]


def _writable_then_retry(function, path, _error) -> None:
    """Windows refuses to delete a read-only file, and git writes its objects read-only."""
    Path(path).chmod(stat.S_IWRITE)
    function(path)


def reset(machine: Machine, work: Path) -> Path:
    """A fresh copy of the machine at `work`; the same path every time within one test."""
    if work.exists():
        shutil.rmtree(work, onexc=_writable_then_retry)
    shutil.copytree(machine.root, work, symlinks=True)
    return work


def execute(command: list[str], machine: Machine, work: Path, calls: list[Call]) -> list[Run]:
    home = work / "home"
    results = []
    for call in calls:
        env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
        base = {
            key: value.replace(str(machine.root), str(work)) for key, value in machine.env.items()
        }
        env |= base | call.env
        done = subprocess.run(
            [*command, *call.args],
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=env,
            cwd=home / ("proj" if call.where == "project" else "elsewhere"),
            check=False,
            timeout=120,
        )
        results.append((
            done.returncode,
            done.stdout.replace(str(work), "WORK"),
            done.stderr.replace(str(work), "WORK"),
        ))
    return results


def snapshot(work: Path) -> dict[str, Any]:
    """Every file under the machine: records as their canonical tagged form, the rest as bytes."""
    seen: dict[str, Any] = {}
    for path in sorted(work.rglob("*")):
        relative = path.relative_to(work)
        if ".git" in relative.parts or not path.is_file() or path.name in IGNORED:
            continue
        data = path.read_bytes()
        if path.suffix == ".md":
            parts = frontmatter.split(data.decode("utf-8"))
            seen[relative.as_posix()] = (
                None
                if parts is None
                else (
                    yaml_canon.load(parts.head, "safe"),
                    parts.body,
                    parts.bom,
                    parts.eol,
                    parts.close,
                )
            )
        else:
            seen[relative.as_posix()] = data
    return seen


def raw(work: Path) -> dict[str, bytes]:
    return {
        path.relative_to(work).as_posix(): path.read_bytes()
        for path in sorted(work.rglob("*.md"))
        if ".git" not in path.relative_to(work).parts
    }


def compare(
    native: list[str],
    machine: Machine,
    tmp_path: Path,
    calls: list[Call],
    setup: Callable[[Path], None] | None = None,
) -> list[Run]:
    where = tmp_path / "m"
    outcomes = []
    for command in ([str(LAUNCHER)], native):
        work = reset(machine, where)
        if setup is not None:
            setup(work)
        before = raw(work)
        results = execute(command, machine, work, calls)
        outcomes.append((results, snapshot(work), raw(work), before))
    (py_results, py_files, py_raw, before), (rs_results, rs_files, rs_raw, _) = outcomes
    assert rs_results == py_results
    assert rs_files == py_files
    for name, text in py_raw.items():
        if text != before.get(name):
            BYTE_RATE["bytes" if rs_raw[name] == text else "types"] += 1
    return py_results


def seed_registry(content: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        if content is None:
            path.unlink(missing_ok=True)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        # as JSON holds it: a Windows path doubles its backslashes
        project = json.dumps(str(work / "home" / "proj"))[1:-1]
        path.write_text(content.replace("PROJECT", project), encoding="utf-8")

    return setup


NATIVE_HANDLES = [
    "live-lesson",
    "live-finding",
    "finding-soon",
    "finding-later",
    "state-ended",
    "state-cold",
    "state-forgotten-age",
    "manual-ended",
    "manual-future",
    "manual-none-state",
    "forgotten",
    "refuted",
    "decision",
    "pitfall",
    "last-date",
    "last-string",
    "no-observed",
    "crlf",
    "bom",
    "unicode",
    "extra-keys",
    "transcript",
    "transcript-ended",
    "both-scopes",
    "ae",
    "engine-written-in-project",
    "engine-written-finding-in-project",
    "cli-written-project-decision",
]


@pytest.mark.parametrize("command", ["confirm", "observe"])
@pytest.mark.parametrize("handle", NATIVE_HANDLES)
def test_a_project_memory_is_confirmed_as_python_does(command, handle, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call([command, handle])])
    assert code == 0
    assert out.startswith(f"m:{handle}\tobserved ")


@pytest.mark.parametrize("handle", ["live-lesson", "m:live-lesson", "m:finding-soon"])
def test_the_prefix_of_a_handle_is_optional(handle, lone, machine, tmp_path):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(["confirm", handle])])
    assert code == 0


GLOBAL_HANDLES = [
    "g-lesson",
    "g-finding",
    "g-quarantined",
    "g-manual",
    "both-scopes",
    "engine-written-in-global",
    "engine-written-finding-in-global",
    "cli-written-lesson",
]


@pytest.mark.parametrize("handle", GLOBAL_HANDLES)
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_a_global_memory_is_confirmed_as_python_does(handle, where, lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone, machine, tmp_path, [Call(["observe", "--global", handle], where=where)]
    )
    assert code == 0


def test_a_root_that_is_not_a_folder_changes_nothing_for_a_memory(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone, machine, tmp_path, [Call(["--root", "NOWHERE", "confirm", "live-lesson"])]
    )
    assert code == 0


def test_the_global_flag_picks_the_scope_of_a_handle_in_both(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "both-scopes"]), Call(["confirm", "--global", "both-scopes"])],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_a_repeated_confirm_the_same_day_counts_twice(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["confirm", "state-ended"]),
            Call(["observe", "state-ended"]),
            Call(["confirm", "state-ended"]),
        ],
    )
    assert [out.split("\t")[1].split(";")[0].strip() for _, out, _ in outcomes] == [
        "observed 3",
        "observed 4",
        "observed 5",
    ]


def test_a_confirm_on_a_later_day_renews_again(lone, machine, tmp_path):
    later = {"MEM_TODAY": day(40)}
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "finding-soon"]), Call(["confirm", "finding-soon"], env=later)],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_the_usage_line_and_the_log_of_the_record_are_written(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["confirm", "live-lesson"], env={"MEM_USAGE_LOG": ""})])
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [json.loads(line)["cmd"] for line in usage] == ["confirm"]
    log = (work / "home" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert '"action": "confirm"' in log and '"t": "2026-12-06T08:00:00Z"' in log


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "today": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
    "extra-key": '{\n  "a": {\n    "path": "/x/a",\n    "seen": "2026-01-01"\n  },\n  "proj": {\n    "path": "PROJECT",\n    "tag": "x",\n    "seen": "2026-12-01"\n  }\n}\n',
    "no-seen": '{\n  "proj": {\n    "path": "PROJECT"\n  }\n}\n',
    "name-taken": '{\n  "proj": {\n    "path": "/elsewhere/proj",\n    "seen": "2026-12-01"\n  }\n}\n',
    "empty": "{}\n",
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
}
# a registry `Locations` cannot read makes the binary defer while it resolves the project: Python prints nothing
UNREADABLE_REGISTRIES = {
    "unreadable": "{oops",
    "wrong-shape": '{"proj": {"seen": "2026-12-01"}}',
    "linked": '{"proj": {"path": "PROJECT", "link": "slug", "seen": "2026-12-01"}}',
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "live-lesson"])],
        seed_registry(REGISTRIES[registry]),
    )


@pytest.mark.parametrize("registry", list(UNREADABLE_REGISTRIES))
def test_a_registry_that_locations_cannot_use_goes_to_python(
    registry, lone, beside, machine, tmp_path
):
    setup = seed_registry(UNREADABLE_REGISTRIES[registry])
    calls = [Call(["confirm", "live-lesson"])]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(_, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err and snapshot(work) == before


def test_a_global_memory_leaves_the_registry_alone(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", "--global", "g-lesson"])],
        seed_registry(REGISTRIES["old-day"]),
    )
    registry = (tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8")
    assert "2026-12-01" in registry


@pytest.mark.parametrize("handle", ["moved", "moved-bare"])
def test_a_moved_memory_is_refused_in_the_words_of_python(handle, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["confirm", handle])])
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: m:{handle} moved to ")


def test_a_settings_layer_changes_the_renewal(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_text(
            "lifetimes:\n  finding: 20\n  lesson: 15\n", encoding="utf-8"
        )
        (work / "home" / "config" / "agent-memory").mkdir(parents=True, exist_ok=True)
        (work / "home" / "config" / "agent-memory" / "settings.yaml").write_text(
            "lifetimes:\n  state: 12\n", encoding="utf-8"
        )

    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["confirm", name]) for name in ("live-finding", "live-lesson", "state-ended")],
        setup,
    )
    assert [out.split("\t")[0] for _, out, _ in outcomes] == [
        "m:live-finding",
        "m:live-lesson",
        "m:state-ended",
    ]


DEFERRED = {
    "source": (["confirm", "live-lesson", "--source", "session s9"], {}),
    "source-transcript": (["confirm", "transcript", "--source", "session s9"], {}),
    "note": (["confirm", "live-lesson", "--source", "session s9", "--note", "text"], {}),
    "by-owner": (["confirm", "transcript", "--by-owner"], {}),
    "for": (["confirm", "live-lesson", "--for", "3d"], {}),
    "for-default": (["confirm", "transcript", "--for", "default"], {}),
    "until": (["confirm", "live-lesson", "--until", "2027-01-01"], {}),
    "outcome": (["confirm", "live-lesson", "--source", "session s9", "--outcome", "worked"], {}),
    "seen-on": (
        ["confirm", "live-lesson", "--source", "session s9", "--seen-on", "2026-12-01"],
        {},
    ),
    "observe-for": (["observe", "live-lesson", "--for", "none"], {}),
    "abbreviation": (["confirm", "live-lesson", "--glob"], {}),
    "abbreviated-for": (["confirm", "live-lesson", "--fo", "3d"], {}),
    "equals-form": (["confirm", "live-lesson", "--for=3d"], {}),
    "no-handle": (["confirm"], {}),
    "two-handles": (["confirm", "live-lesson", "pitfall"], {}),
    "dashes": (["confirm", "--", "live-lesson"], {}),
    "help": (["confirm", "--help"], {}),
    "unknown-option": (["confirm", "live-lesson", "--bogus"], {}),
    "unknown-handle": (["confirm", "no-such-memory"], {}),
    "empty-handle": (["confirm", ""], {}),
    "global-only-without-flag": (["confirm", "g-lesson"], {}),
    "global-missing": (["confirm", "--global", "no-such-memory"], {}),
    "broken-record": (["confirm", "broken"], {}),
    "no-frontmatter-record": (["confirm", "no-frontmatter"], {}),
    "datetime-value": (["confirm", "datetime-record"], {}),
    "huge-count": (["confirm", "big-observed"], {}),
    "sandbox": (["confirm", "live-lesson"], {"MEM_SANDBOX": "1"}),
    "protocol": (["confirm", "live-lesson"], {"MEM_REQUIRE_PROTOCOL": "1"}),
    "bad-clock-pin": (["confirm", "live-lesson"], {"MEM_TODAY": "not-a-day"}),
    "abbreviated-command": (["conf", "live-lesson"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    calls = [Call(args, env=env)]
    compare(beside, machine, tmp_path / "beside", calls)
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0


def test_the_bad_settings_of_a_layer_go_to_python_which_words_the_problem(
    lone, beside, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_text(
            "lifetimes:\n  finding: 0\n", encoding="utf-8"
        )

    compare(beside, machine, tmp_path / "beside", [Call(["confirm", "live-lesson"])], setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(_, _, err)] = execute(lone, machine, work, [Call(["confirm", "live-lesson"])])
    assert "mem-py" in err and snapshot(work) == before


def test_a_project_outside_any_repository_goes_to_python(lone, beside, machine, tmp_path):
    calls = [Call(["confirm", "live-lesson"], where="elsewhere")]
    compare(beside, machine, tmp_path / "beside", calls)
    work = reset(machine, tmp_path / "lone")
    [(_, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err


def test_a_registry_the_port_cannot_write_back_goes_to_python_before_the_record_is_written(
    lone, beside, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 1.5}}'
    calls = [Call(["confirm", "live-lesson"])]
    compare(beside, machine, tmp_path / "beside", calls, seed_registry(registry))
    work = reset(machine, tmp_path / "lone")
    seed_registry(registry)(work)
    before = snapshot(work)
    [(_, _, err)] = execute(lone, machine, work, calls)
    assert "mem-py" in err and snapshot(work) == before


def test_a_read_only_store_goes_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    calls = [Call(["confirm", "--global", "g-lesson"], env={"MEM_MEMORIES": "STORE/memories"})]

    # MEM_MEMORIES is resolved against the copy: spell it out
    def spelled(command: list[str], work: Path) -> list[Run]:
        return execute(
            command,
            machine,
            work,
            [Call(calls[0].args, env={"MEM_MEMORIES": str(work / "home" / "store" / "memories")})],
        )

    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        before = snapshot(work)
        outcomes.append((spelled(command, work), snapshot(work) == before))
    (py_run, py_unchanged), (rs_run, rs_unchanged) = outcomes
    assert py_unchanged and rs_unchanged
    assert "read-only" in py_run[0][2] and "mem-py" in rs_run[0][2]
    del beside


def test_the_write_lock_held_by_python_makes_the_binary_wait_and_answer_busy(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    # the Python side of the lock is proven by `test_write_lock_cross`; here the Rust side of this command
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    hold = subprocess.Popen(
        [*lone, "__hold-write-lock"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    )
    assert hold.stdout is not None and hold.stdin is not None
    assert hold.stdout.readline().strip() == "held"
    try:
        done = subprocess.run(
            [*lone, "confirm", "live-lesson"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 6
    assert done.stderr.startswith("mem: another mem command is writing memories (waited 2 s)")


def test_python_and_rust_confirm_on_one_memory_lose_no_increment(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    path = work / "home" / "proj" / ".memory" / "live-lesson.md"
    start = 2
    rounds = 8
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}

    def loop(command: list[str]) -> list[int]:
        codes = []
        for _ in range(rounds):
            done = subprocess.run(
                [*command, "confirm", "live-lesson"],
                capture_output=True,
                text=True,
                env=env,
                cwd=work / "home" / "proj",
                check=False,
                timeout=120,
            )
            codes.append(done.returncode)
        return codes

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        both = list(pool.map(loop, [[str(LAUNCHER)], lone]))
    assert both == [[0] * rounds, [0] * rounds]
    parts = frontmatter.split(path.read_text("utf-8"))
    assert parts is not None
    observed = yaml_canon.load(parts.head, "safe")
    assert ["int", str(start + 2 * rounds)] in [
        value for _, value in observed[1] if isinstance(value, list)
    ]


def test_the_byte_rate_of_the_written_records_is_reported(capsys):
    with capsys.disabled():
        print(f"\nrecords written by both implementations: {BYTE_RATE}")
