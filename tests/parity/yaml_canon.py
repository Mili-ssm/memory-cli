"""The canonical JSON of what PyYAML loads, in the shape `mem_core::yaml::to_json` prints (see its module doc).

`load(text, profile)` runs the engine's own loaders: `safe` is `core.yaml_load.safe_load` (CSafeLoader), `hub` is
`notes.note.load_yaml` (HubLoader). A text the loader refuses gives `ERROR`.
"""

from __future__ import annotations

import datetime
import math
import struct
from typing import TYPE_CHECKING, Any

from memory_cli.core.yaml_load import safe_load
from memory_cli.notes.note import load_yaml

if TYPE_CHECKING:
    from collections.abc import Callable

ERROR = "error"
PROFILES = {"safe": safe_load, "hub": load_yaml}
_NAN_BITS = "7ff8000000000000"


def _float(value: float) -> list[Any]:
    return ["float", _NAN_BITS if math.isnan(value) else struct.pack(">d", value).hex()]


def _datetime(value: datetime.datetime) -> list[Any]:
    offset = value.utcoffset()
    naive = value.replace(tzinfo=None).isoformat(timespec="microseconds")
    return ["datetime", naive, None if offset is None else int(offset.total_seconds())]


# In order: `bool` is an `int` and `datetime` a `date`. isinstance, not exact types: the test clock subclasses `date`.
_SCALARS: list[tuple[type, Callable[[Any], list[Any]]]] = [
    (type(None), lambda _: ["null"]),
    (bool, lambda v: ["bool", v]),
    (int, lambda v: ["int", str(v)]),
    (float, _float),
    (str, lambda v: ["str", v]),
    (datetime.datetime, _datetime),
    (datetime.date, lambda v: ["date", v.isoformat()]),
]


def canonical(value: Any) -> list[Any]:
    """`value` as `[tag, payload...]`, JSON-compatible; a type the loaders never build raises TypeError."""
    for kind, convert in _SCALARS:
        if isinstance(value, kind):
            return convert(value)
    if isinstance(value, list):
        return ["list", [canonical(item) for item in value]]
    if isinstance(value, dict):
        return ["map", [[canonical(k), canonical(v)] for k, v in value.items()]]
    raise TypeError(type(value).__name__)


def load(text: str, profile: str) -> list[Any] | str:
    """The canonical value PyYAML builds from `text`, or `ERROR` (any exception, as the engine treats them alike)."""
    try:
        return canonical(PROFILES[profile](text))
    except Exception:  # ruff: ignore[blind-except] - PyYAML raises YAMLError, ValueError, RecursionError, ...
        return ERROR
