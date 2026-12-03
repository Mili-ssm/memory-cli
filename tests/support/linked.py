"""A project linked to the store by hand: a git repository with a remote, and `projects/<slug>/` in the store."""

import subprocess
from pathlib import Path

from memory_cli.memories import locations, project_links

REMOTE = "github.com/acme/linked"


def git(cwd: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(cwd), *args], check=True, capture_output=True)


def linked_project(tmp_path: Path, monkeypatch, slug: str = "linked") -> tuple[Path, Path, Path]:
    """(project, linked folder, store): MEM_PROJECT and MEM_STORE point at them; the resolver cache is dropped."""
    store = tmp_path / "store"
    store.mkdir()
    (store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    folder = store / "projects" / slug
    folder.mkdir(parents=True)
    project_links.write_link(folder, project_links.Link(slug, folder, (REMOTE,), (), None))
    project = tmp_path / "work" / "linked-repo"
    project.mkdir(parents=True)
    git(project, "init", "-q")
    git(project, "remote", "add", "origin", f"https://{REMOTE}.git")
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.setenv("MEM_STORE", str(store))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    locations.forget_resolution()
    return project, folder, store
