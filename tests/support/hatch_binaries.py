"""`hatch_build.BINARIES`, read without importing the module (it needs `hatchling`, a build-time dependency)."""

import ast

from support.paths import ENGINE


def read() -> tuple[str, ...]:
    tree = ast.parse((ENGINE / "hatch_build.py").read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.Assign) and [
            t.id for t in node.targets if isinstance(t, ast.Name)
        ] == ["BINARIES"]:
            return tuple(ast.literal_eval(node.value))
    raise AssertionError("hatch_build.py defines no BINARIES")
