"""Project links: which store project a git remote belongs to.

A link is the `link:` mapping in `store/projects/<slug>/mem-project.yaml`: `remotes` (normalized URLs),
`aliases`, an optional `name` and an optional `unlinked` date (a tombstone: the link no longer resolves; lookups
still return it and the caller decides). Pure except `read_links` and `write_link`; no git call here.

A remote is reduced to host and path before it is compared or stored, so a credential in a URL never reaches the
store, a return value or a problem string."""

from __future__ import annotations

import datetime
import fnmatch
import re
from dataclasses import dataclass
from typing import TYPE_CHECKING
from urllib.parse import urlsplit

import yaml

from memory_cli.core import safe_io
from memory_cli.core.yaml_load import safe_load
from memory_cli.memories.lifetimes import PROJECT_FILE, _read

if TYPE_CHECKING:
    from collections.abc import Sequence
    from pathlib import Path

PROJECTS_DIR = "projects"
LINK_REMOTES_FILE = "link-remotes"
_SCP_FORM = re.compile(
    r"^(?:[^@/:]+@)?([^/:@]{2,}):(?!//)(.+)$"
)  # user@host:path; one letter is a drive
_SLUG_CHARS = re.compile(r"[^a-z0-9-]")


@dataclass(frozen=True)
class Link:
    slug: str
    folder: Path
    remotes: tuple[str, ...]
    aliases: tuple[str, ...]
    name: str | None
    unlinked: datetime.date | None = None


def _host_and_path(url: str) -> tuple[str, str] | None:
    if "://" in url:
        try:
            parts = urlsplit(url)
            host = parts.hostname
        except ValueError:  # the message of urllib may quote the URL: never forwarded
            return None
        if parts.scheme.lower() == "file" or not host:
            return None
        return host, parts.path
    match = _SCP_FORM.match(url)
    return (match.group(1), match.group(2)) if match else None


def normalize_remote(url: str) -> str | None:
    """`host/path` in lower case: no scheme, user, password, token, port, `.git` or trailing slash; None when
    the text has no host and path (a local path, `file://`, empty)."""
    found = _host_and_path(url.strip())
    if found is None:
        return None
    host, path = found
    path = path.strip().strip("/")
    path = path.removesuffix(".git").strip("/")
    if not host or not path or "\\" in path:
        return None
    return f"{host}/{path}".lower()


def slug_from(remote: str | None, folder_name: str) -> str:
    """`<owner>-<repo>` of the normalized remote, else the folder name, else `project`; `[a-z0-9-]` only."""
    candidates = []
    if remote:
        candidates.append("-".join(remote.split("/")[-2:]))
    candidates.append(folder_name)
    for text in candidates:
        slug = _SLUG_CHARS.sub("", text.lower()).strip("-")
        if slug:
            return slug
    return "project"


def _strings(value: object) -> tuple[str, ...]:
    return tuple(item for item in value if isinstance(item, str)) if isinstance(value, list) else ()


def _link_of(slug: str, folder: Path, mapping: dict) -> Link:
    name = mapping.get("name")
    unlinked = mapping.get("unlinked")
    if isinstance(unlinked, datetime.datetime) or not isinstance(unlinked, datetime.date):
        unlinked = None
    return Link(
        slug,
        folder,
        _strings(mapping.get("remotes")),
        _strings(mapping.get("aliases")),
        name if isinstance(name, str) else None,
        unlinked,
    )


def _document(path: Path) -> tuple[dict | None, str | None]:
    """(the YAML mapping, a problem); a missing file is neither."""
    text, problem = _read(path)
    if text is None:
        return None, problem
    try:
        doc = safe_load(text)
    except Exception as error:  # ruff: ignore[blind-except] - any parser failure is one problem, never a crash
        return None, f"{path}: not valid YAML ({type(error).__name__})"
    if doc is None:
        return None, None
    if not isinstance(doc, dict):
        return None, f"{path}: the document must be a mapping"
    return doc, None


def read_links(store: Path) -> tuple[list[Link], list[str]]:
    """Every `store/projects/*/mem-project.yaml` with a `link:` mapping, by slug, and a problem per bad file."""
    links: list[Link] = []
    problems: list[str] = []
    root = store / PROJECTS_DIR
    try:
        folders = sorted(path for path in root.iterdir() if path.is_dir())
    except OSError:
        return links, problems
    for folder in folders:
        doc, problem = _document(folder / PROJECT_FILE)
        if problem:
            problems.append(problem)
        mapping = (doc or {}).get("link")
        if isinstance(mapping, dict):
            links.append(_link_of(folder.name, folder, mapping))
        elif mapping is not None:
            problems.append(f"{folder / PROJECT_FILE}: `link` must be a mapping")
    return links, problems


def find_by_remote(links: Sequence[Link], remote: str) -> Link | None:
    """The first link (slug order) that lists `remote`; an unlinked one too."""
    return next(
        (link for link in sorted(links, key=lambda x: x.slug) if remote in link.remotes), None
    )


def find_by_name(links: Sequence[Link], text: str) -> Link | None:
    """The link whose slug is `text`, else the first whose alias is, ignoring case."""
    wanted = text.strip().lower()
    ordered = sorted(links, key=lambda x: x.slug)
    by_slug = next((link for link in ordered if link.slug.lower() == wanted), None)
    if by_slug is not None:
        return by_slug
    return next(
        (link for link in ordered if wanted in (alias.lower() for alias in link.aliases)), None
    )


def write_link(folder: Path, link: Link) -> None:
    """Set the `link:` key of `folder/mem-project.yaml`; other keys stay (comments do not survive a rewrite)."""
    path = folder / PROJECT_FILE
    doc, problem = _document(path)
    if problem:
        raise ValueError(problem)
    mapping: dict[str, object] = {"remotes": list(link.remotes), "aliases": list(link.aliases)}
    if link.name is not None:
        mapping["name"] = link.name
    if link.unlinked is not None:
        mapping["unlinked"] = link.unlinked
    text = yaml.safe_dump(
        {**(doc or {}), "link": mapping}, sort_keys=False, allow_unicode=True, width=10**6
    )
    safe_io.replace_file(path, text.encode("utf-8"))


def matches_pattern(remote: str, patterns: Sequence[str]) -> bool:
    """`fnmatch` over a normalized remote, ignoring case: blank and `#` lines are skipped, a `!` line excludes;
    true when a plain line matches and no `!` line does."""
    included = False
    for raw in patterns:
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        negated = line.startswith("!")
        if fnmatch.fnmatchcase(remote.lower(), (line[1:] if negated else line).lower()):
            if negated:
                return False
            included = True
    return included
