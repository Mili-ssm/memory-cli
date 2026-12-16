"""The tables under `rust/mem-core/src/py/html_text/data` come from CPython: the entities of any version this project
runs on (they have not changed), the codec names of Python 3.12 only (3.15 adds codecs)."""

import importlib.util
import sys

from support.paths import ENGINE

_spec = importlib.util.spec_from_file_location(
    "gen_html_text_data", ENGINE / "scripts" / "gen_html_text_data.py"
)
assert _spec and _spec.loader
gen = importlib.util.module_from_spec(_spec)
sys.modules["gen_html_text_data"] = gen
_spec.loader.exec_module(gen)


def test_the_committed_tables_match_cpython() -> None:
    stale = [
        path.name for path, text in gen.files().items() if path.read_text(encoding="utf-8") != text
    ]
    assert not stale, "run uv run --python 3.12 --no-project python scripts/gen_html_text_data.py"
