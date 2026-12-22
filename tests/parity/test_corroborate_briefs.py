"""The brief templates the Rust binary embeds are the constants of `corroborate/run.py`."""

from pathlib import Path

import pytest
from memory_cli.corroborate import run

BRIEFS = Path(__file__).resolve().parents[2] / "rust/mem/src/driver/corroborate/briefs"


@pytest.mark.parametrize(
    ("name", "brief"),
    [
        ("propose", run.PROPOSE_BRIEF),
        ("verify", run.VERIFY_BRIEF),
        ("fill", run.FILL_BRIEF),
        ("check", run.CHECK_BRIEF),
        ("reword", run.REWORD_BRIEF),
        ("digest", run.DIGEST_BRIEF),
        ("digest-check", run.DIGEST_CHECK_BRIEF),
    ],
)
def test_the_embedded_brief_is_the_python_constant(name, brief):
    assert (BRIEFS / f"{name}.md").read_text(encoding="utf-8") == brief
