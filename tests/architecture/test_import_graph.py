"""Import direction among engine modules: leaves stay below mem, and no module imports another in a cycle.

Module names here are relative to the `memory_cli` package (`core.jobs` is `memory_cli.core.jobs`)."""

import ast
import re
import subprocess
import sys
from pathlib import Path

import pytest
from support.import_graph import engine_files, imported_engine_modules, module_name
from support.paths import ENGINE
from support.paths import PACKAGE as PACKAGE_DIR

SYNTHESIZE = "synthesize"


def _module_name(path: Path) -> str:
    return module_name(path, PACKAGE_DIR)


ENGINE_FILES = engine_files(PACKAGE_DIR)
MODULES = {_module_name(path) for path in ENGINE_FILES}
# Feature packages: the directories of the engine that hold an `__init__.py`.
PACKAGES = {
    path.relative_to(PACKAGE_DIR).parts[0] for path in ENGINE_FILES if path.name == "__init__.py"
}


# The check family: pure rules and queries over a notes folder.
PURE_CHECK_MODULES = ["notes.check", "notes.fields", "notes.links", "notes.due", "notes.search"]
NOTE_MODULES = ["notes.note", "notes.index", "notes.split_candidates", *PURE_CHECK_MODULES]
SYNTHESES_MODULES = [
    "syntheses.document",
    "syntheses.units",
    "syntheses.edit",
    "syntheses.project",
    "syntheses.split_conservation",
]


def test_modules_cover_every_engine_file():
    """One module name per file: a file whose name collides with another would hide from every rule below."""
    assert len(MODULES) == len(ENGINE_FILES), sorted(MODULES)


def _source(name: str) -> Path:
    """The file of a module name: `a.b` is `a/b.py`, a package is its `__init__.py`."""
    path = PACKAGE_DIR / name.replace(".", "/")
    return path / "__init__.py" if path.is_dir() else path.with_suffix(".py")


@pytest.mark.slow
@pytest.mark.parametrize(
    "module", [*NOTE_MODULES, *SYNTHESES_MODULES, "session.notices", "commands.split_plan"]
)
def test_module_imports_without_mem(module):
    code = f"import sys, memory_cli.{module}; assert 'memory_cli.mem' not in sys.modules, sorted(sys.modules)"
    result = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.slow
def test_note_module_imports_only_core_yaml_load():
    code = (
        "import sys; before = set(sys.modules); from memory_cli.notes import note; "
        f"engine = {sorted(f'memory_cli.{m}' for m in MODULES)!r}; "
        "loaded = (set(sys.modules) - before) & set(engine) - {'memory_cli.notes', 'memory_cli.notes.note', 'memory_cli.core', 'memory_cli.core.yaml_load', 'memory_cli.core.frontmatter'}; assert not loaded, loaded"
    )
    result = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.slow
def test_frontmatter_module_imports_only_the_standard_library():
    code = (
        "import sys; before = set(sys.modules); from memory_cli.core import frontmatter; "
        "loaded = {m for m in set(sys.modules) - before if m.startswith('memory_cli')}; "
        "assert loaded <= {'memory_cli', 'memory_cli.core', 'memory_cli.core.frontmatter'}, loaded"
    )
    result = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.slow
def test_config_loads_no_process_or_thread_module():
    """The launcher and hook routing import `core.config`; it must not pull in `core.platform`'s heavy modules (origin/main
    held this: config imported only `sys` and `pathlib`)."""
    code = (
        "import sys; import memory_cli.core.config; "
        "loaded = {'subprocess', 'threading', 'signal'} & set(sys.modules); assert not loaded, loaded"
    )
    result = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.slow
@pytest.mark.parametrize("module", PURE_CHECK_MODULES)
def test_check_stays_pure(module):
    """The check family imports no git or subprocess code (a library it loads may use subprocess)."""
    tree = ast.parse(_source(module).read_text(encoding="utf-8"))
    imported = {
        a.name.split(".")[0] for n in ast.walk(tree) if isinstance(n, ast.Import) for a in n.names
    }
    imported |= {
        n.module.split(".")[0] for n in ast.walk(tree) if isinstance(n, ast.ImportFrom) and n.module
    }
    imported |= {
        f"{n.module}.{a.name}"
        for n in ast.walk(tree)
        if isinstance(n, ast.ImportFrom) and n.module
        for a in n.names
    }
    assert not {"store_history", "memory_cli.core.store_history", "subprocess"} & imported
    code = f"import sys, memory_cli.{module}; assert 'memory_cli.core.store_history' not in sys.modules"
    result = subprocess.run(
        [sys.executable, "-c", code], check=False, cwd=ENGINE, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr


def test_session_notices_does_not_import_mem():
    tree = ast.parse((PACKAGE_DIR / "session" / "notices.py").read_text(encoding="utf-8"))
    imported = {a.name for n in ast.walk(tree) if isinstance(n, ast.Import) for a in n.names}
    imported |= {n.module for n in ast.walk(tree) if isinstance(n, ast.ImportFrom) and n.module}
    assert "memory_cli.mem" not in imported and "mem" not in imported


def _trees() -> dict[str, ast.Module]:
    return {name: ast.parse(_source(name).read_text(encoding="utf-8")) for name in sorted(MODULES)}


def _imported_engine_modules(tree: ast.Module, own: str) -> set[str]:
    """Engine modules a tree imports with a static `import` or `from` at any depth, itself excluded."""
    return imported_engine_modules(tree, own, MODULES)


def _cycles(graph: dict[str, set[str]]) -> list[str]:
    """One `a -> b -> a` line per back edge met by a depth-first walk from each module in name order."""
    lines: list[str] = []
    done: set[str] = set()

    def visit(node: str, path: list[str]) -> None:
        if node in path:
            lines.append(" -> ".join([*path[path.index(node) :], node]))
            return
        if node in done:
            return
        for target in sorted(graph[node]):
            visit(target, [*path, node])
        done.add(node)

    for name in sorted(graph):
        visit(name, [])
    return lines


def test_engine_modules_import_no_cycle():
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    cycles = _cycles(graph)
    assert not cycles, "import cycles among engine modules:\n" + "\n".join(cycles)


LAZY_METADATA_MODULE = "core.protocol"  # the one module allowed to read `importlib.metadata`


def _dynamic_import(node: ast.AST, module: str = "") -> str | None:
    """Text of an `importlib` import or of a call named `import_module` or `__import__`, any argument.

    Banning `importlib` itself also catches an aliased `import_module`. `importlib.metadata` only reads installed
    package data, and only `LAZY_METADATA_MODULE` (it takes the version from it) may import it.
    """
    if isinstance(node, ast.Import) and any(
        a.name.split(".")[0] == "importlib"
        and not (a.name == "importlib.metadata" and module == LAZY_METADATA_MODULE)
        for a in node.names
    ):
        return "import importlib"
    if (
        isinstance(node, ast.ImportFrom)
        and (node.module or "").split(".")[0] == "importlib"
        and not (node.module == "importlib.metadata" and module == LAZY_METADATA_MODULE)
    ):
        return f"from {node.module} import ..."
    if not isinstance(node, ast.Call):
        return None
    func = node.func
    called = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
    return f"{called}(...)" if called in {"import_module", "__import__"} else None


def test_engine_modules_use_no_dynamic_import():
    """A dynamic import hides an edge from the graph above, so no engine module may make one."""
    dynamic = [
        f"{name}.py:{getattr(node, 'lineno', 0)} {call}"
        for name, tree in _trees().items()
        for node in ast.walk(tree)
        if (call := _dynamic_import(node, name))
    ]
    assert not dynamic, "dynamic imports in engine modules:\n" + "\n".join(dynamic)


MEMORY_AND_NOTE_MODULES = (
    tuple(f"memories.{name}" for name in ("records", "rules", "fingerprints"))
    + tuple(f"notes.{name}" for name in ("index", "note", "check"))
    + tuple(SYNTHESES_MODULES)
)


def test_memory_and_note_modules_never_import_synthesize():
    """The store sits below the synthesis feature: no store module reaches `synthesize`, directly or through others."""
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    reached: dict[str, list[str]] = {}
    for store in MEMORY_AND_NOTE_MODULES:
        seen: set[str] = set()
        todo = [store]
        while todo:
            for dep in graph[todo.pop()] - seen:
                seen.add(dep)
                todo.append(dep)
        if hit := sorted(m for m in seen if m.split(".")[0] == SYNTHESIZE):
            reached[store] = hit
    assert not reached, f"store modules reaching the synthesize package: {reached}"


# Every cross-package edge allowed in the engine, as (importer, imported), frozen at the base of backlog A14
# (docs/superpowers/plans/done/2026-11-26-memory-engine-packages.md). Each package task adds its package to the
# engine; an edge not listed here is new and fails. The list only shrinks.
FROZEN_EDGES = {
    ("corroborate", "capture"),
    ("corroborate", "digest"),
}
PLANNED_PACKAGES = {
    "corroborate", "research", "capture", "settle", "digest", "session", "core", "memories", "syntheses", "notes", "synthesize", "entry", "commands", "integrate", "hooks",
}  # fmt: skip


def test_packages_are_planned_and_edges_frozen():
    """Packages import each other only along FROZEN_EDGES (any package may import the base layers `core`, `memories`, `syntheses` and `notes`; `entry` and `commands`, the top layers, may import any package); `core` imports no other package."""
    assert PACKAGES <= PLANNED_PACKAGES, sorted(PACKAGES - PLANNED_PACKAGES)
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    new_edges = sorted(
        f"{name} -> {dep}"
        for name, deps in graph.items()
        if (own := name.split(".")[0]) in PACKAGES and own not in TOP_LAYERS
        for dep in deps
        if (target := dep.split(".")[0]) in PACKAGES
        # itself and the base layers (`core`, `memories`, `syntheses`, `notes`) are not cross-package edges
        and target not in {own, "core", "memories", "syntheses", "notes"}
        and (own, target) not in FROZEN_EDGES
    )
    assert not new_edges, f"cross-package edges outside the frozen list: {new_edges}"


# Engine modules a package may import besides its own and stdlib: its low-level dependencies and the
# frozen edges to other features. `entry` is the top layer: it imports any package, and only `__main__` imports it. `core`, `memories`, `syntheses` and `notes` are base layers that any package may
# import: `core` imports only itself and the standard library, `memories` only those and `core`, `syntheses` those
# and `memories`, `notes` those and `syntheses`; `memories` never imports `syntheses` or `notes`, and `syntheses`
# never imports `notes` (the owner ruling that split the old `store`, ADR 0034).
ENTRY_PACKAGE = "entry"
COMMANDS_PACKAGE = (
    "commands"  # the `mem` command handlers (A5, ADR 0028): a top layer, imported only by `mem`
)
TOP_LAYERS = {
    ENTRY_PACKAGE,
    COMMANDS_PACKAGE,
    "hooks",
}  # `mem hook` handlers call feature packages, like the commands
PACKAGE_DEPENDENCIES = {
    "core": set(),
    "memories": {"core"},
    "syntheses": {"core", "memories"},
    "notes": {"core", "memories", "syntheses"},
    "corroborate": {"core", "memories", "capture", "digest", "synthesize"},
    "capture": {"core", "memories"},
    "settle": {"core", "memories"},
    "integrate": {"core", "memories", "syntheses", "notes"},
    "digest": {"core", "memories"},
    "session": {"core", "notes"},
    "research": {"core", "memories", "notes", "synthesize"},
    "hooks": {"core", "session", "commands"},
    "entry": {"core", "memories", "syntheses", "notes", "corroborate", "research", "capture", "settle", "digest", "session", "synthesize", "integrate"},
    "commands": {"core", "memories", "syntheses", "notes", "corroborate", "research", "capture", "settle", "digest", "session", "synthesize", "integrate"},
}  # fmt: skip
# Engine modules that may import a package (tests, `bin/` and the eval harnesses are outside the engine).
PACKAGE_IMPORTERS = {
    "corroborate": {"mem", "commands"},
    "research": {"mem", "commands"},
    "capture": {"mem", "corroborate", "commands"},
    "settle": {"mem", "commands"},
    "integrate": {"mem", "commands"},
    "digest": {"mem", "corroborate", "commands"},
    "session": {"mem", "commands", "hooks"},
    "hooks": {"launcher"},
    "entry": {"__main__"},
    "commands": {"mem", "hooks"},  # `hooks.session_index` loads the session start text lazily
}


def test_package_imports_only_its_dependencies():
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    for package, allowed in PACKAGE_DEPENDENCIES.items():
        extra = {
            f"{name} -> {dep}"
            for name, deps in graph.items()
            if name.split(".")[0] == package
            for dep in deps
            if dep.split(".")[0] not in allowed | {package}
        }
        assert not extra, f"{package} imports outside its dependencies: {sorted(extra)}"


def test_package_is_imported_only_by_its_importers():
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    for package, allowed in PACKAGE_IMPORTERS.items():
        exempt = (
            set() if package == COMMANDS_PACKAGE else {ENTRY_PACKAGE}
        )  # `entry` never imports `commands`
        extra = sorted(
            name
            for name, deps in graph.items()
            if name.split(".")[0] not in allowed | {package} | exempt
            and any(dep.split(".")[0] == package for dep in deps)
        )
        assert not extra, f"modules importing {package} that may not: {extra}"


def test_no_two_packages_import_each_other():
    """One direction between two packages is a layer; both directions is a cycle that no dependency list above notices."""
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    edges = {
        (name.split(".")[0], dep.split(".")[0])
        for name, deps in graph.items()
        if name.split(".")[0] in PACKAGES
        for dep in deps
        if dep.split(".")[0] in PACKAGES
    }
    cycles = sorted(f"{a} <-> {b}" for a, b in edges if a < b and (b, a) in edges)
    assert not cycles, f"packages importing each other: {cycles}"


# Root modules: the entry points `mem`, `launcher` and `__main__`. No package may import them: a package that imports an entry
# point couples a feature to the launcher.
ENTRY_MODULES = {"mem", "__main__", "launcher"}


def test_no_package_imports_the_entry_modules():
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    extra = sorted(
        f"{name} -> {dep}"
        for name, deps in graph.items()
        if name.split(".")[0] in PACKAGES
        for dep in deps & ENTRY_MODULES
    )
    assert not extra, f"packages importing `mem` or `__main__`: {extra}"


def test_engine_uses_no_relative_imports():
    """A relative import (`from . import x`) would hide an edge from every rule above, which read absolute names."""
    relative = sorted(
        name
        for name, tree in _trees().items()
        if any(isinstance(node, ast.ImportFrom) and node.level > 0 for node in ast.walk(tree))
    )
    assert not relative, f"relative imports in: {relative}"


def test_store_modules_import_the_defining_module_not_the_records_facade():
    """`memories/records.py` re-exports for the importers outside `memories`; inside it every module names the module that defines what it uses."""
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    extra = sorted(
        name
        for name, deps in graph.items()
        if name.startswith("memories.")
        and name != "memories.records"
        and "memories.records" in deps
    )
    assert not extra, f"store modules importing the records facade: {extra}"


def test_package_docstring_maps_every_module():
    """An agent reads a package's `__init__.py` docstring as its module map: one `` `name`: role`` line per module, none for a missing one."""
    problems = []
    for init in sorted(PACKAGE_DIR.rglob("*/__init__.py")):
        package = ".".join(init.parent.relative_to(PACKAGE_DIR).parts)
        doc = ast.get_docstring(ast.parse(init.read_text(encoding="utf-8"))) or ""
        listed = set(re.findall(r"^`(\w+)`: \S", doc, re.MULTILINE))
        files = {p.stem for p in init.parent.glob("*.py")} - {"__init__"}
        subpackages = {p.parent.name for p in init.parent.glob("*/__init__.py")}  # listed or not
        problems += [f"{package}: no entry for {name}" for name in sorted(files - listed)]
        problems += [
            f"{package}: entry for missing {name}" for name in sorted(listed - files - subpackages)
        ]
    assert not problems, problems


# The modules of `core.store_history` in the order each may import only the ones before it (its docstring names the roles).
STORE_HISTORY_ORDER = ["git_run", "merge_apply", "commit", "sync"]


def test_store_history_modules_import_only_earlier_ones():
    """`git_run` < `merge_apply` < `commit` < `sync`: a module reaching one that comes after it makes a cycle or a hidden layer."""
    prefix = "core.store_history."
    graph = {name: _imported_engine_modules(tree, name) for name, tree in _trees().items()}
    members = {name for name in graph if name.startswith(prefix)}
    assert members == {prefix + name for name in STORE_HISTORY_ORDER}, sorted(members)
    later = sorted(
        f"{name} -> {dep}"
        for index, short in enumerate(STORE_HISTORY_ORDER)
        for name in [prefix + short]
        for dep in graph[name]
        if dep.removeprefix(prefix) in STORE_HISTORY_ORDER[index:]
    )
    assert not later, f"store_history modules importing a later one: {later}"


@pytest.mark.parametrize(
    "source", ["import importlib.metadata", "from importlib.metadata import version"]
)
def test_importlib_metadata_is_allowed_only_in_its_one_module(source):
    node = ast.parse(source).body[0]
    assert _dynamic_import(node, LAZY_METADATA_MODULE) is None
    assert _dynamic_import(node, "core.jobs")


# `XDG_STATE_HOME` is the data folder's rule, owned by `core.config.data_dir`. The other mentions are not
# the rule: the runner sets it in a child's environment, `locations` lists the variables a session copies,
# and `commands.projects` names it in a user-facing message.
STATE_HOME_ALLOWED = {
    "core/config.py",
    "core/runner.py",
    "memories/locations.py",
    "commands/projects.py",
}


def test_the_data_folder_rule_is_written_only_in_core_config():
    found = {
        path.relative_to(PACKAGE_DIR).as_posix()
        for path in ENGINE_FILES
        if "XDG_STATE_HOME" in path.read_text(encoding="utf-8")
    }
    assert found == STATE_HOME_ALLOWED, found ^ STATE_HOME_ALLOWED


def test_commands_memory_does_not_import_commands_admin():
    """The automatic link of a first write comes from `commands.projects`; `admin` is the store's own commands."""
    deps = set().union(
        *(
            _imported_engine_modules(tree, name)
            for name, tree in _trees().items()
            if name.startswith("commands.memory.")
        )
    )
    assert "commands.admin" not in deps
    assert "commands.projects" in deps


def _string_constants(path: Path) -> set[str]:
    tree = ast.parse(path.read_text(encoding="utf-8"))
    return {
        n.value for n in ast.walk(tree) if isinstance(n, ast.Constant) and isinstance(n.value, str)
    }


def test_the_project_settings_file_name_is_written_only_in_memories_project_file():
    owner = PACKAGE_DIR / "memories" / "project_file.py"
    found = [
        path.relative_to(PACKAGE_DIR).as_posix()
        for path in ENGINE_FILES
        if path != owner and "mem-project.yaml" in _string_constants(path)
    ]
    assert not found, f'"mem-project.yaml" outside memories/project_file.py: {found}'
    assert "mem-project.yaml" in _string_constants(owner)


# `core.config.PROJECTS_DIR` names the store folder of linked projects; `core` is the lowest layer, so every
# module that needs it may import it. The other files use the word for something else: a command name, a
# statistics key, an exported function.
PROJECTS_WORD_ALLOWED = {
    "core/config.py",
    "commands/projects.py",
    "commands/read.py",
    "mem.py",
    "memories/records.py",
}


def test_the_stores_projects_folder_name_is_written_only_in_core_config():
    found = {
        path.relative_to(PACKAGE_DIR).as_posix()
        for path in ENGINE_FILES
        if any(v == "projects" or v.startswith("projects/") for v in _string_constants(path))
    }
    assert found == PROJECTS_WORD_ALLOWED, found ^ PROJECTS_WORD_ALLOWED


# What `hooks` may take from `commands`: one public function with real parameters. The module edge alone would
# let a handler reach any private helper or build the `argparse.Namespace` a command receives.
HOOKS_MAY_IMPORT_FROM_COMMANDS = {("memory_cli.commands.hooks", "session_start")}


COMMANDS = "memory_cli.commands"


def _in_commands(module: str) -> bool:
    return module == COMMANDS or module.startswith(COMMANDS + ".")


def _from_base(node: ast.ImportFrom, package: str) -> str:
    """The absolute module of a `from` import, resolving the dots against the importing module's `package`."""
    if not node.level:
        return node.module or ""
    parts = package.split(".")[: len(package.split(".")) - node.level + 1]
    return ".".join([*parts, *([node.module] if node.module else [])])


def _commands_imports(tree: ast.AST, package: str = "memory_cli.hooks") -> set[tuple[str, str]]:
    """`(module, name)` for each import that reaches `memory_cli.commands`: `from memory_cli.commands... import name`,
    `from memory_cli import commands`, relative forms (`from ..commands import x`, `from .. import commands`; `package`
    is the importing module's package) and `(module, "")` for `import memory_cli.commands...`."""
    found: set[tuple[str, str]] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            found |= _from_hits(_from_base(node, package), node)
        elif isinstance(node, ast.Import):
            found.update((a.name, "") for a in node.names if _in_commands(a.name))
    return found


def _from_hits(base: str, node: ast.ImportFrom) -> set[tuple[str, str]]:
    hits = {(base, a.name) for a in node.names if _in_commands(base)}
    return hits or {
        (f"{base}.{a.name}", "") for a in node.names if _in_commands(f"{base}.{a.name}")
    }


def test_hooks_import_only_the_public_session_function_from_commands():
    extra = {
        f"{path.name}: {module}.{name}".rstrip(".")
        for path in sorted((PACKAGE_DIR / "hooks").glob("*.py"))
        for module, name in _commands_imports(ast.parse(path.read_text(encoding="utf-8")))
        - HOOKS_MAY_IMPORT_FROM_COMMANDS
    }
    assert not extra, (
        f"hooks reach into commands beyond {sorted(HOOKS_MAY_IMPORT_FROM_COMMANDS)}: {extra}"
    )


@pytest.mark.parametrize(
    "source",
    [
        "from memory_cli.commands import hooks",
        "from memory_cli.commands.hooks import _session_text",
        "from memory_cli.commands import common",
        "import memory_cli.commands.hooks",
        "import memory_cli.commands",
        "from memory_cli import commands",
        "from ..commands import hooks",
        "from .. import commands",
        "from ..commands.hooks import _session_text",
    ],
)
def test_the_hooks_commands_guard_bites_on_a_violation(source: str):
    assert _commands_imports(ast.parse(source)) - HOOKS_MAY_IMPORT_FROM_COMMANDS


def test_the_hooks_commands_guard_passes_the_public_function():
    source = "from memory_cli.commands.hooks import session_start\nfrom ..commands.hooks import session_start"
    assert _commands_imports(ast.parse(source)) <= HOOKS_MAY_IMPORT_FROM_COMMANDS
