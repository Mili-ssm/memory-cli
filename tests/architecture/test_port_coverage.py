"""`scripts/port_coverage.py` reads a junit file: totals, failures grouped by command, the sorted passing ids."""

import importlib.util
import sys

from support.paths import ENGINE

_spec = importlib.util.spec_from_file_location(
    "port_coverage", ENGINE / "scripts" / "port_coverage.py"
)
assert _spec and _spec.loader
port_coverage = importlib.util.module_from_spec(_spec)
sys.modules["port_coverage"] = port_coverage
_spec.loader.exec_module(port_coverage)

JUNIT = """<testsuites><testsuite>
<testcase classname="commands.test_b" name="test_two"/>
<testcase classname="commands.test_a" name="test_one[x-y]"/>
<testcase classname="commands.test_a.TestK" name="test_in_class"/>
<testcase classname="commands.test_c" name="test_init"><failure message="boom">mem.main(['init', '/x'])</failure></testcase>
<testcase classname="commands.test_c" name="test_init_again"><failure message="a">args=["init", "/y"]</failure></testcase>
<testcase classname="commands.test_d" name="test_no_call"><error message="no argv here"/></testcase>
<testcase classname="commands.test_d" name="test_skip"><skipped message="s"/></testcase>
</testsuite></testsuites>"""


def test_totals_and_groups():
    cases = port_coverage.parse(JUNIT)
    out = port_coverage.report(cases)
    assert "total 7  passed 3  failed 3  skipped 1" in out
    assert "passed 50.0% of the 6 that ran" in out
    groups = out.split("failures by command (else test file):\n")[1].splitlines()
    assert groups == ["     2  mem init", "     1  commands/test_d.py"]


def test_passing_ids_are_sorted_pytest_node_ids():
    assert port_coverage.passing(port_coverage.parse(JUNIT)) == [
        "commands/test_a.py::TestK::test_in_class",
        "commands/test_a.py::test_one[x-y]",
        "commands/test_b.py::test_two",
    ]
