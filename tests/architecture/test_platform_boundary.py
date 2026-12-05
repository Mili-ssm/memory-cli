"""OS-specific modules stay behind `core/platform/`: the rest of the engine imports no `fcntl` or `msvcrt`, so one
seam decides what runs on POSIX and on Windows (ADR 0059 in Agent-Skills). The same goes for `os.O_NOFOLLOW`,
`os.O_NONBLOCK` and `os.replace`, which behave differently on Windows; detaching a child, killing a process group
and `creationflags` live in `core/platform/processes.py` the same way; `os.fchmod`, `os.umask`, `os.getuid` and
`os.geteuid` live in `core/platform/modes.py`; `os.path.relpath`, which raises across Windows drives, is
`files.relpath`. Which system runs the engine is asked once, in `core/platform/system.py` (`WINDOWS`, `LINUX`):
`sys.platform` and `os.name` are read nowhere else."""

import ast
import re

import pytest
from support.paths import PACKAGE

OS_ONLY = {"fcntl", "msvcrt"}
SEAM = PACKAGE / "core" / "platform"


def _os_imports(tree: ast.AST) -> set[str]:
    found: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            found.update(a.name.split(".")[0] for a in node.names)
        elif isinstance(node, ast.ImportFrom) and node.module and node.level == 0:
            found.add(node.module.split(".")[0])
        elif (
            isinstance(node, ast.Call)
            and getattr(node.func, "attr", getattr(node.func, "id", ""))
            in {"import_module", "__import__"}
            and node.args
            and isinstance(node.args[0], ast.Constant)
            and isinstance(node.args[0].value, str)
        ):
            found.add(node.args[0].value.split(".")[0])
    return found & OS_ONLY


def test_the_seam_exists():
    assert (SEAM / "locks.py").is_file()


def test_no_engine_module_outside_the_seam_imports_an_os_only_module():
    found = {
        path.relative_to(PACKAGE).as_posix(): sorted(hit)
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _os_imports(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f"import {sorted(OS_ONLY)} only inside core/platform/: {found}"


OS_ATTRIBUTES = {"O_NOFOLLOW", "O_NONBLOCK", "replace", "fchmod", "umask", "getuid", "geteuid"}


def _is_path_replace(node: ast.AST) -> bool:
    """`x.replace(target)`: `str.replace` takes two arguments, so one positional argument and no keyword is a
    `Path.replace`. Limit: a one-argument `replace` of another type would also match (none exists today)."""
    return (
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr == "replace"
        and len(node.args) == 1
        and not node.keywords
        and not isinstance(node.args[0], ast.Starred)
    )


def _os_attribute_uses(tree: ast.AST) -> set[str]:
    uses = {
        node.attr
        for node in ast.walk(tree)
        if isinstance(node, ast.Attribute)
        and isinstance(node.value, ast.Name)
        and node.value.id == "os"
        and node.attr in OS_ATTRIBUTES
    }
    if any(_is_path_replace(node) for node in ast.walk(tree)):
        uses.add("Path.replace")
    return uses


def test_no_engine_module_outside_the_seam_uses_a_system_dependent_os_call():
    found = {
        path.relative_to(PACKAGE).as_posix(): sorted(hit)
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _os_attribute_uses(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, (
        f"use core/platform/files.py or modes.py instead of os.{sorted(OS_ATTRIBUTES)}: {found}"
    )


PROCESS_NAMES = {"start_new_session", "killpg", "creationflags"}


def _process_uses(tree: ast.AST) -> set[str]:
    """`start_new_session=` and `creationflags=` keywords, and `os.killpg` (attribute or imported name)."""
    uses = {kw.arg for node in ast.walk(tree) if isinstance(node, ast.Call) for kw in node.keywords}
    uses |= {node.attr for node in ast.walk(tree) if isinstance(node, ast.Attribute)}
    uses |= {
        n.name for node in ast.walk(tree) if isinstance(node, ast.ImportFrom) for n in node.names
    }
    return {name for name in uses if name in PROCESS_NAMES}


def test_no_engine_module_outside_the_seam_detaches_or_kills_a_process_group_itself():
    found = {
        path.relative_to(PACKAGE).as_posix(): sorted(hit)
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _process_uses(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f"use core/platform/processes.py instead of {sorted(PROCESS_NAMES)}: {found}"


def test_no_engine_module_outside_the_seam_calls_os_path_relpath():
    found = [
        path.relative_to(PACKAGE).as_posix()
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and any(
            isinstance(node, ast.Attribute)
            and node.attr == "relpath"
            and isinstance(node.value, ast.Attribute)
            and node.value.attr == "path"
            for node in ast.walk(ast.parse(path.read_text(encoding="utf-8")))
        )
    ]
    assert not found, (
        f"use core/platform/files.relpath (drive-safe) instead of os.path.relpath: {found}"
    )


def _is_executable_bit_check(node: ast.AST) -> bool:
    """`os.access(path, os.X_OK)` alone: it asks whether a file can be run, which on Windows is a suffix question
    (`.exe`, `.cmd`). A directory check combines it with `R_OK`/`W_OK` (`os.R_OK | os.X_OK`)."""
    return (
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr == "access"
        and len(node.args) == 2
        and isinstance(node.args[1], ast.Attribute)
        and node.args[1].attr == "X_OK"
    )


def test_no_engine_module_outside_the_seam_asks_whether_a_file_is_executable_by_its_mode():
    found = [
        path.relative_to(PACKAGE).as_posix()
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and any(
            _is_executable_bit_check(node)
            for node in ast.walk(ast.parse(path.read_text(encoding="utf-8")))
        )
    ]
    assert not found, f"use core/platform/executables.is_executable / find_in: {found}"


LAUNCHERS = {"run", "Popen", "check_output", "check_call", "call", "popen_detached"}
LAUNCH_MODULES = {"subprocess", "processes"}


def _launches_by_bare_name(tree: ast.AST) -> list[str]:
    """`subprocess.run(["git", ...])` and the like: a program given as a literal name. On Windows `CreateProcess`
    looks in the current folder first, and a hook runs in the user's project, so a repository could plant
    `git.exe`; `executables.program(name)` returns an absolute path found on absolute PATH entries only."""
    found: list[str] = []
    for node in ast.walk(tree):
        if not (
            isinstance(node, ast.Call)
            and isinstance(node.func, ast.Attribute)
            and node.func.attr in LAUNCHERS
            and isinstance(node.func.value, ast.Name)
            and node.func.value.id in LAUNCH_MODULES
            and (node.args or any(kw.arg == "args" for kw in node.keywords))
        ):
            continue
        program = (
            node.args[0]
            if node.args
            else next(kw.value for kw in node.keywords if kw.arg == "args")
        )
        if isinstance(program, ast.List | ast.Tuple) and program.elts:
            program = program.elts[0]
        if isinstance(program, ast.Constant) and isinstance(program.value, str):
            found.append(f"line {node.lineno}: {program.value!r}")
    return found


def _which_uses(tree: ast.AST) -> list[str]:
    """`shutil.which(...)`, `which(...)` and `from shutil import which`: it puts the current folder first on Windows
    and matches `.bat`/`.cmd` there; `executables.resolve` ignores both."""
    found = [
        f"line {node.lineno}"
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and getattr(node.func, "attr", getattr(node.func, "id", "")) == "which"
    ]
    found += [
        f"line {node.lineno}: from {node.module} import which"
        for node in ast.walk(tree)
        if isinstance(node, ast.ImportFrom) and any(n.name == "which" for n in node.names)
    ]
    return found


def test_no_engine_module_outside_the_seam_launches_a_program_by_bare_name():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _launches_by_bare_name(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f"launch `executables.program(name)`, not a bare name: {found}"


def test_no_engine_module_outside_the_seam_uses_shutil_which():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _which_uses(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f"use core/platform/executables.resolve (absolute PATH entries only): {found}"


def test_the_bare_name_guards_bite_on_a_violation():
    launch = ast.parse(
        'import subprocess\nsubprocess.run(["git", "status"])\nprocesses.popen_detached("claude")'
    )
    assert len(_launches_by_bare_name(launch)) == 2
    assert _launches_by_bare_name(ast.parse('subprocess.run([executables.program("git")])')) == []
    assert _which_uses(ast.parse('import shutil\nshutil.which("git")'))
    assert _which_uses(ast.parse("from shutil import which"))


OS_LAUNCHERS = {"system", "popen", "startfile", "posix_spawnp"}
OS_PATH_SEARCH = re.compile(
    r"(spawn|exec)[lv]pe?"
)  # `os.execvp`, `os.spawnlpe`: they search the current folder
SHELL_LAUNCHERS = {"getoutput", "getstatusoutput"}


def _is_launch_name(module: str, name: str, *, imported: bool = False) -> bool:
    if module == "os":
        return name in OS_LAUNCHERS or bool(OS_PATH_SEARCH.fullmatch(name))
    if module == "asyncio":
        return name.startswith("create_subprocess_")
    # `subprocess.run(...)` is checked by the bare-name guard; a bare `run(...)` or `sp.run(...)` escapes it
    return module == "subprocess" and (name in SHELL_LAUNCHERS or (imported and name in LAUNCHERS))


def _launch_apis(tree: ast.AST) -> list[str]:
    """Launches the bare-name guard cannot follow, and the routes around it: `os.system`/`popen`/`spawn*p`/`exec*p`/
    `startfile` (they search the current folder or run a shell), `asyncio.create_subprocess_*`,
    `subprocess.getoutput`, `shell=True`, `from subprocess import run` (a bare `run(...)` escapes the
    `subprocess.<launcher>` pattern) and `import subprocess as sp` (so does `sp.run`)."""
    found: list[str] = []
    for node in ast.walk(tree):
        if (
            isinstance(node, ast.Attribute)
            and isinstance(node.value, ast.Name)
            and _is_launch_name(node.value.id, node.attr)
        ):
            found.append(f"line {node.lineno}: {node.value.id}.{node.attr}")
        elif isinstance(node, ast.ImportFrom) and node.module in {"os", "asyncio", "subprocess"}:
            found += [
                f"line {node.lineno}: from {node.module} import {n.name}"
                for n in node.names
                if _is_launch_name(node.module, n.name, imported=True)
            ]
        elif isinstance(node, ast.Import):
            found += [
                f"line {node.lineno}: import {n.name} as {n.asname}"
                for n in node.names
                if n.asname and n.name in {"subprocess", "os", "asyncio"}
            ]
        elif (
            isinstance(node, ast.keyword)
            and node.arg == "shell"
            and not (isinstance(node.value, ast.Constant) and node.value.value is False)
        ):
            found.append(f"line {node.value.lineno}: shell=")
    return found


def test_no_engine_module_outside_the_seam_uses_another_launch_api():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _launch_apis(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, (
        f"launch through subprocess.<launcher>([executables.program(name), ...]): {found}"
    )


@pytest.mark.parametrize(
    "source",
    [
        'from subprocess import run\nrun(["git"])',
        'import subprocess as sp\nsp.run(["git"])',
        'subprocess.getoutput("git status")',
        'subprocess.getstatusoutput("git status")',
        'os.system("git status")',
        'os.popen("git status")',
        'os.spawnlp(os.P_WAIT, "git", "git")',
        'os.execvp("git", ["git"])',
        'os.execlpe("git", "git", {})',
        'os.posix_spawnp("git", ["git"], {})',
        'os.startfile("x.bat")',
        'asyncio.create_subprocess_exec("git")',
        'asyncio.create_subprocess_shell("git")',
        "from os import system",
        'subprocess.run(f"git {x}", shell=True)',
    ],
)
def test_the_launch_api_guard_bites_on_a_bypass(source: str):
    assert _launch_apis(ast.parse(source))


def test_the_launch_api_guard_passes_the_sanctioned_forms():
    assert not _launch_apis(
        ast.parse('subprocess.run([executables.program("git")], shell=False)\nos.execv(p, [p])')
    )
    assert not _launch_apis(ast.parse("from subprocess import CompletedProcess"))


def test_the_bare_name_guard_sees_the_args_keyword():
    assert _launches_by_bare_name(ast.parse('subprocess.run(args=["git"])'))


PROBES = {("sys", "platform"), ("os", "name")}


def _platform_probes(tree: ast.AST) -> list[str]:
    """`sys.platform` and `os.name` in any use (comparison, `startswith`, a constant built from them), also through
    `import sys as s` and `from sys import platform`."""
    nodes = list(ast.walk(tree))
    modules = {"sys": "sys", "os": "os"}  # local name -> module
    found = []
    for node in nodes:
        if isinstance(node, ast.Import):
            modules.update({
                a.asname: a.name for a in node.names if a.asname and a.name in {"sys", "os"}
            })
        elif isinstance(node, ast.ImportFrom) and node.level == 0:
            found += [
                f"line {node.lineno}: from {node.module} import {a.name}"
                for a in node.names
                if (node.module, a.name) in PROBES
            ]
    found += [
        f"line {node.lineno}: {node.value.id}.{node.attr}"
        for node in nodes
        if isinstance(node, ast.Attribute)
        and isinstance(node.value, ast.Name)
        and (modules.get(node.value.id), node.attr) in PROBES
    ]
    return found


def test_no_engine_module_outside_the_seam_asks_which_system_it_runs_on():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if SEAM not in path.parents
        and (hit := _platform_probes(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f"import WINDOWS or LINUX from core/platform/system.py: {found}"


@pytest.mark.parametrize(
    "source",
    [
        'sys.platform == "win32"',
        'os.name == "nt"',
        'sys.platform.startswith("win")',
        'IS_WIN = sys.platform == "win32"',
        "from sys import platform",
        "from os import name",
        "import sys as s\nx = s.platform",
        "import os as o\nx = o.name",
    ],
)
def test_the_platform_probe_guard_bites_on_a_violation(source: str):
    assert _platform_probes(ast.parse(source))


def test_the_platform_probe_guard_passes_the_flag():
    assert not _platform_probes(ast.parse("from memory_cli.core.platform.system import WINDOWS"))


# Policy branches that still read the flag outside the seam. The set may only shrink: a new decision on the
# operating system belongs in a `core/platform/` function (as `modes.has_mode` and `processes.parent_executable`
# did), and an importer that drops the flag leaves the set.
SYSTEM_IMPORTERS = {
    "commands/common.py",
    "core/config.py",
    "core/headless.py",
    "core/resources.py",
    "core/runner.py",
}


def _imports_system(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            if node.module == "memory_cli.core.platform.system":
                return True
            if node.module == "memory_cli.core.platform" and any(
                a.name == "system" for a in node.names
            ):
                return True
        elif isinstance(node, ast.Import) and any(
            a.name == "memory_cli.core.platform.system" for a in node.names
        ):
            return True
    return False


def test_modules_outside_the_seam_that_import_system_stay_within_the_shrinking_allowlist():
    found = {
        path.relative_to(PACKAGE).as_posix()
        for path in PACKAGE.rglob("*.py")
        if SEAM not in path.parents and _imports_system(ast.parse(path.read_text(encoding="utf-8")))
    }
    assert found <= SYSTEM_IMPORTERS, (
        f"move the platform decision into core/platform/ instead of importing system: {sorted(found - SYSTEM_IMPORTERS)}"
    )


@pytest.mark.parametrize(
    "source",
    [
        "from memory_cli.core.platform.system import WINDOWS",
        "from memory_cli.core.platform import system",
        "import memory_cli.core.platform.system",
    ],
)
def test_the_system_importer_guard_bites_on_every_import_form(source: str):
    assert _imports_system(ast.parse(source))
