"""Differential test of the native `mem remember` against the Python launcher (Task 12c of the Rust port plan).

One machine (a git project with no `.memory/` yet, a store, a data folder) is built once. Each case resets a copy,
runs the command through `mem-py`, resets it again and runs the Rust binary: exit code, stdout, stderr, every file
under the machine (new records in the canonical tagged form, with the byte-equality rate reported; `projects.json`,
the usage log, `.git/info/exclude` byte for byte) must match. The native cases run a binary with no `mem-py`
beside it, so a deferral fails; the deferral cases show that the binary writes nothing and hands the call over.
Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import concurrent.futures
import datetime
import os
import shutil
import subprocess
import sysconfig
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import frontmatter
from parity import yaml_canon

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
TODAY = datetime.date(2026, 12, 6)
NOW = "1796544000"
BYTE_RATE: dict[str, int] = {"bytes": 0, "types": 0}
LESSON = ["remember", "--kind", "lesson", "--claim"]


@dataclass
class Machine:
    root: Path
    env: dict[str, str] = field(default_factory=dict)


@dataclass
class Call:
    args: list[str]
    env: dict[str, str] = field(default_factory=dict)
    where: str = "project"
    stdin: str | None = None


Run = tuple[int, str, str]


def record(claim: str, *, kind: str = "lesson", body: str = "Body.", **extra: str) -> str:
    lines = ["---", f"kind: {kind}", f"claim: {claim}", "created: 2026-11-20", "observed: 3"]
    lines += ["status: active", *(f"{key}: {value}" for key, value in extra.items())]
    return "\n".join([*lines, "---", f"{body}\n"])


EXISTING = {
    "cache-invalidation-is-hard": record("Cache invalidation is hard", body="Naming things too."),
    "resume-x": record("resume x"),
    "retries-with-backoff": record(
        "Retries with backoff beat fixed sleeps", body="Jitter matters for retries.\n"
    ),
    "ended-state": record("An ended state", kind="state", valid_until="2026-11-30"),
}


def build(root: Path) -> Machine:
    home = root / "home"
    machine = Machine(root)
    machine.env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "MEM_STORE": str(home / "store"),
        "MEM_DATA": str(home / "data"),
        "MEM_TODAY": TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": NOW,
        "PYTHONUTF8": "1",
    }
    (home / "elsewhere").mkdir(parents=True)
    (home / "store").mkdir()
    (home / "store" / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    project = home / "proj"
    project.mkdir()
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-C", str(project)]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "commit", "-q", "--allow-empty", "-m", "x"], check=True, capture_output=True
    )
    (home / "body.md").write_bytes(b"Why it matters.\r\nSecond line without end")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("remember-cli"))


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


def reset(machine: Machine, work: Path) -> Path:
    if work.exists():
        shutil.rmtree(work)
    shutil.copytree(machine.root, work, symlinks=True)
    return work


def seeded(*names: str) -> Callable[[Path], None]:
    """Existing records in the project's `.memory/` (all of `EXISTING` without names)."""

    def setup(work: Path) -> None:
        folder = work / "home" / "proj" / ".memory"
        folder.mkdir(exist_ok=True)
        for name in names or tuple(EXISTING):
            (folder / f"{name}.md").write_text(EXISTING[name], encoding="utf-8")

    return setup


def environment(machine: Machine, work: Path, extra: dict[str, str]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    return env | {k: v.replace(str(machine.root), str(work)) for k, v in extra.items()}


def execute(command: list[str], machine: Machine, work: Path, calls: list[Call]) -> list[Run]:
    results = []
    for call in calls:
        done = subprocess.run(
            [*command, *call.args],
            input=call.stdin,
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=environment(machine, work, call.env),
            cwd=work / "home" / ("proj" if call.where == "project" else "elsewhere"),
            check=False,
            timeout=120,
        )
        results.append((
            done.returncode,
            done.stdout.replace(str(work), "WORK"),
            done.stderr.replace(str(work), "WORK"),
        ))
    return results


def snapshot(work: Path) -> dict[str, object]:
    """Every file under the machine: records as their canonical tagged form, the rest as bytes; the git exclude too."""
    seen: dict[str, object] = {}
    for path in sorted(work.rglob("*")):
        relative = path.relative_to(work)
        keep = relative.parts[-3:] == (".git", "info", "exclude")
        if (
            (".git" in relative.parts and not keep)
            or not path.is_file()
            or path.name == "memory-write.lock"
        ):
            continue
        data = path.read_bytes()
        if path.suffix == ".md" and relative.parts[0] == "home" and path.name != "body.md":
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


def compare(native, machine, tmp_path, calls, setup=None) -> list[Run]:
    outcomes = []
    for command in ([str(LAUNCHER)], native):
        work = reset(machine, tmp_path / "m")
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


def deferred(engines, machine, tmp_path, calls, setup=None) -> str:
    """Python answers through `beside`; `lone` writes nothing and names the missing launcher."""
    lone, beside = engines
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    results = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    err = results[-1][2]
    assert "mem-py" in err and results[-1][0] != 0
    return err


CLAIMS = {
    "plain": "A plain claim about caching",
    "colon": "Rule: always colon: separated, key: value",
    "numeric": "12345",
    "float-like": "3.14",
    "bool-like": "yes",
    "null-like": "null",
    "date-like": "2026-12-06",
    "quotes": "He said \"hi\" and it's 'fine'",
    "hash": "# not a comment # either",
    "leading-dash": "x - y",
    "brackets": "[a, b] {c: d}",
    "ampersand": "&anchor *alias !tag @at `tick` % pct",
    "unicode": "Café ñandú — 日本語 ✓ über",
    "emoji": "Ship it 🚀 now 😀",
    "accents": "Résumé naïve façade Zoë",
    "ligature": "œuvre ß Straße ÆØ",
    "whitespace": "  many   spaces\tand\ttabs  ",
    "only-symbols": "?! ...",
    "long": "word " * 60,
    "long-slug": "alpha-beta gamma-delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron",
    "tilde": "~ tilde first",
    "percent": "100% sure",
    "question": "? question first",
    "same-slug-as-existing": "Resume x!",
    "cased-duplicate-words": "retries WITH backoff beat fixed sleeps",
}


@pytest.mark.parametrize("name", list(CLAIMS))
def test_a_claim_is_written_as_python_writes_it(name, lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call([*LESSON, CLAIMS[name]])], seeded())
    assert code in {0, 3}
    assert out.startswith("m:") or code == 3


NATIVE_OPTIONS = {
    "context": ["--context", "where it  applies\n here"],
    "topic": ["--topic", "api design"],
    "empty-topic": ["--topic", ""],
    "weight": ["--weight", "strong"],
    "reach": ["--reach", "general"],
    "body-file": ["--body-file", "WORK/home/body.md"],
    "empty-body-file": ["--body-file", ""],
    "force": ["--force"],
    "owner-approved": ["--owner-approved"],
    "everything": [
        "--context",
        "c",
        "--topic",
        "t",
        "--weight",
        "light",
        "--reach",
        "project",
        "--force",
    ],
}


@pytest.mark.parametrize("name", list(NATIVE_OPTIONS))
@pytest.mark.parametrize("kind", ["lesson", "decision", "state", "pitfall", "constraint"])
def test_each_native_option_and_kind_is_written_as_python_writes_it(
    name, kind, lone, machine, tmp_path
):
    work = tmp_path / "m"
    args = [a.replace("WORK", str(work)) for a in NATIVE_OPTIONS[name]]
    [(code, out, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["remember", "--kind", kind, "--claim", "Option claim", *args])],
    )
    assert code == 0 and out.startswith("m:option-claim\t.memory/option-claim.md")


def test_the_first_write_excludes_the_memory_folder_and_a_second_does_not_repeat_it(
    lone, machine, tmp_path
):
    outcomes = compare(lone, machine, tmp_path, [Call([*LESSON, "one"]), Call([*LESSON, "two"])])
    assert [code for code, _, _ in outcomes] == [0, 0]
    exclude = (tmp_path / "m" / "home" / "proj" / ".git" / "info" / "exclude").read_text("utf-8")
    assert exclude.count(".memory/") == 1


EXCLUDES = {
    "no-file": None,
    "plain": "# header\n*.log\n",
    "no-newline": "*.log",
    "crlf": "*.log\r\n*.tmp\r\n",
    "already": "*.log\n.memory\n",
    "already-slash": "/.memory/\n",
    "empty": "",
}


@pytest.mark.parametrize("name", list(EXCLUDES))
def test_the_git_exclude_file_is_written_byte_for_byte(name, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".git" / "info" / "exclude"
        path.unlink(missing_ok=True)
        if EXCLUDES[name] is not None:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(EXCLUDES[name].encode())

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_an_existing_memory_folder_leaves_the_exclude_alone(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], seeded("resume-x"))


def test_an_exclude_that_cannot_be_read_is_warned_about(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".git" / "info" / "exclude"
        path.unlink(missing_ok=True)
        path.mkdir(parents=True)

    [(code, _, err)] = compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)
    assert code == 0 and "could not add .memory/" in err


def test_the_same_claim_twice_is_refused_then_forced_with_a_suffix(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call([*LESSON, "Twice"]),
            Call([*LESSON, "TWICE!"]),
            Call([*LESSON, "Twice", "--force"]),
            Call([*LESSON, "Twice", "--force"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 3, 0, 0]
    assert [out.split("\t")[0] for _, out, _ in outcomes] == [
        "m:twice",
        "",
        "m:twice-2",
        "m:twice-3",
    ]


def test_claims_with_one_slug_get_numbered_files(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, claim]) for claim in ("Résumé a", "resume a", "Resume-A!", "resume   a")],
    )
    assert [out.split("\t")[0] for _, out, _ in outcomes][:2] == ["m:resume-a", "m:resume-a-2"]


def test_a_live_duplicate_in_the_folder_is_refused_with_its_handle(lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call([*LESSON, "cache invalidation: IS hard"])], seeded()
    )
    assert (code, out) == (3, "") and "m:cache-invalidation-is-hard\t" in err


def test_an_ended_memory_is_not_a_duplicate(lone, machine, tmp_path):
    [(code, _, _)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["remember", "--kind", "state", "--claim", "An ended state"])],
        seeded(),
    )
    assert code == 0


def test_related_memories_are_named_on_stderr(lone, machine, tmp_path):
    [(code, _, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Retries and jitter beat fixed backoff sleeps"])],
        seeded(),
    )
    assert code == 0 and "related memories" in err and "m:retries-with-backoff" in err


def test_a_lifetime_setting_gives_the_end_date(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory"
        path.mkdir(parents=True)
        (path / "settings.yaml").write_text(
            "lifetimes:\n  lesson: 15\n  state: 7\n", encoding="utf-8"
        )

    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "Ends soon"]), Call(["remember", "--kind", "state", "--claim", "A state"])],
        setup,
    )
    assert [code for code, _, _ in outcomes] == [0, 0]
    text = (tmp_path / "m" / "home" / "proj" / ".memory" / "ends-soon.md").read_text("utf-8")
    assert "valid_until: '2026-12-21'" in text


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "other-project": '{\n  "proj": {\n    "path": "/elsewhere/proj",\n    "seen": "2026-12-01"\n  }\n}\n',
    "empty": "{}\n",
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_written_byte_for_byte(registry, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.unlink(missing_ok=True)
        if REGISTRIES[registry] is not None:
            path.write_text(
                REGISTRIES[registry].replace("PROJECT", str(work / "home" / "proj")),
                encoding="utf-8",
            )

    compare(lone, machine, tmp_path, [Call([*LESSON, "x y"])], setup)
    assert (tmp_path / "m" / "home" / "data" / "projects.json").is_file()


def test_the_usage_line_is_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call([*LESSON, "x y", "--owner-approved"], env={"MEM_USAGE_LOG": ""})],
    )
    log = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "remember"' in log and '"owner_approved": true' in log


def test_a_project_the_registry_links_hands_the_call_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        registry = work / "home" / "data" / "projects.json"
        registry.parent.mkdir(parents=True, exist_ok=True)
        project = work / "home" / "proj"
        registry.write_text(
            f'{{"proj": {{"path": "{project}", "link": "proj", "seen": "2026-12-01"}}}}\n',
            encoding="utf-8",
        )

    deferred((lone, beside), machine, tmp_path, [Call([*LESSON, "In the store"])], setup)


REFUSED = {
    "empty-claim": ["remember", "--kind", "lesson", "--claim", "  \t "],
    "bad-topic": [*LESSON, "x", "--topic", "Two Words Here"],
    "other-topic": [*LESSON, "x", "--topic", "other"],
    "finding-without-source": ["remember", "--kind", "finding", "--claim", "A finding"],
    "document-without-source": ["remember", "--kind", "document", "--claim", "A document"],
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(REFUSED[case])])
    assert code == 2 and not out and err.startswith("mem: ")


DEFERRED = {
    "global": ([*LESSON, "x y", "--global"], {}, "project"),
    "source": ([*LESSON, "x y", "--source", "session s1"], {}, "project"),
    "finding-with-source": (
        ["remember", "--kind", "finding", "--claim", "f", "--source", "https://a.b/c"],
        {},
        "project",
    ),
    "origin": ([*LESSON, "x y", "--origin", "web"], {}, "project"),
    "outcome": ([*LESSON, "x y", "--source", "session s1", "--outcome", "worked"], {}, "project"),
    "seen-on": (
        [*LESSON, "x y", "--source", "session s1", "--seen-on", "2026-12-01"],
        {},
        "project",
    ),
    "short": ([*LESSON, "x y", "--short", "A short"], {}, "project"),
    "user-read": ([*LESSON, "x y", "--short", "A short", "--user-read"], {}, "project"),
    "until": ([*LESSON, "x y", "--until", "2027-01-01"], {}, "project"),
    "valid-until": ([*LESSON, "x y", "--valid-until", "2027-01-01"], {}, "project"),
    "for": ([*LESSON, "x y", "--for", "3d"], {}, "project"),
    "body-stdin": ([*LESSON, "x y", "--body-file", "-"], {}, "project"),
    "body-missing": ([*LESSON, "x y", "--body-file", "nowhere.md"], {}, "project"),
    "secret": ([*LESSON, "password = hunter2hunter2"], {}, "project"),
    "secret-url": ([*LESSON, "see https://user:pw@host/x"], {}, "project"),
    "unicode-table": ([*LESSON, "Armenian աբգ letters"], {}, "project"),
    "bad-kind": (["remember", "--kind", "nope", "--claim", "x"], {}, "project"),
    "missing-claim": (["remember", "--kind", "lesson"], {}, "project"),
    "abbreviation": (["remember", "--kind", "lesson", "--cl", "x y"], {}, "project"),
    "equals-form": (["remember", "--kind=lesson", "--claim", "x y"], {}, "project"),
    "dash-value": ([*LESSON, "-5 degrees"], {}, "project"),
    "repeated": ([*LESSON, "x y", "--context", "a", "--context", "b"], {}, "project"),
    "bad-weight": ([*LESSON, "x y", "--weight", "heavy"], {}, "project"),
    "help": (["remember", "--help"], {}, "project"),
    "sandbox": ([*LESSON, "x y"], {"MEM_SANDBOX": "1"}, "project"),
    "protocol": ([*LESSON, "x y"], {"MEM_REQUIRE_PROTOCOL": "1"}, "project"),
    "bad-clock": ([*LESSON, "x y"], {"MEM_TODAY": "soon"}, "project"),
    "no-repository": ([*LESSON, "x y"], {}, "elsewhere"),
    "abbreviated-command": (["rem", "--kind", "lesson", "--claim", "x y"], {}, "project"),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env, where = DEFERRED[case]
    deferred((lone, beside), machine, tmp_path, [Call(args, env=env, where=where)])


def test_a_link_remotes_file_hands_the_call_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory"
        path.mkdir(parents=True)
        (path / "link-remotes").write_text("github.com/nobody/*\n", encoding="utf-8")

    deferred((lone, beside), machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_a_memory_with_characters_the_tables_may_disagree_on_hands_the_call_to_python(
    lone, beside, machine, tmp_path
):
    def setup(work: Path) -> None:
        seeded("resume-x")(work)
        (work / "home" / "proj" / ".memory" / "armenian.md").write_text(
            record("աբգ same"), encoding="utf-8"
        )

    deferred((lone, beside), machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_a_settings_problem_hands_the_call_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        folder = work / "home" / "proj" / ".memory"
        folder.mkdir()
        (folder / "mem-project.yaml").write_text("lifetimes:\n  lesson: 0\n", encoding="utf-8")

    deferred((lone, beside), machine, tmp_path, [Call([*LESSON, "x y"])], setup)


def test_a_project_inside_a_read_only_store_hands_the_call_to_python(
    lone, beside, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()
        (work / "home" / "store" / "proj").mkdir()

    project = {"MEM_PROJECT": str(machine.root / "home" / "store" / "proj")}
    err = deferred((lone, beside), machine, tmp_path, [Call([*LESSON, "x y"], env=project)], setup)
    assert "mem-py" in err


def test_the_write_lock_held_by_another_process_gives_the_busy_answer(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})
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
            [*lone, *LESSON, "x y"],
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
    assert done.returncode == 6 and done.stderr.startswith(
        "mem: another mem command is writing memories"
    )
    assert not (work / "home" / "proj" / ".memory").exists()


def test_python_and_rust_writers_on_one_store_lose_no_memory(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})
    rounds = 8

    def loop(command_and_name: tuple[list[str], str]) -> list[int]:
        command, name = command_and_name
        return [
            subprocess.run(
                [*command, *LESSON, f"{name} writer claim number {n}"],
                capture_output=True,
                text=True,
                env=env,
                cwd=work / "home" / "proj",
                check=False,
                timeout=120,
            ).returncode
            for n in range(rounds)
        ]

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        both = list(pool.map(loop, [([str(LAUNCHER)], "python"), (lone, "rust")]))
    assert both == [[0] * rounds, [0] * rounds]
    files = sorted((work / "home" / "proj" / ".memory").glob("*.md"))
    assert len(files) == 2 * rounds
    claims = {f.read_text("utf-8").split("claim: ")[1].splitlines()[0] for f in files}
    assert len(claims) == 2 * rounds


def test_the_same_claim_raced_by_both_implementations_is_written_once_each_with_force(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    env = environment(machine, work, {})

    def once(command: list[str]) -> int:
        return subprocess.run(
            [*command, *LESSON, "Raced", "--force"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=120,
        ).returncode

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        codes = list(pool.map(once, [[str(LAUNCHER)], lone]))
    assert codes == [0, 0]
    assert sorted(p.name for p in (work / "home" / "proj" / ".memory").glob("*.md")) == [
        "raced-2.md",
        "raced.md",
    ]


def test_the_byte_rate_of_the_written_records_is_reported(capsys):
    with capsys.disabled():
        print(f"\nrecords written by both implementations: {BYTE_RATE}")
