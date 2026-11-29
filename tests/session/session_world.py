import datetime
import io
from pathlib import Path

import pytest
from memory_cli import mem

TODAY = datetime.date(2026, 11, 17)


def write(  # ruff: ignore[too-many-arguments]
    folder: Path,
    handle: str,
    claim: str,
    *,
    observed=1,
    created="2026-11-01",
    status="active",
    kind="lesson",
):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{handle}.md").write_text(
        f"---\nkind: {kind}\nclaim: {claim}\ncreated: {created}\nobserved: {observed}\nstatus: {status}\n---\n",
        encoding="utf-8",
    )


@pytest.fixture
def proj(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    monkeypatch.setenv("MEM_PROJECT", str(root))
    return root / ".memory"


def hook_run(monkeypatch, tmp_path, stdin, argv=("session-index", "--hook")):
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    monkeypatch.setattr("sys.stdin", io.StringIO(stdin))
    return mem.main(list(argv))
