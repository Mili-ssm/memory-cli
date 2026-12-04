"""Whether the tests run as root, which ignores file permissions; always False on Windows (no `geteuid`)."""

import os


def running_as_root() -> bool:
    geteuid = getattr(os, "geteuid", None)
    return geteuid is not None and geteuid() == 0
