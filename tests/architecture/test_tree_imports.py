"""Freeze the imports between test modules: a test file imports no other `test_*` module and no `conftest`.

Shared helpers live in `support/` (across folders) or in the folder's `<name>_world.py` module (ADR 0041).
"""

import ast
from pathlib import Path

TESTS = Path(__file__).resolve().parent.parent

_DYNAMIC_IMPORTERS = {"import_module", "__import__"}


def _dynamic_import(call: ast.Call) -> set[str]:
    func = call.func
    name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
    if name in _DYNAMIC_IMPORTERS and call.args:
        arg = call.args[0]
        if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
            return {arg.value}
    return set()


def _imported_modules(tree: ast.AST) -> set[str]:
    found: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            found.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom):
            if node.module:
                found.add(node.module)
            # `from capture import test_z` and `from . import test_z` name the module in the alias
            found.update(alias.name for alias in node.names)
        elif isinstance(node, ast.Call):
            found.update(_dynamic_import(node))
    return found


def _test_module_of(name: str) -> str | None:
    return next((p for p in name.split(".") if p == "conftest" or p.startswith("test_")), None)


def _edges() -> set[tuple[str, str]]:
    # (importer relative to tests/, imported test module)
    edges: set[tuple[str, str]] = set()
    for path in sorted(TESTS.rglob("*.py")):
        rel = path.relative_to(TESTS)
        if "__pycache__" in rel.parts or rel.parts[0] == "fixtures":
            continue
        tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        for name in _imported_modules(tree):
            module = _test_module_of(name)
            if module:
                edges.add((rel.as_posix(), module))
    return edges


def test_test_modules_import_no_test_module():
    found = sorted(_edges())
    assert not found, (
        f"test-to-test import (move the helper into support/ or a *_world module): {found}"
    )
