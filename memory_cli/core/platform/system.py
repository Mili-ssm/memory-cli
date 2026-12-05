"""The one place that asks which operating system runs the engine (`tests/architecture/test_platform_boundary.py`
forbids `sys.platform` and `os.name` comparisons elsewhere). Tests flip the flag where a module imports it
(`monkeypatch.setattr(module, "WINDOWS", True)`) to drive both branches."""

import sys
from typing import Final

WINDOWS: Final = sys.platform == "win32"
LINUX: Final = sys.platform == "linux"
