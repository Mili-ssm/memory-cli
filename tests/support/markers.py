"""Markers shared by the suites that run the real `uv`."""

import shutil

import pytest

needs_uv = pytest.mark.skipif(shutil.which("uv") is None, reason="uv is not installed")
