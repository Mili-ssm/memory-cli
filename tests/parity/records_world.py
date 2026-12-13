"""Helpers the record parity tests share: the Python side's record dict, and the Rust `__update` seam's runner."""

from __future__ import annotations

import dataclasses
import datetime
import json
import os
import re
import subprocess
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from memory_cli.core import frontmatter
from memory_cli.core.yaml_load import safe_load
from parity import corpus, yaml_canon

if TYPE_CHECKING:
    from pathlib import Path

LATER = corpus.LATER
NOW = "1796544000"  # 2026-12-06T08:00:00Z
YAML_ERROR = "YAMLError"
# libyaml's own errors, which the Rust side words as PyYAML does (`mem_core::yaml::pyyaml_error`); not cut
WORDED = ("ParserError: ", "ScannerError: ")
# Python words a bad ISO date differently from version to version (3.12 to 3.15): both sides are cut to the status.
DATE_ERROR = re.compile(r"^ValueError: (Invalid isoformat string.*|(year|month|day)\b.*)$")
DATE_ERROR_TEXT = "ValueError: not an ISO date"


def yaml_stage_failed(path: Path) -> bool:
    """The engine's own steps up to the YAML load fail with something other than the checks after it."""
    try:
        parts = frontmatter.split(path.read_bytes().decode("utf-8"))
        if parts is not None:
            safe_load(parts.head)
    except (UnicodeDecodeError, OSError):
        return False
    except Exception:  # ruff: ignore[blind-except] - any PyYAML failure, as `_parse` treats them
        return True
    return False


def memory_dict(memory: Any) -> dict[str, Any]:
    record = dataclasses.asdict(memory)
    for name in ("path", "from_repository"):
        del record[name]
    for key, value in record.items():
        if isinstance(value, datetime.date):
            record[key] = value.isoformat()
    record["observed"] = str(record["observed"])
    if memory.error and yaml_stage_failed(memory.path) and not memory.error.startswith(WORDED):
        record["error"] = YAML_ERROR
    return cut_date_error(record)


def cut_date_error(record: dict[str, Any]) -> dict[str, Any]:
    if record["error"] and DATE_ERROR.match(record["error"]):
        record["error"] = DATE_ERROR_TEXT
    return record


@dataclass
class Step:
    changes: dict[str, Any]
    log: str | None = None
    today: datetime.date = LATER


def steps_json(steps: list[Step]) -> str:
    return json.dumps([
        {
            "today": step.today.isoformat(),
            "log": step.log,
            "changes": [
                [key, None if value is None else yaml_canon.canonical(value)]
                for key, value in step.changes.items()
            ],
        }
        for step in steps
    ])


def rust_env(state: Path) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env.update(MEM_TEST_CLOCK="1", MEM_TEST_NOW=NOW, MEM_DATA=str(state), MEM_USAGE_LOG="0")
    return env


def run_rust(mem_binary: Path, file: Path, steps: list[Step], state: Path):
    return subprocess.run(
        [str(mem_binary), "__update", str(file)],
        input=steps_json(steps).encode(),
        capture_output=True,
        env=rust_env(state),
        check=False,
        timeout=60,
    )
