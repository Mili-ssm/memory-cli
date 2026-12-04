"""Text the engine reads from a child process or writes to a log is UTF-8 on every system: the Windows default is
cp1252, which fails on bytes it cannot map. Ruff's PLW1514 covers `open` and `Path.read_text`; this covers the
calls it does not see. A text-mode write also states its newline: Windows writes CRLF otherwise, which the engine
refuses in a note and a merge reads as a conflict. The constant is the constant LF string: `None` and `os.linesep` write CRLF on
Windows. No site needs `""` (untranslated), which writes the same bytes."""

import ast

import pytest
from support.paths import PACKAGE

SPAWNERS = {"run", "Popen", "check_output", "check_call"}


def _is_false(value: ast.expr) -> bool:
    return isinstance(value, ast.Constant) and value.value is False


def _missing_encoding(tree: ast.AST) -> list[int]:
    """A spawner whose `text=` or `universal_newlines=` is anything but the constant `False`, a text `fdopen`, a
    `read_text` or a text-mode `open` for reading, each without `encoding=`."""
    lines = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")
        keywords = {kw.arg for kw in node.keywords}
        text_child = name in SPAWNERS and any(
            kw.arg in {"text", "universal_newlines"} and not _is_false(kw.value)
            for kw in node.keywords
        )
        text_fdopen = (
            name == "fdopen"
            and len(node.args) > 1
            and isinstance(node.args[1], ast.Constant)
            and "b" not in str(node.args[1].value)
        )
        text_read = name == "read_text" or (name == "open" and _opens_text(node))
        if (text_child or text_fdopen or text_read) and "encoding" not in keywords:
            lines.append(node.lineno)
    return lines


def _opens_text(node: ast.Call) -> bool:
    """`open(file[, mode])` or `Path.open([mode])` with no mode or a constant one without `b`; `os.open` and the
    other `.open` that takes flags or a path are not text opens."""
    func = node.func
    if isinstance(func, ast.Attribute):
        if isinstance(func.value, ast.Name) and func.value.id in {"os", "files"}:
            return False
        if node.args and not isinstance(node.args[0], ast.Constant):
            return False
        mode = _mode(node, 0)
    else:
        mode = _mode(node, 1)
    return mode is None or "b" not in mode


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
        and not any(
            kw.arg == "newline" and isinstance(kw.value, ast.Constant) and kw.value.value == "\n"
            for kw in node.keywords
        )
    ]


def test_every_text_mode_write_states_lf_newlines():
    found = {
        path.relative_to(PACKAGE).as_posix(): hit
        for path in sorted(PACKAGE.rglob("*.py"))
        if (hit := _text_writes_without_newline(ast.parse(path.read_text(encoding="utf-8"))))
    }
    assert not found, f'add the constant newline="\\n": {found}'


@pytest.mark.parametrize(
    ("snippet", "flagged"),
    [
        ('subprocess.run(c, text=True, encoding="utf-8")', False),
        ("subprocess.run(c, text=False)", False),
        ("subprocess.run(c)", False),
        ("subprocess.run(c, text=True)", True),
        ("subprocess.run(c, text=t)", True),
        ("subprocess.run(c, universal_newlines=True)", True),
        ('p.read_text(encoding="utf-8")', False),
        ("p.read_text()", True),
        ('open(f, "rb")', False),
        ("open(f)", True),
        ('p.open("r")', True),
        ('os.fdopen(fd, "w")', True),
    ],
)
def test_missing_encoding_checker(snippet, flagged):
    assert bool(_missing_encoding(ast.parse(snippet))) is flagged


@pytest.mark.parametrize(
    ("snippet", "flagged"),
    [
        ('p.write_text(x, encoding="utf-8", newline="\\n")', False),
        ('p.write_bytes(x); open(f, "rb")', False),
        ('p.write_text(x, encoding="utf-8")', True),
        ('p.write_text(x, encoding="utf-8", newline=None)', True),
        ('p.write_text(x, encoding="utf-8", newline=os.linesep)', True),
        ('p.write_text(x, encoding="utf-8", newline="")', True),
        ('open(f, "w", encoding="utf-8", newline="\\n")', False),
        ('open(f, "a", encoding="utf-8")', True),
    ],
)
def test_newline_checker(snippet, flagged):
    assert bool(_text_writes_without_newline(ast.parse(snippet))) is flagged
