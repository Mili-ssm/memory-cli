"""A test that patches the engine and drives it through `mem.main` must say it needs this process.

`MEM_IMPL=python-process` (`tests/support/process_mode.py`) runs the CLI-level tests with `mem` as a process, the
parity oracle of the Rust port: a patch of `memory_cli` internals never reaches that process, so such a test would
check nothing, or fail. Rule, per test module: when it both (a) patches an attribute of a name it imported from
`memory_cli` (`monkeypatch.setattr(mod, ...)`, `patch.object(mod, ...)`, `patch("memory_cli....")`, `mod.x = ...`)
and (b) calls `mem.main`, `main` imported from `memory_cli.mem`, or a launch helper (`run_entry`, `mem_run`,
`inprocess_run`, `inprocess_mem`, `dispatch_mem`), it must use `pytest.mark.inprocess_only`, on a test or as
`pytestmark`. Heuristic: it works per module, so a marked test does not vouch for an unmarked one next to it.
`AUDITED` lists the modules measured to pass in process mode although they patch the engine (the patch does not
sit on the path `mem.main` takes); a new module is not added without running `MEM_IMPL=python-process`."""

import ast

import pytest
from support.paths import TESTS

MARKER = "inprocess_only"
LAUNCH = {"run_entry", "mem_run", "inprocess_run", "inprocess_mem", "dispatch_mem"}
PATCHERS = {"setattr", "object", "patch"}
EXEMPT = {"support", "architecture"}  # the helpers and these guards drive no CLI test
AUDITED = {
    "commands/test_curate_notes_parsers.py",
    "commands/test_diagnostics.py",
    "commands/test_resolve.py",
    "commands/test_visible_order.py",
    "core/test_lock_contention.py",
    "core/test_store_sync.py",
    "digest/test_digest.py",
    "hooks/test_post_compact.py",
    "hooks/test_session_index_hook.py",
    "integrate/test_run.py",
    "notes/test_check_conflicts.py",
    "research/test_search_output_parsers.py",
    "syntheses/test_project_synthesis_curation.py",
}


def _engine_names(tree: ast.Module) -> set[str]:
    """Names the module binds to `memory_cli` modules, or to anything inside them."""
    names: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom) and (node.module or "").split(".")[0] == "memory_cli":
            names.update((a.asname or a.name) for a in node.names)
        elif isinstance(node, ast.Import):
            names.update(
                (a.asname or a.name.split(".")[0])
                for a in node.names
                if a.name.split(".")[0] == "memory_cli"
            )
    return names


def _call_patches_engine(node: ast.Call, engine: set[str]) -> bool:
    func = node.func
    called = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
    if called not in PATCHERS or not node.args:
        return False
    first = node.args[0]
    if isinstance(first, ast.Constant) and isinstance(first.value, str):
        return first.value.startswith("memory_cli")
    return _root(first) in engine


def _assign_patches_engine(node: ast.Assign, engine: set[str]) -> bool:
    return any(isinstance(t, ast.Attribute) and _root(t.value) in engine for t in node.targets)


def _patches_engine(tree: ast.Module, engine: set[str]) -> bool:
    return any(
        (isinstance(n, ast.Call) and _call_patches_engine(n, engine))
        or (isinstance(n, ast.Assign) and _assign_patches_engine(n, engine))
        for n in ast.walk(tree)
    )


def _root(node: ast.expr) -> str:
    while isinstance(node, ast.Attribute):
        node = node.value
    return node.id if isinstance(node, ast.Name) else ""


def _calls_cli(tree: ast.Module) -> bool:
    main_names = {
        a.asname or a.name
        for n in ast.walk(tree)
        if isinstance(n, ast.ImportFrom) and n.module == "memory_cli.mem"
        for a in n.names
        if a.name == "main"
    }
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        if isinstance(func, ast.Attribute) and func.attr == "main" and _root(func.value) == "mem":
            return True
        if isinstance(func, ast.Name) and (func.id in LAUNCH or func.id in main_names):
            return True
        if isinstance(func, ast.Attribute) and func.attr in LAUNCH:
            return True
    return False


def _marked(tree: ast.Module) -> bool:
    return any(isinstance(n, ast.Attribute) and n.attr == MARKER for n in ast.walk(tree))


def violations(sources: dict[str, str]) -> list[str]:
    found = []
    for name, source in sorted(sources.items()):
        tree = ast.parse(source)
        if _patches_engine(tree, _engine_names(tree)) and _calls_cli(tree) and not _marked(tree):
            found.append(name)
    return found


def _test_modules() -> dict[str, str]:
    return {
        p.relative_to(TESTS).as_posix(): p.read_text(encoding="utf-8")
        for p in TESTS.rglob("*.py")
        if "__pycache__" not in p.parts
        and p.relative_to(TESTS).parts[0] not in EXEMPT
        and p.name.startswith("test_")
        and p.relative_to(TESTS).as_posix() not in AUDITED
    }


def test_a_module_that_patches_the_engine_and_calls_mem_is_marked():
    problems = violations(_test_modules())
    assert not problems, f"add pytest.mark.{MARKER} (see this file's docstring): {problems}"


@pytest.mark.parametrize(
    ("source", "flagged"),
    [
        ("from memory_cli import mem, x\nmonkeypatch.setattr(x, 'a', 1)\nmem.main([])", True),
        (
            "from memory_cli import x\nfrom support.launch import mem_run\nx.y = 1\nmem_run('a')",
            True,
        ),
        ("import memory_cli.x\nmock.patch('memory_cli.x.a')\nrun_entry(m, [])", True),
        (
            "from memory_cli import mem, x\nmonkeypatch.setattr(x, 'a', 1)\nmem.main([])\npytestmark = pytest.mark.inprocess_only",
            False,
        ),
        ("from memory_cli import mem\nmem.main([])", False),
        ("from memory_cli import x\nmonkeypatch.setattr(x, 'a', 1)", False),
        ("from memory_cli import mem\nmonkeypatch.setattr(time, 'sleep', f)\nmem.main([])", False),
    ],
)
def test_the_guard_sees_each_form(source, flagged):
    assert bool(violations({"t.py": source})) is flagged
