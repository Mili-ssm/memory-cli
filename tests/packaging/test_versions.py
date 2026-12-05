"""One version source: `pyproject.toml`. The Cargo workspace repeats it because cargo cannot read it, so they must agree."""

import tomllib

from support.paths import ENGINE


def _toml(relative: str) -> dict:
    return tomllib.loads((ENGINE / relative).read_text(encoding="utf-8"))


def test_the_cargo_version_equals_the_pyproject_version():
    python = _toml("pyproject.toml")["project"]["version"]
    cargo = _toml("rust/Cargo.toml")["workspace"]["package"]["version"]
    assert cargo == python, f"set `version` in rust/Cargo.toml to {python}"


def test_every_crate_takes_the_workspace_version():
    members = _toml("rust/Cargo.toml")["workspace"]["members"]
    assert members
    for member in members:
        package = _toml(f"rust/{member}/Cargo.toml")["package"]
        assert package["version"] == {"workspace": True}, member
