"""A project's memory folder is reached through `locations.memory_folder` (the resolver), never built from the path.

Only `memories/locations.py` (and the move module, when it lands) may name `project_dir(` or `/ PROJECT_DIR`."""

import re

from support.paths import PACKAGE

ALLOWED = {"memories/locations.py", "memories/project_move.py"}
BUILDERS = re.compile(r"\bproject_dir\(|/\s*(?:\w+\.)?PROJECT_DIR\b")


def test_only_the_resolver_builds_a_project_memory_path():
    found = []
    for path in sorted(PACKAGE.rglob("*.py")):
        rel = path.relative_to(PACKAGE).as_posix()
        if rel in ALLOWED:
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if BUILDERS.search(line):
                found.append(f"{rel}:{number}: {line.strip()}")
    assert not found, "build the path with records.memory_folder(project, env):\n" + "\n".join(
        found
    )


def test_the_guard_matches_both_forms():
    assert BUILDERS.search("folder = records.project_dir(project)")
    assert BUILDERS.search("mem = folder / PROJECT_DIR")
    assert BUILDERS.search("x = project / records.PROJECT_DIR / 'a'")
    assert not BUILDERS.search("if m.path.parent.name != records.PROJECT_DIR:")
