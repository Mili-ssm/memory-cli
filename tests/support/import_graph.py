"""Static import parsing of the engine, shared by the architecture tests and `scripts/affected.py`.

Module names are relative to the `memory_cli` package (`core.jobs` is `memory_cli.core.jobs`). Standard library only,
because the script runs before any dependency is installed."""

import ast
from pathlib import Path

ROOT = "memory_cli"


def relative(name: str) -> str:
    """`memory_cli.core.jobs` as `core.jobs`; any other name unchanged."""
    return name.removeprefix(f"{ROOT}.")


def module_name(path: Path, package_dir: Path) -> str:
    """Dotted name of an engine file: `a/b.py` is `a.b`, a package's `__init__.py` is the package."""
    parts = list(path.relative_to(package_dir).with_suffix("").parts)
    return ".".join(parts[:-1] if parts[-1] == "__init__" else parts)


def engine_files(package_dir: Path) -> list[Path]:
    return sorted(p for p in package_dir.rglob("*.py") if p != package_dir / "__init__.py")


def imported_engine_modules(tree: ast.Module, own: str, modules: set[str]) -> set[str]:
    """Engine modules a tree imports with a static `import` or `from` at any depth, itself excluded."""
    found: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                name = relative(alias.name)
                found.update({name, name.split(".")[0]})
        elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            if node.module == ROOT:  # `from memory_cli import mem`
                found.update(alias.name for alias in node.names)
                continue
            module = relative(node.module)
            found.update({module.split(".")[0], module})
            found.update(f"{module}.{alias.name}" for alias in node.names)
    return (found & modules) - {own}
