"""Helpers of the `fetch-sources` parity tests: the hub, its notes and pages, and the fake `pdftotext`."""

from __future__ import annotations

import os
import shutil
import stat
import sys
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")

A = "literature/computing/2017-vaswani-attention.md"

B = "literature/computing/2020-lee-b.md"

SOURCES = ".sources"

A_FOLDER = f"{SOURCES}/2017-vaswani-attention"

B_FOLDER = f"{SOURCES}/2020-lee-b"

PDF = b"%PDF-1.4 fake"

SHORT_PAGE = "<html><body><p>tiny</p></body></html>"

LONG_PAGE = "<html><head><title>T</title></head><body><p>" + "word " * 250 + "</p></body></html>"

# a charset Python decodes and the port does not (multibyte CJK): `--text-only` over it is Python's
SHIFT_JIS_PAGE = (
    '<html><head><meta charset="shift_jis"></head><body><p>' + "word " * 250 + "</p></body></html>"
)

NO_TOOL = "no-tool"

POSIX_ONLY = pytest.mark.skipif(sys.platform == "win32", reason="a POSIX shell script and symlinks")


def put(root: Path, rel: str, data: bytes | str = b"") -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode("utf-8"))
    return path


def literature(root: Path, rel: str, url: str | None) -> None:
    """A literature note whose `url` line is the given YAML scalar text (`None`: no such field)."""
    line = "" if url is None else f"url: {url}\n"
    put(
        root,
        rel,
        f"---\ntitle: T\nauthors: [Lee]\nyear: 2020\nkind: web\n{line}topics: [llm]\nadded: 2026-11-07\n---\n",
    )


FAKE_HEADER = '#!/bin/sh\nprintf "%s\\n" "$@" >> "$FAKE_LOG"\n'

# `pdftotext -q -enc UTF-8 PDF TEXT`: $4 is the PDF, $5 the text file.
FAKES = {
    "ok": FAKE_HEADER + 'printf "%s\\n" "alpha beta gamma delta" > "$5"\n',
    "names-its-pdf": FAKE_HEADER + 'printf "%s here\\n" "$(basename "$4")" > "$5"\n',
    "empty-text": FAKE_HEADER + ': > "$5"\n',
    "exit-3": FAKE_HEADER + 'echo partial > "$5"\nexit 3\n',
    "exit-1-without-a-file": FAKE_HEADER + "exit 1\n",
    "killed": FAKE_HEADER + 'echo partial > "$5"\nkill -9 $$\n',
    "writes-nothing": FAKE_HEADER + "exit 0\n",
    "bad-shebang": "#!/nonexistent/interpreter\n",
    "text-is-a-folder": FAKE_HEADER + 'mkdir "$5"\n',
    "folder-where-it-fails": FAKE_HEADER + 'mkdir "$5"\nexit 2\n',
}


def hub(base: Path, mutate: Callable[[Path], object]) -> Path:
    root = base / "hub"
    shutil.copytree(FIXTURE, root)
    shutil.copytree(PACKAGE / "templates", root / "templates")
    (root / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8", newline="\n")
    mutate(root)
    return root


def tree(base: Path) -> list[tuple[str, str, bytes | str | None]]:
    """Every file, folder and link below the hub `base`, links not followed; the folder above it is made `<base>`."""
    outer = str(base.parent)
    found: list[tuple[str, str, bytes | str | None]] = []
    for folder, names, filenames in os.walk(base):
        for name in sorted(names + filenames):
            path = Path(folder) / name
            rel = path.relative_to(base).as_posix()
            if path.is_symlink():
                found.append((rel, "link", os.readlink(path).replace(outer, "<base>")))
            elif path.is_dir():
                found.append((rel, "folder", None))
            else:
                found.append((rel, "file", path.read_bytes().replace(outer.encode(), b"<base>")))
    return sorted(found)


def fake_tool(base: Path, kind: str) -> dict[str, str]:
    """PATH with a fake `pdftotext` first (`NO_TOOL`: a PATH with no `pdftotext` at all), and where it logs."""
    folder = base / "tools"
    folder.mkdir(parents=True)
    if kind == NO_TOOL:
        return {"PATH": str(folder)}
    tool = folder / "pdftotext"
    tool.write_text(FAKES[kind], encoding="utf-8", newline="\n")
    tool.chmod(tool.stat().st_mode | stat.S_IXUSR)
    return {"PATH": f"{folder}{os.pathsep}{os.environ['PATH']}", "FAKE_LOG": str(base / "fake.log")}


def fake_log(base: Path) -> str:
    log = base / "fake.log"
    return log.read_text("utf-8").replace(str(base), "<base>") if log.is_file() else ""
