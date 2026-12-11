"""`scripts/port_coverage.py` reads a junit file: totals, failures grouped by command, the sorted passing ids."""

import importlib.util
import json
import sys
import xml.etree.ElementTree as ET

from support.paths import ENGINE

_spec = importlib.util.spec_from_file_location(
    "port_coverage", ENGINE / "scripts" / "port_coverage.py"
)
assert _spec and _spec.loader
port_coverage = importlib.util.module_from_spec(_spec)
sys.modules["port_coverage"] = port_coverage
_spec.loader.exec_module(port_coverage)


def junit(body: str, mode: str = "rust-only", shard: str = "1/1") -> str:
    return (
        f'<testsuites><testsuite><properties><property name="mem_impl" value="{mode}"/>'
        f'<property name="shard" value="{shard}"/></properties>{body}</testsuite></testsuites>'
    )


def started(rust: int, python: int = 0) -> str:
    return (
        f'<properties><property name="rust_starts" value="{rust}"/>'
        f'<property name="python_starts" value="{python}"/></properties>'  # once per name: `tests/conftest.py`
    )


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
    cases = port_coverage.parse(JUNIT).cases
    out = port_coverage.report(cases)
    assert "total 7  passed 3  failed 3  skipped 1" in out
    assert "passed 50.0% of the 6 that ran" in out
    groups = out.split("failures by command (else test file):\n")[1].splitlines()
    assert groups == ["     2  mem init", "     1  commands/test_d.py"]


def test_passing_ids_are_sorted_pytest_node_ids():
    assert port_coverage.passing(port_coverage.parse(JUNIT).cases) == [
        "commands/test_a.py::TestK::test_in_class",
        "commands/test_a.py::test_one[x-y]",
        "commands/test_b.py::test_two",
    ]


def test_a_class_not_named_test_stays_a_class_in_the_node_id():
    assert port_coverage.node_id("commands.test_a.Checks.Inner", "test_x") == (
        "commands/test_a.py::Checks::Inner::test_x"
    )


def test_a_test_carries_one_entry_per_start_counter():
    """The harness records the sum at teardown, so the junit case holds each counter once (not per phase)."""
    case = ET.fromstring(f'<testcase name="t">{started(2, 1)}</testcase>')
    names = [p.get("name", "") for p in case.iter("property")]
    assert sorted(names) == ["python_starts", "rust_starts"]
    parsed = port_coverage.parse(
        junit(f'<testcase classname="a.test_a" name="t">{started(2, 1)}</testcase>')
    )
    assert (parsed.cases[0].rust_starts, parsed.cases[0].python_starts) == (2, 1)


def test_headline_counts_only_tests_that_started_the_rust_binary():
    body = (
        f'<testcase classname="a.test_a" name="ok">{started(2)}</testcase>'
        f'<testcase classname="a.test_a" name="ok_with_python">{started(1, 1)}</testcase>'
        f'<testcase classname="a.test_a" name="bad">{started(1)}<failure message="m">mem.main([\'x\'])</failure></testcase>'
        f'<testcase classname="a.test_a" name="no_process">{started(0)}</testcase>'
        '<testcase classname="a.test_a" name="unrecorded"/>'
    )
    run = port_coverage.parse(junit(body))
    assert (run.mode, run.shard) == ("rust-only", "1/1")
    out = port_coverage.report(run.cases)
    assert out.startswith("HEADLINE: 66.7% of the 3 tests that started the Rust binary passed")
    assert "1 of them also started a Python" in out
    assert "total 5  passed 4  failed 1  skipped 0" in out


def test_a_setup_error_after_a_rust_start_is_a_native_failure():
    body = (
        f'<testcase classname="a.test_a" name="ok">{started(1)}</testcase>'
        f'<testcase classname="a.test_a" name="fixture">{started(1)}<error message="init handed over"/></testcase>'
    )
    out = port_coverage.report(port_coverage.parse(junit(body)).cases)
    assert out.startswith("HEADLINE: 50.0% of the 2 tests that started the Rust binary passed")


def test_a_report_of_another_mode_is_refused(tmp_path, capsys):
    xml = tmp_path / "r.xml"
    xml.write_text(junit("", mode="rust"), encoding="utf-8")
    assert port_coverage.main([str(xml)]) == 2
    assert "not rust-only" in capsys.readouterr().err


def test_shards_merge_and_an_incomplete_set_warns(tmp_path, capsys):
    one, two = tmp_path / "1.xml", tmp_path / "2.xml"
    one.write_text(
        junit(f'<testcase classname="a.test_a" name="x">{started(1)}</testcase>', shard="1/2"),
        encoding="utf-8",
    )
    two.write_text(
        junit(f'<testcase classname="a.test_b" name="y">{started(1)}</testcase>', shard="2/2"),
        encoding="utf-8",
    )
    passing = tmp_path / "p.txt"
    assert port_coverage.main([str(one), str(two), "--passing", str(passing)]) == 0
    captured = capsys.readouterr()
    assert "2 tests that started" in captured.out and "warning" not in captured.err
    assert passing.read_text(encoding="utf-8") == "a/test_a.py::x\na/test_b.py::y\n"
    assert port_coverage.main([str(one)]) == 0
    assert "shard set is incomplete" in capsys.readouterr().err


def test_json_summary_holds_the_headline_and_failures_by_group(tmp_path):
    body = (
        f'<testcase classname="a.test_a" name="ok">{started(1)}</testcase>'
        f'<testcase classname="a.test_a" name="bad">{started(1)}<failure message="m">mem.main([\'init\'])</failure></testcase>'
        f'<testcase classname="a.test_a" name="none">{started(0)}<failure message="m">x</failure></testcase>'
    )
    xml, out = tmp_path / "r.xml", tmp_path / "o.json"
    xml.write_text(junit(body, shard="1/2"), encoding="utf-8")
    assert port_coverage.main([str(xml), "--json", str(out)]) == 0
    data = json.loads(out.read_text(encoding="utf-8"))
    assert (data["native"], data["passed"], data["percent"]) == (2, 1, 50.0)
    assert data["complete"] is False and "incomplete" in data["warning"]
    assert data["failures"] == {"a/test_a.py": 1, "mem init": 1}


def kinds(*names: str) -> str:
    return f'<properties><property name="handover_kinds" value="{",".join(names)}"/></properties>'


def test_failures_are_also_grouped_by_the_kind_of_hand_over_they_saw():
    def failed(name: str, *seen: str) -> str:
        return (
            f'<testcase classname="a.test_a" name="{name}">{started(1)}{kinds(*seen)}'
            "<failure message=\"m\">mem.main(['x'])</failure></testcase>"
        )

    body = (
        failed("a", "unported")
        + failed("b", "byte-exact", "unported")  # the most telling kind wins; a test counts once
        + failed("c", "byte-exact")
        + failed("d", "unclassified", "byte-exact")
        + failed("e")
        + f'<testcase classname="a.test_a" name="ok">{started(1)}{kinds("unported")}</testcase>'
    )
    cases = port_coverage.parse(junit(body)).cases
    assert port_coverage.summary(cases, None)["handover_kinds"] == {
        "unported": 2,
        "unclassified": 1,
        "byte-exact": 1,
        "none": 1,
    }
    out = port_coverage.report(cases)
    assert out.split("failures by hand-over kind:\n")[1].split("\n\n")[0].splitlines() == [
        "     2  unported",
        "     1  unclassified",
        "     1  byte-exact",
        "     1  none",
    ]
    assert port_coverage.summary(cases, None)["failures"] == {
        "mem x": 5
    }  # the old grouping is unchanged


def test_a_report_without_kinds_counts_every_failure_as_none():
    cases = port_coverage.parse(JUNIT).cases
    assert port_coverage.summary(cases, None)["handover_kinds"]["none"] == 3
