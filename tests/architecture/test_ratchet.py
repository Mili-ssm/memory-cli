"""`scripts/ratchet.py` compares this run's junit with the base branch's passing ids."""

import importlib.util
import sys
from pathlib import Path

import pytest
from support.paths import ENGINE

sys.path.insert(0, str(ENGINE / "scripts"))  # the script imports its sibling `port_coverage`
_spec = importlib.util.spec_from_file_location("ratchet", ENGINE / "scripts" / "ratchet.py")
assert _spec and _spec.loader
ratchet = importlib.util.module_from_spec(_spec)
sys.modules["ratchet"] = ratchet
_spec.loader.exec_module(ratchet)


def junit(outcomes: dict[str, str], mode: str = "rust-only") -> str:
    """`outcomes`: `module::test` -> passed | failed | skipped; module `a` means classname `commands.test_a`."""
    cases = []
    for node, outcome in outcomes.items():
        module, name = node.split("::")
        body = {
            "passed": "",
            "failed": "<failure message='x'>t</failure>",
            "skipped": "<skipped/>",
        }[outcome]
        cases.append(
            f'<testcase classname="commands.test_{module}" name="{name}">{body}</testcase>'
        )
    return (
        f'<testsuites><testsuite><properties><property name="mem_impl" value="{mode}"/>'
        f'<property name="shard" value="1/1"/></properties>{"".join(cases)}</testsuite></testsuites>'
    )


COLLECTION_ERROR = (
    '<testcase classname="" name="commands/test_a"><error message="collection failure">'
    "ImportError</error></testcase>"
)


def with_collection_error(xml: str) -> str:
    return xml.replace("</testsuite>", COLLECTION_ERROR + "</testsuite>")


def ids(*names: str) -> str:
    return "".join(f"commands/test_{n.split('::')[0]}.py::{n.split('::')[1]}\n" for n in names)


@pytest.fixture
def run(tmp_path: Path, capsys: pytest.CaptureFixture[str]):
    def go(
        baseline: dict[str, str],
        outcomes: dict[str, str],
        flaky: str | None = None,
        extra: list[str] | None = None,
    ):
        args = ["--junit"]
        xmls: list[str] = [junit(outcomes), *(extra or [])]
        for i, xml in enumerate(xmls):
            (tmp_path / f"j{i}.xml").write_text(xml)
            args.append(str(tmp_path / f"j{i}.xml"))
        args.append("--baseline")
        for name, text in baseline.items():
            (tmp_path / name).write_text(text)
            args.append(str(tmp_path / name))
        if flaky is not None:
            (tmp_path / "flaky.txt").write_text(flaky)
            args += ["--flaky", str(tmp_path / "flaky.txt")]
        args += ["--regressions-out", str(tmp_path / "reg.txt")]
        code = ratchet.main(args)
        reg = (tmp_path / "reg.txt").read_text().split()
        return code, reg, capsys.readouterr().out

    return go


def test_a_baseline_test_that_fails_is_a_regression(run):
    code, reg, out = run({"b1.txt": ids("a::t1", "a::t2")}, {"a::t1": "passed", "a::t2": "failed"})
    assert code == 1
    assert reg == ["commands/test_a.py::t2"]
    assert "0 newly green, 1 regressions" in out


def test_a_skipped_baseline_test_is_a_regression(run):
    code, reg, _ = run({"b1.txt": ids("a::t1")}, {"a::t1": "skipped"})
    assert (code, reg) == (1, ["commands/test_a.py::t1"])


def test_a_flaky_id_is_excused_with_a_trailing_comment(run):
    flaky = "# header\n\ncommands/test_a.py::t2  # times out on Windows\n"
    code, reg, _ = run({"b1.txt": ids("a::t2")}, {"a::t2": "failed"}, flaky=flaky)
    assert (code, reg) == (0, [])


def test_a_baseline_id_may_hold_spaces_and_hash_signs(run):
    node = "t[a #b]"
    code, reg, _ = run({"b1.txt": ids(f"a::{node}")}, {f"a::{node}": "passed"})
    assert (code, reg) == (0, [])


def test_newly_green_tests_are_counted(run):
    code, _, out = run(
        {"b1.txt": ids("a::t1")}, {"a::t1": "passed", "a::t2": "passed", "a::t3": "failed"}
    )
    assert code == 0
    assert "+1 newly green, 0 regressions" in out  # t2 only: t1 was already green


def test_a_baseline_id_this_run_did_not_collect_is_ignored(run):
    code, reg, out = run({"b1.txt": ids("a::t1", "b::gone")}, {"a::t1": "passed"})
    assert (code, reg) == (0, [])
    assert "1 not collected" in out


def test_shard_baselines_are_unioned(run):
    code, reg, _ = run(
        {"b1.txt": ids("a::t1"), "b2.txt": ids("b::t2")}, {"a::t1": "passed", "b::t2": "failed"}
    )
    assert (code, reg) == (1, ["commands/test_b.py::t2"])


def test_no_baseline_passes_with_a_notice(run):
    code, reg, out = run({"b1.txt": ""}, {"a::t1": "failed"})
    assert (code, reg) == (0, [])
    assert "::notice::No ratchet baseline" in out


def test_a_rerun_that_passes_clears_the_regression(run):
    code, reg, _ = run(
        {"b1.txt": ids("a::t1")}, {"a::t1": "failed"}, extra=[junit({"a::t1": "passed"})]
    )
    assert (code, reg) == (0, [])


def test_a_run_that_is_not_rust_only_is_refused(tmp_path: Path):
    (tmp_path / "j.xml").write_text(junit({"a::t1": "passed"}, mode="fallback"))
    (tmp_path / "b.txt").write_text(ids("a::t1"))
    code = ratchet.main(["--junit", str(tmp_path / "j.xml"), "--baseline", str(tmp_path / "b.txt")])
    assert code == 2


def test_a_collection_error_fails_even_when_every_collected_test_passes(run):
    xml = with_collection_error(junit({"b::t1": "passed"}))
    code, reg, out = run({"b1.txt": ids("a::t1")}, {"b::t1": "passed"}, extra=[xml])
    assert (code, reg) == (
        1,
        [],
    )  # a::t1 is no longer collected, so it is not a regression by itself
    assert "Collection errors" in out
    assert "`commands/test_a`" in out


def test_a_collection_error_fails_the_collecting_step_despite_no_fail(tmp_path: Path):
    (tmp_path / "j.xml").write_text(with_collection_error(junit({"b::t1": "passed"})))
    (tmp_path / "b.txt").write_text(ids("a::t1"))
    args = ["--junit", str(tmp_path / "j.xml"), "--baseline", str(tmp_path / "b.txt"), "--no-fail"]
    assert ratchet.main(args) == 1


def test_baseline_ids_missing_from_a_file_that_ran_are_listed_not_failed(run):
    code, reg, out = run(
        {"b1.txt": ids("a::t1", "a::renamed", "b::elsewhere")}, {"a::t1": "passed"}
    )
    assert (code, reg) == (0, [])
    assert "1 baseline ids missing from test files that did run" in out
    assert "`commands/test_a.py::renamed`" in out
    assert "elsewhere" not in out
