"""What the `mem-integrate` process tests need on top of `parity/driver_world.py`: a store with one synthesis part
and loose notes, groups applied through Python's own `mem` and recorded through Python's own state functions (Rust
does not run `run` yet), the state folders of both versions, and a comparison of the Python entry with the Rust
binary on two equal worlds."""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, Any, NamedTuple

from integrate.integrate_store import NEW_CLAIM, PART
from memory_cli.core import resources
from memory_cli.integrate import state as run_state
from memory_cli.memories.journal import entry_keys
from parity import driver_world as dw
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from collections.abc import Callable

ENTRY = "mem-integrate"
TOPICS = Path(__file__).resolve().parents[1] / "fixtures" / "valid" / "topics.yaml"
CLAIMS = {
    "existing-note": "Ownership is tracked by the compiler.",
    "n-new": NEW_CLAIM,
    "n-two": "Traits share behavior between types.",
    "n-three": "Lifetimes name how long a borrow lasts.",
}
RUN = "20261201-100000-111"
GROUP = "a" * 32
GROUP2 = "b" * 32
GROUPS = re.compile(r"\b[0-9a-f]{32}\b")  # `uuid4().hex`: a new one on every apply
COMMITS = re.compile(
    r"(history commit \([^)]*\): exit \d+) [0-9a-f]{7,40}"
)  # a commit id depends on the time
STARTED = re.compile(r'"started": "[^"]*"')  # the time a run began
# the state folder is named after the store's path; the separator is one or more `/` or (escaped) `\` in a JSON dump
IDENT = re.compile(r"(integrate[\\/]+)[0-9a-f]{12}")
WALL = re.compile(r"wall=[0-9.]+s")  # the time a session took, in the run's log
KEYS = re.compile(
    r'"undone": "[0-9a-f]{16}(#[0-9]+)?"'
)  # a hash of the log line, which holds its time


class World(dw.World):
    """One side of a store with the synthesis `alpha` and a state folder for it."""

    def mem(self, *args: str) -> subprocess.CompletedProcess[str]:
        """The Python `mem` in this world's store (setup and inspection: both sides use the same one)."""
        env = resources.child_env({**self.env, "MEM_IMPL": "python", "MEM_STORE": str(self.store)})
        done = subprocess.run(
            [*resources.mem_command(), *args],
            env=env,
            cwd=self.store,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        assert done.returncode == 0, (args, done.stdout, done.stderr)
        return done

    def write(self, name: str, text: str) -> str:
        path = self.root / name
        path.write_text(text, encoding="utf-8", newline="\n")
        return str(path)

    @property
    def folder(self) -> Path:
        """`<state>/integrate/<id>`, named as `entry.integrate.state_folder` names it."""
        ident = hashlib.sha1(str(self.store.resolve()).encode()).hexdigest()[:12]
        return self.state / "integrate" / ident

    @property
    def auto(self) -> Path:
        ident = hashlib.sha1(str(self.store.resolve()).encode()).hexdigest()[:12]
        return self.state / "auto" / ident

    def start(self, *args: str) -> dw.Outcome:
        """`mem-integrate ARGS --store STORE` (a call that needs no store passes none of its own)."""
        return self.run(*args, "--store", str(self.store))

    def python_start(self, *args: str) -> dw.Outcome:
        """The same call through the Python entry, whatever this world's side is."""
        done = subprocess.run(
            [*resources.mem_command(ENTRY), *args, "--store", str(self.store)],
            env={**self.env, "MEM_IMPL": "python"},
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
            cwd=self.root,
        )
        return dw.Outcome(done.returncode, done.stdout, done.stderr)

    def native_start(self, *args: str) -> dw.Outcome:
        """The same call through the Rust binary of this world's install, whatever this world's side is."""
        assert self.tools is not None
        self.commands.append([str(self.tools.binary(ENTRY)), *args])
        done = subprocess.run(
            [str(self.tools.binary(ENTRY)), *args, "--store", str(self.store)],
            env=self.env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
            cwd=self.root,
        )
        return dw.Outcome(done.returncode, done.stdout, done.stderr)

    def claude(self) -> tuple[str, str]:
        """`--claude` with this world's fake."""
        return ("--claude", str(self.fake.binary))

    def rows(self, *notes: str, fingerprint: str | None = None, synthesis: str = "alpha") -> str:
        """The place or check answer that lists `notes` as appends to the part of `synthesis`."""
        found = json.loads(self.mem("synthesis", "integrate", "--candidates").stdout)
        part = next(p for c in found if c["synthesis"] == synthesis for p in c["parts"])
        fingerprint = fingerprint or part["fingerprint"]
        return "\n".join(
            f"{n} | s:{synthesis}#{part['section']} | append | {fingerprint}" for n in notes
        )

    def add_beta(self) -> None:
        """A second synthesis `beta` (topic biology) and a loose note `n-bio` on it, so that a run has two to work
        through."""
        body = (
            "## Claim\n\nCells divide.\n\n## Evidence\n\nObserved.\n\n"
            "## Applies when\n\nAlways.\n\n## Does not apply when\n\nNever.\n"
        )
        self.mem(
            "new", "knowledge", "--slug", "n-bio", "--claim", "Cells divide.", "--topics", "biology",
            "--confidence", "low", "--level", "basic", "--origin", "experience",
            "--body-file", self.write("n-bio.md", body),
        )  # fmt: skip
        self.mem(
            "synthesis", "new", "--title", "Beta", "--topics", "biology", "--slug", "beta",
            "--summary-file", self.write("summary-beta.md", "Cells.\n"),
        )  # fmt: skip
        self.mem("synthesis", "add", "s:beta", "--section", "Basics", "--body-file", self.write("part-beta.md", PART + "\n"))  # fmt: skip
        self.mem("synthesis", "attach", "existing-note", "s:beta#basics")
        self.mem("check")

    def done_list(self) -> str:
        path = self.folder / run_state.DONE_FILE
        return path.read_text(encoding="utf-8") if path.exists() else ""

    def apply(self, note: str, group: str) -> None:
        """One group: `note` joined to `s:alpha#basics` by `mem synthesis integrate --group GROUP`."""
        found = json.loads(self.mem("synthesis", "integrate", "--candidates").stdout)
        part = next(p for c in found if c["synthesis"] == "alpha" for p in c["parts"])
        row = f"{note} | s:alpha#{part['section']} | append | {part['fingerprint']}"
        rows = self.write(f"rows-{group}.txt", row + "\n")
        self.mem("synthesis", "integrate", rows, "--group", group)

    def record(self, run_id: str = RUN, **fields: Any) -> run_state.RunRecord:
        """Writes the record of run `run_id` through Python's `state` (what Python's `run` leaves)."""
        found = run_state.RunRecord(run_id, "2026-12-01T10:00:00+0000", **fields)  # type: ignore[arg-type]
        run_state.write_record(self.folder, found)
        return found

    @staticmethod
    def group(group: str, handle: str = "s:alpha", **fields: bool) -> run_state.GroupRecord:
        return run_state.GroupRecord([handle], group, "integrate", **fields)

    def history(self) -> list[str]:
        done = subprocess.run(
            ["git", "log", "--format=%s"],
            cwd=self.store,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=True,
        )
        return done.stdout.splitlines()


def make(root: Path, impl: str, tools: dw.Install) -> World:
    """A store (`mem init`, history) with synthesis `alpha` (topic ml, part `basics`) and loose notes."""
    store, home = root / "store", root / "home"
    home.mkdir(parents=True)
    fake = FakeClaude(root / "fake")
    fake.folder.mkdir()
    fake.install()
    env = dw.environment(root, tools, fake)
    world = World(root, impl, ENTRY, tools, store, Path(env["MEM_DATA"]), fake, env)
    child = resources.child_env({**env, "MEM_IMPL": "python"})
    for args in (["init", str(store)], ["history", "init"]):
        done = subprocess.run(
            [*resources.mem_command(), *args],
            env={**child, "MEM_STORE": str(store)},
            cwd=store if args[0] == "history" else root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        assert done.returncode == 0, done.stderr
    shutil.copy2(TOPICS, store / "topics.yaml")
    for slug, claim in CLAIMS.items():
        body = f"## Claim\n\n{claim}\n\n## Evidence\n\nObserved.\n\n## Applies when\n\nAlways.\n\n## Does not apply when\n\nNever.\n"
        world.mem(
            "new", "knowledge", "--slug", slug, "--claim", claim, "--topics", "ml",
            "--confidence", "low", "--level", "basic", "--origin", "experience",
            "--body-file", world.write(f"{slug}.md", body),
        )  # fmt: skip
    world.mem(
        "synthesis", "new", "--title", "Alpha", "--topics", "ml", "--slug", "alpha",
        "--summary-file", world.write("summary.md", "Rust ownership.\n"),
    )  # fmt: skip
    world.mem(
        "synthesis", "add", "s:alpha", "--section", "Basics", "--body-file",
        world.write("part.md", PART + "\n"),
    )  # fmt: skip
    world.mem("synthesis", "attach", "existing-note", "s:alpha#basics")
    world.mem("check")
    return world


class Pair(NamedTuple):
    py: World
    rs: World
    py_out: dw.Outcome
    rs_out: dw.Outcome


def hide_variable(text: str | None) -> str | None:
    """A group id and a session's wall time differ on every run: they never decide a comparison."""
    if text is None:
        return None
    text = STARTED.sub('"started": "<T>"', GROUPS.sub("<GROUP>", text))
    return COMMITS.sub(r"\1 <COMMIT>", WALL.sub("wall=<S>", text))


def hidden(found):
    """An entry, or the sorted entries of run folders that mask to one name, without what varies per run (the
    entries are sorted again: the first sort saw the text before it was masked)."""
    if isinstance(found, list):
        return sorted((hidden(each) for each in found), key=repr)
    return (found[0], found[1], hide_variable(found[2]))


def snapshot(world: World, outcome: dw.Outcome | None = None) -> dict:
    """`driver_world.snapshot` without the git objects, and the history of the store."""
    shown = dw.snapshot(world, outcome)
    shown["store"] = {
        name: (
            found[0],
            found[1],
            KEYS.sub('"undone": "<KEY>"', found[2]) if found[2] else found[2],
        )
        for name, found in shown["store"].items()
        if name != ".git" and not name.startswith(".git/")
    }
    ident = (
        world.folder.name
    )  # the folder of a store is named after the store's path: the two worlds differ
    shown["state"] = {
        name.replace(ident, "<ID>"): hidden(found) for name, found in shown["state"].items()
    }
    shown["store"] = {
        name: (found[0], found[1], hide_variable(found[2]))
        for name, found in shown["store"].items()
    }
    shown["calls"] = json.loads(IDENT.sub(r"\1<ID>", json.dumps(shown["calls"])))
    shown["history"] = world.history()
    return shown


def compare(  # ruff: ignore[complex-structure, too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    setup: Callable[[World], None] | None = None,
    after: Callable[[World], dw.Outcome] | None = None,
    stream_only: bool = False,
    store: bool = True,
    mixed: bool = False,
    claude: bool = False,
) -> Pair:
    """One call on two identical worlds: the Python entry on one, the Rust binary on the other. Every part of the
    two snapshots (exit code, both streams, the state folder, the store, its history) must be equal, and the binary
    must have answered with no Python driver. `after` makes a second call on each world (the Rust world then ends
    on Python: a state Rust left, finished by Python). `stream_only` compares only whether each stream is empty (a
    usage error: clap's wording differs from argparse's). `store` false passes no `--store`. `mixed`: the later
    call of `after` is Python's on both worlds, so only the first call must have been the binary's."""
    worlds = tuple(make(tmp_path / impl, impl, tools) for impl in dw.IMPLS)
    py, rs = worlds
    outs = []
    for each in worlds:
        if setup is not None:
            setup(each)
        given = (*args, *each.claude()) if claude else args
        outs.append(each.start(*given) if store else each.run(*given))
    if after is not None:
        outs = [after(each) for each in worlds]
    py_snap, rs_snap = snapshot(py, outs[0]), snapshot(rs, outs[1])
    if stream_only:
        for snap, out in ((py_snap, outs[0]), (rs_snap, outs[1])):
            snap["outcome"] = (out.code, bool(out.out), bool(out.err))
    for part, py_part in py_snap.items():
        rs_part = rs_snap[part]
        if isinstance(py_part, dict):
            for name in sorted(py_part.keys() | rs_part.keys()):
                assert py_part.get(name) == rs_part.get(name), (
                    part,
                    name,
                    py_part.get(name),
                    rs_part.get(name),
                )
        assert py_part == rs_part, (part, py_part, rs_part)
    assert py.python_drivers, "the log of Python starts shows no Python driver in the Python world"
    if mixed:
        assert rs.native_drivers
    else:
        assert dw.ran_natively(rs)
    return Pair(py, rs, outs[0], outs[1])


def cancel_one_entry_of(world: World, group: str) -> None:
    """A restore marker for the first log entry of `group` only: the group is partly restored."""
    log = world.store / ".curation-log"
    lines = log.read_text(encoding="utf-8").split("\n")
    number = next(
        n for n, line in enumerate(lines) if line and json.loads(line).get("group") == group
    )
    marker = {
        "t": "2026-12-01T10:00:00Z",
        "action": "restore",
        "handle": json.loads(lines[number])["handle"],
        "undone": entry_keys(lines)[number],
    }
    with log.open("a", encoding="utf-8", newline="\n") as out:
        out.write(json.dumps(marker) + "\n")
