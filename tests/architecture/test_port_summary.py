"""`scripts/port_summary.py` renders per-OS coverage summaries: delta vs base, a missing OS, the largest gaps."""

import importlib.util
import json
import sys

from support.paths import ENGINE

_spec = importlib.util.spec_from_file_location(
    "port_summary", ENGINE / "scripts" / "port_summary.py"
)
assert _spec and _spec.loader
port_summary = importlib.util.module_from_spec(_spec)
sys.modules["port_summary"] = port_summary
_spec.loader.exec_module(port_summary)


def summary(native, passed, failures, complete=True):
    return {
        "native": native,
        "passed": passed,
        "percent": round(100 * passed / native, 2),
        "complete": complete,
        "warning": None if complete else "the shard set is incomplete: have [1] of 2",
        "failures": failures,
    }


def test_table_with_base_delta_missing_os_and_gaps(tmp_path):
    cur, base = tmp_path / "cur", tmp_path / "base"
    cur.mkdir()
    base.mkdir()
    (cur / "Linux.json").write_text(json.dumps(summary(10, 6, {"mem init": 3, "t.py": 1})))
    (cur / "macOS.json").write_text(json.dumps(summary(10, 5, {"mem init": 5}, complete=False)))
    (base / "Linux.json").write_text(json.dumps(summary(10, 7, {})))
    out = port_summary.render(
        port_summary.load([cur]), port_summary.load([base]), ["Linux", "macOS", "Windows"]
    )
    rows = out.splitlines()
    assert "| Linux | 10 | 6 | 60.0 | -10.0 |  |" in rows
    assert any(
        r.startswith("| macOS | 10 | 5 | n/a | n/a | the shard set is incomplete") for r in rows
    )
    assert any(r.startswith("| Windows | n/a") and "no summary" in r for r in rows)
    assert "| group | Linux | macOS |" in rows
    assert rows.index("| mem init | 3 | 5 |") < rows.index("| t.py | 1 | 0 |")


def test_without_base_the_delta_is_n_a():
    out = port_summary.render({"Linux": summary(4, 1, {})}, {}, ["Linux"])
    assert "| Linux | 4 | 1 | 25.0 | n/a |  |" in out.splitlines()


def test_an_incomplete_base_gives_no_delta():
    out = port_summary.render(
        {"Linux": summary(4, 2, {})}, {"Linux": summary(4, 1, {}, complete=False)}, ["Linux"]
    )
    assert (
        "| Linux | 4 | 2 | 50.0 | n/a | the base run's shard set is incomplete |"
        in out.splitlines()
    )
