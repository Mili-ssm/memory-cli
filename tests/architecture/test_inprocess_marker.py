"""A test that patches the engine and drives it through `mem.main` must say it needs this process.

`MEM_IMPL=python-process` (`tests/support/process_mode.py`) runs the CLI-level tests with `mem` as a process, the
parity oracle of the Rust port: a patch of `memory_cli` internals never reaches that process, so such a test would
check nothing, or fail. Rule, per test function: when it (a) calls the CLI (`mem.main` under any import alias, `main`
imported from `memory_cli.mem`, or a launch helper: `run_entry`, `mem_run`, `inprocess_run`, `inprocess_mem`,
`dispatch_mem`) and (b) patches the engine, itself or through a fixture of its module it requests (or an autouse
one), it must carry `pytest.mark.inprocess_only` (on the test, its class, or `pytestmark`). A patch is
`monkeypatch.setattr(mod, ...)`, `patch.object(mod, ...)`, `patch("memory_cli....")` or `mod.x = ...` on a name
bound to `memory_cli`. Limits: a patch made in a helper function is not seen; a CLI call is seen through module-level helpers only.
`AUDITED` lists the test files (or `file::test`) measured to pass in process mode although they patch the engine (the patch does not
sit on the path `mem.main` takes); a new file is not added without running `MEM_IMPL=python-process`."""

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
    "core/test_store_git.py::test_a_hook_commit_that_finds_the_commit_lock_busy_exits_0_and_the_next_point_commits",
    "core/test_store_git.py::test_trimming_waits_for_nothing_when_the_commit_lock_is_busy",
    "core/test_store_git.py::test_lock_failure_prints_no_stale_held_paths",
    "settle/test_inprocess_mem.py::test_a_system_exit_is_the_return_code",
    "capture/test_mem_capture.py::test_the_drop_checks_every_parent_claim_beyond_the_listed_ones",
    "commands/test_fetch_sources.py::test_non_http_url_is_refused_without_a_request",
    "commands/test_fetch_sources.py::test_text_only_builds_missing_texts_and_never_touches_existing",
    "commands/test_fetch_sources.py::test_text_only_rejects_a_path_that_is_not_a_literature_note",
    "commands/test_fetch_sources.py::test_symlinked_source_folder_is_skipped_or_refused",
    "commands/test_install_command.py::test_install_refuses_with_or_without_a_plugin",
    "commands/test_move.py::test_a_file_system_without_hard_links_still_moves",
    "commands/test_parent_search.py::test_a_parent_over_the_cap_asked_for_by_name_keeps_its_mark",
    "commands/test_projects_link.py::test_a_busy_write_lock_stops_the_move_before_any_file_moves",
    "core/test_store_git.py::test_a_lock_loser_leaves_the_holders_list_unchanged",
    "core/test_store_push.py::test_a_hanging_push_is_killed_with_its_children_at_the_timeout",
    "core/test_store_push.py::test_a_push_that_hangs_after_a_working_fetch_is_killed_at_its_timeout",
    "core/test_write_lock.py::test_a_busy_lock_exits_with_its_own_code",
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


def _mem_aliases(tree: ast.Module) -> tuple[set[str], set[str]]:
    """(names bound to the module `memory_cli.mem`, names bound to its `main`)."""
    imports = [n for n in ast.walk(tree) if isinstance(n, ast.ImportFrom)]
    names = [(n.module, a) for n in imports for a in n.names]
    modules = {(a.asname or a.name) for m, a in names if m == "memory_cli" and a.name == "mem"}
    mains = {(a.asname or a.name) for m, a in names if m == "memory_cli.mem" and a.name == "main"}
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            modules.update(a.asname for a in node.names if a.name == "memory_cli.mem" and a.asname)
    return modules, mains


def _dotted(node: ast.expr) -> str:
    parts = []
    while isinstance(node, ast.Attribute):
        parts.append(node.attr)
        node = node.value
    return ".".join([node.id if isinstance(node, ast.Name) else "?", *reversed(parts)])


def _root(node: ast.expr) -> str:
    return _dotted(node).split(".")[0]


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


def _patches_engine(fn: ast.AST, engine: set[str]) -> bool:
    return any(
        (isinstance(n, ast.Call) and _call_patches_engine(n, engine))
        or (isinstance(n, ast.Assign) and _assign_patches_engine(n, engine))
        for n in ast.walk(fn)
    )


def _is_cli_call(call: ast.Call, mem_modules: set[str], mains: set[str]) -> bool:
    func = call.func
    if isinstance(func, ast.Name):
        return func.id in LAUNCH or func.id in mains
    if not isinstance(func, ast.Attribute):
        return False
    if func.attr in LAUNCH:
        return True
    return func.attr == "main" and (
        _root(func.value) in mem_modules or _dotted(func.value) == "memory_cli.mem"
    )


def _calls_cli(fn: ast.AST, mem_modules: set[str], mains: set[str]) -> bool:
    return any(
        isinstance(n, ast.Call) and _is_cli_call(n, mem_modules, mains) for n in ast.walk(fn)
    )


def _cli_helpers(tree: ast.Module, mem_modules: set[str], mains: set[str]) -> set[str]:
    """Module-level helpers (not tests or fixtures) that reach the CLI, directly or through another helper."""
    plain = {
        n.name: n
        for n in tree.body
        if isinstance(n, ast.FunctionDef)
        and not n.name.startswith("test_")
        and not _is_fixture(n)[0]
    }
    helpers: set[str] = set()
    grew = True
    while grew:
        grew = False
        for name, fn in plain.items():
            if name not in helpers and _calls_cli(fn, mem_modules, mains | helpers):
                helpers.add(name)
                grew = True
    return helpers


def _has_marker(node: ast.AST) -> bool:
    decorators = getattr(node, "decorator_list", [])
    return any(MARKER in ast.unparse(d) for d in decorators)


def _is_fixture(fn: ast.FunctionDef) -> tuple[bool, bool]:
    """(is a fixture, is autouse)."""
    for d in fn.decorator_list:
        text = ast.unparse(d)
        if "fixture" in text:
            return True, "autouse=True" in text
    return False, False


def _params(fn: ast.FunctionDef) -> set[str]:
    return {a.arg for a in [*fn.args.posonlyargs, *fn.args.args, *fn.args.kwonlyargs]}


def _patching_fixtures(tree: ast.Module, engine: set[str]) -> tuple[set[str], bool]:
    """(names of the module's fixtures that patch the engine, directly or through a fixture they request; whether an
    autouse one does)."""
    fixtures = {
        n.name: n for n in tree.body if isinstance(n, ast.FunctionDef) and _is_fixture(n)[0]
    }
    patching = {name for name, fn in fixtures.items() if _patches_engine(fn, engine)}
    grew = True
    while grew:
        grew = False
        for name, fn in fixtures.items():
            if name not in patching and _params(fn) & patching:
                patching.add(name)
                grew = True
    autouse = any(_is_fixture(fixtures[name])[1] for name in patching)
    return patching, autouse


def _tests(tree: ast.Module):
    """`(test function, marked by its class or the module)` for each test of the module."""
    module_marked = any(
        isinstance(n, ast.Assign)
        and any(getattr(t, "id", "") == "pytestmark" for t in n.targets)
        and MARKER in ast.unparse(n)
        for n in tree.body
    )
    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and node.name.startswith("test_"):
            yield node, module_marked
        elif isinstance(node, ast.ClassDef):
            for item in node.body:
                if isinstance(item, ast.FunctionDef) and item.name.startswith("test_"):
                    yield item, module_marked or _has_marker(node)


def violations(sources: dict[str, str]) -> list[str]:
    found = []
    for name, source in sorted(sources.items()):
        tree = ast.parse(source)
        engine = _engine_names(tree)
        mem_modules, mains = _mem_aliases(tree)
        fixtures, autouse = _patching_fixtures(tree, engine)
        reaching = mains | _cli_helpers(tree, mem_modules, mains)
        found += [
            f"{name}::{fn.name}"
            for fn, marked in _tests(tree)
            if not marked
            and not _has_marker(fn)
            and _calls_cli(fn, mem_modules, reaching)
            and (autouse or _params(fn) & fixtures or _patches_engine(fn, engine))
        ]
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


def _unaudited(problems: list[str]) -> list[str]:
    return [p for p in problems if p not in AUDITED]


def test_a_module_that_patches_the_engine_and_calls_mem_is_marked():
    problems = _unaudited(violations(_test_modules()))
    assert not problems, f"add pytest.mark.{MARKER} (see this file's docstring): {problems}"


def _case(body: str, imports: str = "from memory_cli import mem, x\n", decorator: str = "") -> str:
    return f"{imports}{decorator}def test_a(monkeypatch):\n" + "".join(
        f"    {line}\n" for line in body.split("\n")
    )


MARK = "@pytest.mark.inprocess_only\n"
FIXTURE = "@pytest.fixture\ndef patched(monkeypatch):\n    monkeypatch.setattr(x, 'a', 1)\n"


@pytest.mark.parametrize(
    ("source", "flagged"),
    [
        (_case("monkeypatch.setattr(x, 'a', 1)\nmem.main([])"), True),
        (_case("x.y = 1\nmem_run('a')", "from memory_cli import x\n"), True),
        (_case("mock.patch('memory_cli.x.a')\nrun_entry(m, [])", "import memory_cli.x\n"), True),
        (
            _case(
                "monkeypatch.setattr(x, 'a', 1)\ncli.main([])",
                "import memory_cli.mem as cli\nfrom memory_cli import x\n",
            ),
            True,
        ),
        (
            _case(
                "monkeypatch.setattr(x, 'a', 1)\nm.main([])", "from memory_cli import mem as m, x\n"
            ),
            True,
        ),
        (
            _case(
                "monkeypatch.setattr(x, 'a', 1)\nrun([])",
                "from memory_cli.mem import main as run\nfrom memory_cli import x\n",
            ),
            True,
        ),
        (FIXTURE + _case("mem.main([])").replace("(monkeypatch)", "(patched)"), True),
        (_case("monkeypatch.setattr(x, 'a', 1)\nmem.main([])", decorator=MARK), False),
        (
            "import pytest\nfrom memory_cli import mem, x\npytestmark = pytest.mark.inprocess_only\n"
            + _case("monkeypatch.setattr(x, 'a', 1)\nmem.main([])", imports=""),
            False,
        ),
        # a marked test does not vouch for an unmarked one beside it
        (
            _case("monkeypatch.setattr(x, 'a', 1)\nmem.main([])", decorator=MARK)
            + _case("monkeypatch.setattr(x, 'a', 1)\nmem.main([])", imports=""),
            True,
        ),
        (_case("mem.main([])"), False),
        (_case("monkeypatch.setattr(x, 'a', 1)"), False),
        (_case("monkeypatch.setattr(time, 'sleep', f)\nmem.main([])"), False),
    ],
)
def test_the_guard_sees_each_form(source, flagged):
    assert bool(violations({"t.py": source})) is flagged
