"""Text the engine reads from a child process or writes to a log is UTF-8 on every system: the Windows default is
cp1252, which fails on bytes it cannot map. Ruff's PLW1514 covers `open` and `Path.read_text`; this covers the
calls it does not see. A text-mode write also states its newline: Windows writes CRLF otherwise, which the engine
refuses in a note and a merge reads as a conflict."""

import ast

from support.paths import PACKAGE

SPAWNERS = {"run", "Popen", "check_output", "check_call"}


def _missing_encoding(tree: ast.AST) -> list[int]:
    lines = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Attribute):
            continue
        keywords = {kw.arg for kw in node.keywords}
        text_child = (
            node.func.attr in SPAWNERS
            and "text" in keywords
            and any(
                kw.arg == "text" and isinstance(kw.value, ast.Constant) and kw.value.value
                for kw in node.keywords
            )
        )
        text_fdopen = (
            node.func.attr == "fdopen"
            and len(node.args) > 1
            and isinstance(node.args[1], ast.Constant)
            and "b" not in str(node.args[1].value)
        )
        if (text_child or text_fdopen) and "encoding" not in keywords:
            lines.append(node.lineno)
    return lines


def test_every_text_child_output_and_text_fdopen_states_utf8():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if (hit := _missing_encoding(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f'add encoding="utf-8": {found}'


def _mode(node: ast.Call, position: int) -> str | None:
    value = next((kw.value for kw in node.keywords if kw.arg == "mode"), None)
    if value is None and len(node.args) > position:
        value = node.args[position]
    return str(value.value) if isinstance(value, ast.Constant) else None


def _writes_text(node: ast.Call) -> bool:
    func = node.func
    name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
    if name == "write_text":
        return True
    # `os.fdopen(fd, mode)`, `open(file, mode)`, `Path.open(mode)`, `NamedTemporaryFile(mode)`
    first_mode = (
        0
        if name == "NamedTemporaryFile" or (isinstance(func, ast.Attribute) and name == "open")
        else 1
    )
    mode = _mode(node, first_mode) if name in {"open", "fdopen", "NamedTemporaryFile"} else None
    return mode is not None and "b" not in mode and any(c in mode for c in "wax")


def _text_writes_without_newline(tree: ast.AST) -> list[int]:
    return [
        node.lineno
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and _writes_text(node)
        and "newline" not in {kw.arg for kw in node.keywords}
    ]


def test_every_text_mode_write_states_lf_newlines():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if (hit := _text_writes_without_newline(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f'add newline="\\n": {found}'
