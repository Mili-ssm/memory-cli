"""Differential test of the native `mem session-index` against the Python launcher (Task 10d4a of the Rust port plan).

Each case runs the Rust binary and `mem-py` itself on one deterministic machine (`memory_search_store`, its notes, the
rules stores of 10d1 and the due-count stores of 10d2), each with a data folder of its own, and compares exit code,
stdout, stderr and the bytes of the project registry before and after. Both rewrite that registry at a start (the
binary after it has gathered every line); Python warms every data folder first (it writes the day's due-note count and
refreshes the project's `seen` date), so a case that wants no write starts from a warmed registry. A miss of the
due-note count cache is written by both sides: the cases of it compare the file's bytes and mode too.

A binary with no `mem-py` beside it (`lone_commands`) runs every case that must be native: a deferral there fails. The
cases the binary hands over (a due-count cache Python rewrites with floats, a parse error) run against the binary with
`mem-py` beside it, which prints Python's text, and against the lone one, which must refuse.
Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.digest import lessons as digest_lessons
from parity import matching_store, memory_search_store, rules_store, search_store
from parity.usage_parity import assert_same_outcome
from parity.usage_parity import handed_over as lone_handed_over
from parity.write_cli_world import place_launcher

if TYPE_CHECKING:
    from collections.abc import Callable

    from parity.memory_search_store import Machine

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
NOW = 1_800_000_000.0  # 2027-01-15 08:00 UTC
DAY = 86_400
TODAY = matching_store.TODAY
REMOTE = "github.com/acme/demo"
Result = tuple[int, str, str, bytes | None, bytes | None]


@pytest.fixture(scope="module")
def lone_commands(mem_binary, tmp_path_factory):
    """The binary with no `mem-py` beside it: a call it defers fails, so a passing case ran natively."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    return {"python": [str(LAUNCHER)], "rust": [str(bin_dir / "mem")]}


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    return {"python": [str(LAUNCHER)], "rust": [str(bin_dir / "mem")]}


def build(root: Path, *tweaks: Callable[[Machine], None], extra_notes: bool = True) -> Machine:
    """A machine without unreadable files, its notes, then each tweak."""
    machine = memory_search_store.build(root, user_settings=True, broken=False)
    search_store.build(machine.store, extra=30)
    if extra_notes:
        matching_store.build_notes(machine.store)
    for tweak in tweaks:
        tweak(machine)
    return machine


@pytest.fixture(scope="module")
def shared(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("session-index"))


def data_of(machine: Machine) -> Path:
    return machine.home / "state" / "agent-memory"


def environment(machine: Machine, extra: dict[str, str | None] | None) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= machine.env | {
        "MEM_TODAY": TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": str(NOW),
        "MEM_USAGE_LOG": "0",
        "TZ": "UTC",
        "PYTHONUTF8": "1",  # Python on Windows crashes printing non-cp1252 text to a pipe
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
    }
    for name, value in (extra or {}).items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def run(command: list[str], args: list[str], env: dict[str, str], cwd: Path, **kw: Any):
    return subprocess.run(
        [*command, "session-index", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=env,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        check=False,
        timeout=180,
        **kw,
    )


def registry_bytes(data: Path) -> bytes | None:
    path = data / "projects.json"
    return path.read_bytes() if path.is_file() else None


def side(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    command: list[str],
    machine: Machine,
    where: Path,
    args: list[str],
    *,
    warm: bool = True,
    cwd: Path | None = None,
    env: dict[str, str | None] | None = None,
    mutate: Callable[[Path], None] | None = None,
) -> Result:
    """One side of a case: a data folder of its own (the machine's), warmed by Python, changed, then the run."""
    data = where
    shutil.copytree(data_of(machine), data)
    base = environment(machine, {"MEM_DATA": str(data)} | (env or {}))
    if warm:
        warmed = run([str(LAUNCHER)], [], base, cwd or machine.project)
        assert warmed.returncode == 0, warmed.stderr
    if mutate:
        mutate(data)
    before = registry_bytes(data)
    done = run(command, args, base, cwd or machine.project)
    return done.returncode, done.stdout, done.stderr, before, registry_bytes(data)


def compare(
    commands, machine: Machine, tmp_path: Path, args: list[str] | None = None, **where: Any
) -> Result:
    results = {
        name: side(command, machine, tmp_path / name, args or [], **where)
        for name, command in commands.items()
    }
    assert_same_outcome(["session-index", *(args or [])], results["rust"], results["python"])
    return results["python"]


def native(lone_commands, machine, tmp_path, args=None, **where) -> str:
    """The text both sides print, the binary having had no `mem-py` to hand the call to; nothing was rewritten."""
    code, out, err, before, after = compare(lone_commands, machine, tmp_path, args, **where)
    assert (code, err) == (0, "")
    assert before == after
    assert out.startswith("memory: the mem command searches notes and memories")
    return out


def handed_over(commands, lone_commands, machine, tmp_path, args=None, **where) -> Result:
    """The binary with `mem-py` prints Python's text; with none beside it, it refuses and names the launcher."""
    expected = compare(commands, machine, tmp_path / "with", args, **where)
    lone = side(lone_commands["rust"], machine, tmp_path / "lone", args or [], **where)
    assert lone_handed_over(["session-index", *(args or [])], lone[0], lone[2])
    return expected


# --- the matrix of the plain call --------------------------------------------------------------------------------

LISTS = [
    [],
    ["--list", "0"],
    ["--list", "3"],
    ["--list=2"],
    ["--list", "50"],
    ["--list", "-1"],
    ["--list=-7"],
    ["--list", "+4"],
    ["--list", "1", "--list", "2"],
    ["--list", "00005"],
    ["--list", "9223372036854775807"],
]


@pytest.mark.parametrize("args", LISTS, ids=[" ".join(a) or "plain" for a in LISTS])
def test_a_plain_session_start_is_native(args, lone_commands, shared, tmp_path):
    out = native(lone_commands, shared, tmp_path, args)
    rows = [line for line in out.splitlines() if line.startswith("  m:")]
    nothing = args in ([], ["--list", "0"], ["--list", "-1"], ["--list=-7"])
    assert (rows == []) == nothing


def test_the_text_holds_what_the_matrix_is_meant_to_cover(commands, shared, tmp_path):
    _, out, _, _, _ = compare(commands, shared, tmp_path, ["--list", "3"])
    for part in (
        "Store: ",
        "Global memories: ",
        "This project: ",
        "Curation due: ",
        "memory:memory-status-checker",
        "Parent projects: ",
        "Child projects: ",
        "Re-read due: ",
        "  m:s-new [state, ",
        "… and ",
    ):
        assert part in out, part


def test_the_list_is_cut_to_the_limit_and_listed_in_order(lone_commands, shared, tmp_path):
    out = native(lone_commands, shared, tmp_path, ["--list", "50"])
    rows = [line for line in out.splitlines() if line.startswith("  m:")]
    assert 2 <= len(rows) < 50
    assert rows[0].startswith("  m:s-new [state")  # the current situation first
    assert "… and " in out.splitlines()[-1]


def test_root_flag_and_a_store_that_is_not_there(lone_commands, shared, tmp_path):
    native(lone_commands, shared, tmp_path / "root", ["--list", "2"], env={"MEM_STORE": None})
    given = ["--list", "2"]
    for name, root in (("given", str(shared.store)), ("missing", str(shared.home / "no-store"))):
        results = {
            n: side(c, shared, tmp_path / name / n, [*given], env={"MEM_STORE": root})
            for n, c in lone_commands.items()
        }
        assert results["rust"] == results["python"]


# --- what a store and a project hold -----------------------------------------------------------------------------


def drop_states(machine: Machine) -> None:
    for path in (machine.project / ".memory").glob("s-*.md"):
        path.unlink()


def long_claims(machine: Machine) -> None:
    folder = machine.project / ".memory"
    for n in range(12):
        matching_store.write_memory(
            folder,
            f"zz-long-{n:02}",
            {
                "claim": (f"Wide   claim {n} \t with  spacing and a very long tail " * 4)
                + "ünï ñandú 日本語 end",
                "observed": 3 + n % 3,
                "created": matching_store.day(-n) if n % 2 else None,
            },
        )
        matching_store.write_memory(folder, f"zz-multi-{n:02}", {"claim": f"Two\nlines {n}\r\ncut"})


def notes_of_every_kind(machine: Machine) -> None:
    store = machine.store
    wide = "x" * 17000
    files = {
        "knowledge/zz/n-plain.md": "---\nclaim: Plain\n---\nBody\n",
        "knowledge/zz/n-superseded.md": "---\nclaim: Old\nsuperseded_by: n-plain\n---\nBody\n",
        "knowledge/zz/n-bom.md": "﻿---\nclaim: Old\nsuperseded_by: n-plain\n---\nBody\n",
        "knowledge/zz/n-crlf.md": "---\r\nclaim: Old\r\nsuperseded_by: n-plain\r\n---\r\nBody\r\n",
        "knowledge/zz/n-cr-only.md": "---\rclaim: Old\rsuperseded_by: n-plain\r---\rBody\r",
        "knowledge/zz/n-body-only.md": "---\nclaim: Plain\n---\nsuperseded_by: n-plain\n",
        "knowledge/zz/n-nested.md": "---\nclaim: Plain\nmeta:\n  superseded_by: x\n---\nBody\n",
        "knowledge/zz/n-late.md": f"---\nclaim: {wide}\nsuperseded_by: n-plain\n---\nBody\n",
        "knowledge/zz/n-no-fence.md": "claim: Plain\nsuperseded_by: n-plain\n",
        "knowledge/zz/n-unclosed.md": "---\nclaim: Plain\nsuperseded_by: n-plain\n",
        "knowledge/zz/README.md": "---\nclaim: Index\nsuperseded_by: x\n---\n",
        "knowledge/zz/.hidden.md": "---\nclaim: Hidden\n---\n",
        "knowledge/zz/n-invalid.md": b"---\nclaim: \xff\xfe\nsuperseded_by: n-plain\n---\n",
        "literature/zz/l-sup.md": "---\nclaim: Old\nsuperseded_by: l-new\n---\n",
        "research/zz-topic/README.md": "---\nclaim: Research\n---\nBody\n",
        "research/zz-old/README.md": "---\nclaim: Research\nsuperseded_by: zz-topic\n---\n",
        "research/zz-none/notes.md": "---\nclaim: Not a README\n---\n",
        "knowledge/loose.md": "---\nclaim: Not under a folder\n---\n",
    }
    for rel, content in files.items():
        path = store / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content if isinstance(content, bytes) else content.encode("utf-8"))
    (store / "knowledge" / "zz" / "a-folder.md").mkdir()


@pytest.mark.parametrize(
    "tweak", [drop_states, long_claims, notes_of_every_kind], ids=lambda t: t.__name__
)
@pytest.mark.parametrize("args", [[], ["--list", "5"], ["--list", "50"]], ids=" ".join)
def test_what_a_project_and_a_store_hold(tweak, args, lone_commands, tmp_path):
    machine = build(tmp_path / "machine", tweak)
    out = native(lone_commands, machine, tmp_path / "run", args)
    if tweak is drop_states:
        assert "memory-status-checker" not in out
    if tweak is long_claims and args == ["--list", "5"]:
        assert "…" in out or "m:zz-" in out


def test_the_count_of_notes_follows_python(lone_commands, tmp_path):
    plain = build(tmp_path / "a")
    counted = build(tmp_path / "b", notes_of_every_kind)
    first = native(lone_commands, plain, tmp_path / "ra")
    second = native(lone_commands, counted, tmp_path / "rb")

    def notes(text: str) -> int:
        word = next(w for w in text.split("Store: ")[1].split())
        return int(word)

    assert notes(second) > notes(first)


def only_rows_of(sizes: list[int]) -> Callable[[Machine], None]:
    """The project's memories replaced by one per size, each claim of that many characters (no two alike)."""

    def apply(machine: Machine) -> None:
        folder = machine.project / ".memory"
        for path in folder.glob("*.md"):
            path.unlink()
        for n, size in enumerate(sizes):
            word = f"w{n:02}k{n * 7919 % 1000:03}x"  # distinct tokens: no pair of claims is a near-copy
            claim = " ".join([word] * 40)[:size]
            matching_store.write_memory(
                folder, f"r{n:02}", {"claim": claim, "created": matching_store.day(-n - 1)}
            )

    return apply


ROW_OVERHEAD = len("  m:r00 [lesson, 2026-12-04] ")


def sizes_for(target: int, tmp_path: Path) -> list[int]:
    """Claim sizes whose rows bring the counted text to `target` characters, the lines before them measured in Python."""
    rows = 12
    room = 0
    for attempt in range(4):
        probe = build(tmp_path / f"probe{attempt}", only_rows_of([40] * rows))
        text = side([str(LAUNCHER)], probe, tmp_path / f"probe-run{attempt}", ["--list", "0"])[1]
        room = target - (len(text) - 1)
        needed = -(-room // (ROW_OVERHEAD + 101))  # the fewest rows that can hold `room` characters
        if needed == rows:
            break
        rows = needed
    total = room - rows * (1 + ROW_OVERHEAD)
    sizes = [total // rows + (1 if n < total % rows else 0) for n in range(rows)]
    assert min(sizes) >= 1 and max(sizes) <= 100, (rows, sizes)
    return sizes


@pytest.mark.parametrize("target", [1499, 1500, 1501, 1502])
def test_the_text_is_cut_at_exactly_fifteen_hundred_characters(target, lone_commands, tmp_path):
    """Rows are dropped while the text without the rules block is over 1,500 characters, not at 1,500."""
    machine = build(tmp_path / "machine", only_rows_of(sizes_for(target, tmp_path)))
    out = native(lone_commands, machine, tmp_path / "run", ["--list", "50"])
    text = out.removesuffix("\n")
    if target <= 1500:
        assert len(text) == target
        assert "… and " not in text
    else:
        assert (
            "… and 1 more" in text
        )  # the last row went: one row fewer, and the line that counts it


def global_lessons(machine: Machine) -> None:
    folder = machine.store / "memories"
    rules_store.layouts_store(machine.project / ".memory", folder)


def big_rules(machine: Machine) -> None:
    rules_store.big_store(machine.project / ".memory", machine.store / "memories")


def many_pairs(machine: Machine) -> None:
    matching_store.build(machine.store / "memories", extra=700)


RULES_CASES = {"lessons": global_lessons, "big": big_rules}


@pytest.mark.parametrize("layout", [None, "flat", "grouped", "digest"], ids=str)
@pytest.mark.parametrize("name", RULES_CASES)
def test_rules_and_their_layouts(name, layout, lone_commands, tmp_path):
    machine = build(tmp_path / "machine", RULES_CASES[name])
    env: dict[str, str | None] = {"MEM_RULES_LAYOUT": layout} if layout else {}

    def digest(data: Path) -> None:
        rules_store.write_digest(data, machine.store / "memories", "fresh")

    out = native(lone_commands, machine, tmp_path / "run", ["--list", "3"], env=env, mutate=digest)
    assert "memory: lessons learned in earlier sessions" in out
    if name == "lessons":
        assert "Triage: 1 general lesson awaits triage (mem curate --global)." in out
        assert "Got worse: 3 loaded lessons need a decision (mem curate)." in out
    if layout == "digest" and name == "lessons":
        assert "Heading about" in out


def test_rules_off_prints_no_lessons(lone_commands, tmp_path):
    machine = build(tmp_path / "machine", global_lessons)
    out = native(lone_commands, machine, tmp_path / "run", env={"MEM_LOADED_RULES": "off"})
    assert "lessons learned" not in out
    assert "Got worse" not in out
    assert "Triage: " in out


def test_a_digest_python_reads_and_rust_does_not_is_left_to_python(
    commands, lone_commands, tmp_path
):
    machine = build(tmp_path / "machine", global_lessons)

    def digest(data: Path) -> None:
        (data / digest_lessons.FILE).write_text('{"topics": {}, "x": NaN}', encoding="utf-8")

    handed_over(
        commands,
        lone_commands,
        machine,
        tmp_path / "run",
        env={"MEM_RULES_LAYOUT": "digest"},
        mutate=digest,
    )


def test_a_curation_count_that_ran_out_of_budget_has_a_plus(lone_commands, tmp_path):
    machine = build(tmp_path / "machine", many_pairs)
    out = native(lone_commands, machine, tmp_path / "run")
    line = next(line for line in out.splitlines() if "Curation due: " in line)
    assert "+ items" in line


def test_the_curation_count_follows_the_last_pass(lone_commands, tmp_path):
    machine = build(tmp_path / "machine")

    def passes(data: Path) -> None:
        folder = str((machine.project / ".memory").resolve())
        (data / "curated.json").write_text(
            json.dumps({folder: matching_store.day(-1), "elsewhere": "x"}), encoding="utf-8"
        )

    out = native(lone_commands, machine, tmp_path / "run", mutate=passes)
    assert "Curation due: " in out


# --- the notices ------------------------------------------------------------------------------------------------


def corroborate_failed(data: Path) -> None:
    folder = data / "corroborate"
    folder.mkdir(parents=True, exist_ok=True)
    failure = {"reason": "boom  with\nspace", "log": "/x/y.log", "at": NOW - 3 * DAY}
    (folder / "status.json").write_text(json.dumps({"failure": failure}), encoding="utf-8")


def held_back_commits(machine: Machine) -> None:
    subprocess.run(
        [*memory_search_store.GIT, "-C", str(machine.store), "init", "-q"],
        check=True,
        capture_output=True,
    )
    git = machine.store / ".git"
    (git / "mem-held-back").write_text("a.md\nb.md\n", encoding="utf-8")
    (git / "mem-commit-failed").write_text("no  space\nleft", encoding="utf-8")


def test_the_notices_come_before_the_store_lines(lone_commands, tmp_path):
    machine = build(tmp_path / "machine", held_back_commits)
    out = native(lone_commands, machine, tmp_path / "run", mutate=corroborate_failed)
    lines = out.splitlines()
    failed = next(i for i, line in enumerate(lines) if "corroboration pass failed" in line)
    held = next(i for i, line in enumerate(lines) if "held back from the last commit" in line)
    assert failed < lines.index(next(line for line in lines if line.startswith("Parent")))
    assert lines.index(next(line for line in lines if line.startswith("Child"))) < held


def test_a_session_outside_any_project(lone_commands, shared, tmp_path):
    plain = shared.home / "plain"
    plain.mkdir(exist_ok=True)
    out = native(lone_commands, shared, tmp_path, ["--list", "5"], cwd=plain)
    assert "This project" not in out
    assert "  m:" not in out


def test_a_project_named_in_the_environment(lone_commands, shared, tmp_path):
    plain = shared.home / "plain"
    plain.mkdir(exist_ok=True)
    kid = shared.children / "kid-a"
    out = native(
        lone_commands, shared, tmp_path, ["--list", "5"], cwd=plain, env={"MEM_PROJECT": str(kid)}
    )
    assert "This project: " in out


def test_global_memories_named_in_the_environment(lone_commands, shared, tmp_path):
    elsewhere = shared.home / "other-global"
    matching_store.build(elsewhere, extra=3)
    out = native(lone_commands, shared, tmp_path, env={"MEM_MEMORIES": str(elsewhere)})
    assert "Global memories: " in out


# --- the registry -----------------------------------------------------------------------------------------------


def project_name(registry: dict[str, Any], machine: Machine) -> str:
    here = str(machine.project.resolve())
    return next(name for name, entry in registry.items() if entry["path"] == here)


def rewrite(
    change: Callable[[dict[str, Any], str], dict[str, Any] | str | bytes], machine: Machine
):
    """A mutation of the registry that Python warmed: `change(registry, name of the project)` gives the new content."""

    def apply(data: Path) -> None:
        registry = json.loads((data / "projects.json").read_text(encoding="utf-8"))
        content = change(registry, project_name(registry, machine))
        path = data / "projects.json"
        if isinstance(content, bytes):
            path.write_bytes(content)
        elif isinstance(content, str):
            path.write_text(content, encoding="utf-8")
        else:
            path.write_text(
                json.dumps(content, indent=2, ensure_ascii=False) + "\n",
                encoding="utf-8",
                newline="\n",
            )

    return apply


def test_the_registry_python_leaves_as_it_is_is_not_written(lone_commands, shared, tmp_path):
    results = compare(lone_commands, shared, tmp_path, ["--list", "2"])
    assert results[4] is not None
    registry = json.loads(results[4])
    assert registry[project_name(registry, shared)]["seen"] == TODAY.isoformat()
    assert results[3] == results[4]
    assert results[4].decode("utf-8").startswith('{\n  "')


def test_a_new_project_is_registered_natively(lone_commands, shared, tmp_path):
    def forget(registry: dict[str, Any], name: str) -> dict[str, Any]:
        return {k: v for k, v in registry.items() if k != name}

    code, out, _, before, after = compare(
        lone_commands, shared, tmp_path, ["--list", "2"], mutate=rewrite(forget, shared)
    )
    assert code == 0 and "memory: the mem command" in out
    assert before != after  # both sides wrote the entry, the same bytes (`compare` checks)


def test_an_older_seen_date_is_refreshed_natively(lone_commands, shared, tmp_path):
    def older(registry: dict[str, Any], name: str) -> dict[str, Any]:
        registry[name]["seen"] = "2026-12-01"
        return registry

    _, _, _, before, after = compare(lone_commands, shared, tmp_path, mutate=rewrite(older, shared))
    assert before is not None
    assert b"2026-12-01" in before
    assert after is not None
    assert after != before
    assert TODAY.isoformat().encode() in after


def test_a_registry_that_is_not_in_the_form_python_writes_is_rewritten_natively(
    lone_commands, shared, tmp_path
):
    def compact(registry: dict[str, Any], name: str) -> str:
        return json.dumps(registry)

    _, _, _, before, after = compare(
        lone_commands, shared, tmp_path, mutate=rewrite(compact, shared)
    )
    assert after != before
    assert after is not None
    assert after.startswith(b'{\n  "')


def test_a_missing_registry_is_created_natively(lone_commands, shared, tmp_path):
    def remove(data: Path) -> None:
        (data / "projects.json").unlink()

    _, _, _, before, after = compare(lone_commands, shared, tmp_path, mutate=remove)
    assert before is None
    assert after is not None


@pytest.mark.parametrize(
    "broken",
    [
        b"{not json",
        b"",
        b"[]",
        b'{"a": 1}',
        b'{"a": {"path": 3}}',
        b'{"a": {}}',
        b"\xff\xfe\x00",
        b"\xef\xbb\xbf{}",
    ],
    ids=["syntax", "empty", "list", "not-mapping", "path-not-text", "no-path", "not-utf8", "bom"],
)
def test_a_registry_python_cannot_read_is_not_rewritten_by_either(
    broken, lone_commands, shared, tmp_path
):
    """Python passes over a registry no live link needs, and so does the binary, natively: same text, file untouched."""
    code, _, _, before, after = compare(
        lone_commands, shared, tmp_path, mutate=rewrite(lambda *_: broken, shared)
    )
    assert before == after == broken
    assert code == 0


def test_a_registry_with_an_integer_past_128_bits_is_read_natively(lone_commands, shared, tmp_path):
    def huge(registry: dict[str, Any], name: str) -> str:
        registry[name]["weird"] = (
            10**42
        )  # past 128 bits: the wide registry reader keeps it as digits
        return json.dumps(registry, indent=2) + "\n"

    native(lone_commands, shared, tmp_path, mutate=rewrite(huge, shared))


@pytest.mark.parametrize(
    "extra",
    [
        {"link": "elsewhere"},
        {"link": None},
        {"note": "kept", "n": 3, "ok": True},
        {"nested": {"a": 1}},
        {"ratio": 1.5},
        {"weird": float("nan"), "far": float("inf"), "zero": -0.0},
    ],
    ids=["link", "null-link", "scalars", "nested", "float", "nan-inf-negative-zero"],
)
def test_extra_keys_stay_and_the_ones_python_writes_back_are_native(
    extra, commands, lone_commands, shared, tmp_path
):
    def decorate(registry: dict[str, Any], name: str) -> dict[str, Any]:
        registry[name] = {**registry[name], **extra}
        return registry

    mutate = rewrite(decorate, shared)
    if "link" in extra and extra["link"] == "elsewhere":
        # a flag for a link the store lacks: Python cannot reach the folder, the project is left out of the text
        handed_over(commands, lone_commands, shared, tmp_path, mutate=mutate)
    else:
        results = compare(lone_commands, shared, tmp_path, mutate=mutate)
        assert results[3] == results[4]


def test_a_project_linked_to_a_store_folder(lone_commands, tmp_path):
    def linked(machine: Machine) -> None:
        memory_search_store.link_folder(machine.store, "demo", [REMOTE])
        memory_search_store.set_remote(machine.project, f"https://{REMOTE}.git")
        memory_search_store.flag(machine, machine.project, "demo")

    machine = build(tmp_path / "machine", linked)
    out = native(lone_commands, machine, tmp_path / "run", ["--list", "3"])
    registry = json.loads(registry_bytes(data_of(machine)) or b"{}")
    assert registry[project_name(registry, machine)]["link"] == "demo"
    assert "This project: " in out


def test_a_non_ascii_project_whose_name_has_a_suffix(lone_commands, tmp_path):
    machine = build(tmp_path / "machine")
    # `"` exercises the registry's JSON escapes; Windows forbids it in a file name, where `\` in the path does that.
    project = machine.home / ('ünï-日本 "q"' if os.name != "nt" else "ünï-日本 'q'") / "pröjeçt"
    folder = project / ".memory"
    matching_store.build(folder, extra=4)
    other = machine.home / "elsewhere" / project.name
    other.mkdir(parents=True)
    registry = json.loads((data_of(machine) / "projects.json").read_text(encoding="utf-8"))
    registry[project.name] = {"path": str(other.resolve()), "seen": "2026-12-01", "link": None}
    (data_of(machine) / "projects.json").write_text(json.dumps(registry), encoding="utf-8")
    out = native(
        lone_commands,
        machine,
        tmp_path / "run",
        ["--list", "3"],
        cwd=project,
        env={"MEM_PROJECT": str(project)},
    )
    assert "This project: " in out
    written = json.loads((tmp_path / "run" / "rust" / "projects.json").read_text(encoding="utf-8"))
    assert f"{project.name}-2" in written


# --- what is left to Python ---------------------------------------------------------------------------------------

DEFERRED = {
    "text-limit": ["--list", "many"],
    "underscore-limit": ["--list", "1_0"],
    "spaced-limit": ["--list", " 3"],
    "unicode-digits": ["--list", "٣"],
    "huge-limit": ["--list", "99999999999999999999"],
    "missing-value": ["--list"],
    "stray-word": ["extra"],
    "dashes": ["--"],
    "unknown": ["--bogus"],
    "help-and-list": ["--help", "--list", "2"],
}


@pytest.mark.parametrize("args", [["--li", "3"], ["--l", "3"]], ids=["abbreviation", "one-letter"])
def test_an_abbreviated_list_option_is_answered_natively(args, lone_commands, shared, tmp_path):
    native(lone_commands, shared, tmp_path, args)


@pytest.mark.parametrize("name", DEFERRED)
def test_a_call_the_binary_does_not_answer_goes_to_python(
    name, commands, lone_commands, shared, tmp_path
):
    # `handed_over` proves the lone binary refuses (non-zero, names mem-py) and the full one equals Python
    code, out, err, _, _ = handed_over(
        commands,
        lone_commands,
        shared,
        tmp_path,
        DEFERRED[name],
    )
    if code == 0:
        assert out
        assert not err
    else:
        assert code == 2
        assert err


def test_a_served_protocol_pin_is_native(lone_commands, shared, tmp_path):
    """Revision 2 is served by the binary itself; a cold start (no registry, no due-count cache) writes both."""
    env = {"MEM_REQUIRE_PROTOCOL": "2"}
    code, out, err, _, after = compare(
        lone_commands, shared, tmp_path, ["--list", "2"], env=env, warm=False
    )
    assert (code, err) == (0, "")
    assert out.startswith("memory: ")
    assert after is not None


@pytest.mark.parametrize("args", [[], ["--list", "3"]], ids=["plain", "list"])
def test_a_sandboxed_start_is_native_and_writes_no_registry(args, lone_commands, shared, tmp_path):
    """Python writes no registry in a sandbox: a registry that lists the project, with an older `seen` date that a
    start outside a sandbox would refresh, keeps its bytes (the same on both sides, `compare` checks)."""
    listed = {
        "demo": {"path": str(shared.project.resolve()), "seen": "2026-12-01", "link": None},
    }

    def list_the_project(data: Path) -> None:
        content = json.dumps(listed, indent=2, ensure_ascii=False) + "\n"
        (data / "projects.json").write_text(content, encoding="utf-8", newline="\n")

    code, _, _, before, after = compare(
        lone_commands, shared, tmp_path, args, env={"MEM_SANDBOX": "1"}, mutate=list_the_project
    )
    assert code == 0
    assert before is not None
    assert after == before


MEM_NAMES = ("mem.exe", "mem.cmd", "mem.bat", "mem.com") if os.name == "nt" else ("mem",)


def path_without_mem() -> str:
    """The test's PATH minus every folder that holds a `mem` (the binary under test is itself named `mem`, and the
    machine may have the real one installed): the Codex cases decide for themselves whether a `mem` resolves.
    Dropping a folder loses nothing the runs need: both sides start by absolute path (`mem-py` is a launcher that
    names its interpreter), and `git` is not looked up for these cases."""
    return os.pathsep.join(
        entry
        for entry in os.environ.get("PATH", "").split(os.pathsep)
        if not (entry and any((Path(entry) / name).exists() for name in MEM_NAMES))
    )


@pytest.fixture(scope="module")
def codex_path_with_mem(tmp_path_factory) -> str:
    """The PATH without a `mem`, plus a folder with one executable `mem` (a stand-in: it is never run). Windows
    takes a program by its suffix (`mem.exe`), POSIX by its execute bit."""
    folder = tmp_path_factory.mktemp("path-mem")
    stand_in = folder / ("mem.exe" if os.name == "nt" else "mem")
    stand_in.write_text("#!/bin/sh\nexit 0\n")
    stand_in.chmod(0o755)
    return os.pathsep.join([str(folder), path_without_mem()])


CODEX_CASES = {
    "plain": (lambda m: None, ["--list", "2"]),
    "no-state": (drop_states, ["--list", "2"]),
    "rules": (global_lessons, ["--list", "3"]),
    "big-rules": (big_rules, ["--list", "3"]),
}


@pytest.mark.parametrize("name", CODEX_CASES)
def test_the_codex_text_is_native_when_a_mem_resolves(
    name, lone_commands, codex_path_with_mem, tmp_path
):
    tweak, args = CODEX_CASES[name]
    machine = build(tmp_path / "machine", tweak)
    env: dict[str, str | None] = {"MEM_HOST": "codex", "PATH": codex_path_with_mem}
    out = native(lone_commands, machine, tmp_path / "run", args, env=env)
    assert "preferences and personal matters" not in out
    assert "mem remember too." in out
    assert "auto memory" not in out
    if name == "no-state":
        assert "mem memories --kind state" not in out
    else:
        assert "mem memories --kind state" in out
        assert "memory-status-checker" not in out
    if name in {"plain", "rules"}:
        assert "memory-curation skill" in out
        assert "memory:memory-curator" not in out
    assert "not installed as a command" not in out


@pytest.mark.parametrize("host", ["Codex", " codex", ""], ids=["upper", "space", "empty"])
def test_a_host_that_is_not_exactly_codex_is_the_plain_text(
    host, lone_commands, codex_path_with_mem, tmp_path
):
    env: dict[str, str | None] = {"MEM_HOST": host, "PATH": codex_path_with_mem}
    out = native(
        lone_commands, build(tmp_path / "machine"), tmp_path / "run", ["--list", "2"], env=env
    )
    assert "mem remember too." not in out


def not_executable(folder: Path) -> None:
    (folder / "mem").write_text("#!/bin/sh\nexit 0\n")
    (folder / "mem").chmod(0o644)


def a_directory(folder: Path) -> None:
    (folder / ("mem.exe" if os.name == "nt" else "mem")).mkdir()


@pytest.mark.parametrize(
    "make",
    [
        pytest.param(
            not_executable,
            id="no-exec-bit",
            marks=pytest.mark.skipif(os.name == "nt", reason="Windows has no execute bit"),
        ),
        pytest.param(a_directory, id="directory"),
    ],
)
def test_a_mem_that_cannot_run_is_missing_so_the_codex_text_says_how_to_run_it(
    make, lone_commands, shared, tmp_path
):
    folder = tmp_path / "fake-mem"
    folder.mkdir()
    make(folder)
    path = os.pathsep.join([str(folder), path_without_mem()])
    told_the_bare_command(lone_commands, shared, tmp_path / "case", path)


def told_the_bare_command(lone_commands, machine, tmp_path, path: str) -> None:
    """The lone binary knows no plugin folder and no interpreter: it names `mem`."""
    env: dict[str, str | None] = {"MEM_HOST": "codex", "PATH": path}
    code, out, err, _, _ = side(
        lone_commands["rust"], machine, tmp_path, ["--list", "2"], env=env, warm=False
    )
    assert (code, err) == (0, "")
    assert "memory: mem is not installed as a command; run it as mem, or install" in out


def test_the_codex_text_with_no_mem_on_path_says_how_to_run_it(lone_commands, shared, tmp_path):
    told_the_bare_command(lone_commands, shared, tmp_path / "case", path_without_mem())


def test_a_clock_pin_that_is_not_a_day_is_refused_natively(lone_commands, shared, tmp_path):
    code, out, err, before, after = compare(
        lone_commands, shared, tmp_path, env={"MEM_TODAY": "not-a-day"}, warm=False
    )
    assert (code, out) == (2, "")
    assert "MEM_TODAY" in err
    assert before == after


def store_key(machine: Machine) -> str:
    return str(machine.store.resolve())


def entry(date: str, retests: Any = 1, rereads: Any = 0, **more: Any) -> dict[str, Any]:
    return {"date": date, "retests": retests, "rereads": rereads, **more}


def put_cache(content: str | dict[str, Any] | None):
    """A `mutate` that leaves the data folder's due-count cache as `content` (text, JSON value or none)."""

    def mutate(data: Path) -> None:
        path = data / "due-counts.json"
        path.unlink()
        if content is not None:
            text = content if isinstance(content, str) else json.dumps(content)
            path.write_text(text, encoding="utf-8", newline="\n")

    return mutate


def cache_state(folder: Path) -> tuple[bytes | None, int | None]:
    path = folder / "due-counts.json"
    if not path.is_file():
        return None, None
    return path.read_bytes(), path.stat().st_mode & 0o777


YESTERDAY = matching_store.day(-1)
KEPT_ENTRIES = {
    "/elsewhere/ünï": entry(TODAY.isoformat(), 4, 5, extra=[1, {"b": None, "a": True}, [], {}]),
    "/zzz": entry(TODAY.isoformat()),
    "/old": entry(YESTERDAY, 9, 9),
    "/list": [1, 2],
    "/text": "x",
}
CACHES: dict[str, Callable[[Machine], dict[str, Any]] | str | bytes | None] = {
    "missing": None,
    "stale-day": lambda m: {store_key(m): entry(YESTERDAY, 8, 8)},
    "other-stores": lambda m: KEPT_ENTRIES,
    "stale-and-others": lambda m: KEPT_ENTRIES | {store_key(m): entry(YESTERDAY, 8, 8)},
    "bool-count": lambda m: {store_key(m): entry(TODAY.isoformat(), True, 2)},
    "broken": "{not json",
    "list": "[1]",
    "text": '"x"',
    "empty": "{}",
    "not-utf8": b"\xff\xfe",
}


@pytest.mark.parametrize("name", list(CACHES))
def test_a_missing_or_stale_due_cache_is_written_natively(name, lone_commands, shared, tmp_path):
    """Python keeps the day's due-note count and writes it on a miss: the binary writes the same bytes and mode."""
    given = CACHES[name]
    content = given(shared) if callable(given) else given
    if isinstance(content, bytes):

        def mutate(data: Path) -> None:
            (data / "due-counts.json").write_bytes(content)

    else:
        mutate = put_cache(content)
    code, out, err, before, after = compare(lone_commands, shared, tmp_path, mutate=mutate)
    assert (code, err) == (0, "")
    assert before == after
    assert "Re-read due: " in out
    rust, python = (cache_state(tmp_path / side_name) for side_name in ("rust", "python"))
    assert rust == python
    assert rust[0] is not None
    written = json.loads(rust[0])
    mine = written[store_key(shared)]
    assert mine["date"] == TODAY.isoformat()
    assert isinstance(mine["retests"], int)
    assert rust[0].isascii()  # ensure_ascii
    assert YESTERDAY not in rust[0].decode("ascii")  # only today's entries stay


def test_a_count_past_64_bits_is_a_hit_and_the_cache_is_left_alone(lone_commands, shared, tmp_path):
    """`type(x) is int` takes any size: Python prints the sum and writes nothing, and so does the binary."""
    cache = {store_key(shared): entry(TODAY.isoformat(), 12345678901234567890123, 1)}
    code, out, err, before, after = compare(
        lone_commands, shared, tmp_path, mutate=put_cache(cache)
    )
    assert (code, err) == (0, "")
    assert before == after
    assert "Re-read due: 12345678901234567890124 notes are" in out
    for side_name in ("rust", "python"):
        assert json.loads((tmp_path / side_name / "due-counts.json").read_text("utf-8")) == cache


def test_a_lone_surrogate_in_the_due_cache_goes_to_python(
    commands, lone_commands, shared, tmp_path
):
    """Python reads it and keeps it when it rewrites the file; the model cannot hold it, so the call is handed over."""
    cache = (
        '{"/other": {"date": "'
        + TODAY.isoformat()
        + '", "retests": 1, "rereads": 0, "x": "\\ud800"}}'
    )
    _, out, _, _, _ = handed_over(
        commands, lone_commands, shared, tmp_path, mutate=put_cache(cache)
    )
    assert "Re-read due: " in out
    assert (tmp_path / "lone" / "due-counts.json").read_text(
        "utf-8"
    ) == cache  # the refused call wrote nothing
    python = (tmp_path / "with" / "python" / "due-counts.json").read_text("utf-8")
    assert "\\ud800" in python  # Python kept the entry: a rewrite that dropped it would diverge


def test_a_due_cache_python_rewrites_with_floats_goes_to_python(
    commands, lone_commands, shared, tmp_path
):
    cache = {store_key(shared) + "-x": entry(TODAY.isoformat(), 1, 2, ratio=1.5)}
    _, out, _, _, _ = handed_over(
        commands, lone_commands, shared, tmp_path, mutate=put_cache(cache)
    )
    assert "Re-read due: " in out
    kept = json.loads((tmp_path / "lone" / "due-counts.json").read_text("utf-8"))
    assert kept == cache  # the refused call wrote nothing


def test_help_is_clap_s(lone_commands, tmp_path):
    for flag in ("--help", "-h"):
        done = subprocess.run(
            [*lone_commands["rust"], "session-index", flag],
            capture_output=True,
            text=True,
            encoding="utf-8",
            env={"PATH": os.environ["PATH"]},
            cwd=tmp_path,
            check=False,
            timeout=60,
        )
        assert done.returncode == 0
        assert done.stdout.startswith("print the text that opens a session")
        assert "--hook" in done.stdout
        assert "--list <N>" in done.stdout
        assert not done.stderr
