"""`mem.py` only shrinks (ADR 0028, 0042): a task that moves code out of it lowers the ceiling."""

from support.paths import PACKAGE

MEM_PY = PACKAGE / "mem.py"
CEILING = 1180  # lines; the parser and the dispatch; it only goes down


def test_mem_py_stays_under_its_line_ceiling():
    lines = len(MEM_PY.read_text(encoding="utf-8").splitlines())
    assert lines <= CEILING, (
        f"mem.py grew to {lines} lines (ceiling {CEILING}): new code goes to a module, not mem.py"
    )
