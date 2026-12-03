"""A store with a local bare repository as its remote, and the `push` config file that lists it (no network)."""

import os
import subprocess
from pathlib import Path

REAL_RUN = subprocess.run


def git(cwd: Path, *args: str) -> str:
    return REAL_RUN(
        ["git", "-C", str(cwd), *args], check=True, capture_output=True, text=True
    ).stdout


def add_remote(store: Path, remote: Path, *, track: bool = True) -> Path:
    """Make `remote` a bare repository, add it as `origin` and push the store's branch there by hand."""
    REAL_RUN(["git", "init", "--bare", "-q", str(remote)], check=True, capture_output=True)
    git(store, "remote", "add", "origin", str(remote))
    if track:
        git(store, "push", "-q", "-u", "origin", "HEAD")
    return remote


def head(repo: Path) -> str:
    return git(repo, "rev-parse", "HEAD").strip()


def list_store(env: dict[str, str] | os._Environ[str], *lines: str) -> None:
    """Write the `push` config file of the test's config folder (`XDG_CONFIG_HOME`)."""
    path = Path(env["XDG_CONFIG_HOME"]) / "agent-memory" / "push"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def clone(remote: Path, to: Path) -> Path:
    """A second working copy of `remote` with a local identity, as `store_history.commit.init` gives a store."""
    REAL_RUN(["git", "clone", "-q", str(remote), str(to)], check=True, capture_output=True)
    git(to, "config", "user.name", "mem")
    git(to, "config", "user.email", "mem@localhost")
    return to
