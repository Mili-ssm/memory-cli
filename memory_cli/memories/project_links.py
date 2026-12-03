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
from memory_cli.core.config import PROJECTS_DIR
from memory_cli.core.yaml_load import safe_load
from memory_cli.memories.project_file import MAX_BYTES, PROJECT_FILE, read_small_file

if TYPE_CHECKING:
    from collections.abc import Sequence
    from pathlib import Path

LINK_REMOTES_FILE = "link-remotes"
_SCP_FORM = re.compile(
    r"^(?:[^@/:]+@)?([^/:@]{2,}):(?!//)(.+)$"
)  # user@host:path; one letter is a drive
_SLUG_CHARS = re.compile(r"[^a-z0-9-]")
_SLUG_MAX = 60
_HOST = re.compile(r"^(?:[a-z0-9-]+(?:\.[a-z0-9-]+)+|localhost)$")
_SEGMENT = re.compile(r"^[a-z0-9._~-]+$")
UNLINKED_INVALID = (
    datetime.date.min
)  # an `unlinked` value that is no date: the link still does not resolve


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
    the text has no host and path (a local path, `file://`, empty) or the result is not a plain dotted host with
    `[a-z0-9._~-]` path segments: it fails closed, because a wrong identity reaches the synced store."""
    found = _host_and_path(url.strip())
    if found is None:
        return None
    host, path = found
    host = host.lower()
    path = path.strip().lower().strip("/").removesuffix(".git").strip("/")
    segments = path.split("/")
    if not _HOST.match(host) or not all(
        _SEGMENT.match(part) and part not in {".", ".."} for part in segments
    ):
        return None
    return f"{host}/{path}"


def slug_from(remote: str | None, folder_name: str) -> str:
    """`<owner>-<repo>` of the normalized remote, else the folder name, else `project`; `[a-z0-9-]` only."""
    candidates = []
    if remote:
        candidates.append("-".join(remote.split("/")[-2:]))
    candidates.append(folder_name)
    for text in candidates:
        slug = _SLUG_CHARS.sub("", text.lower())[:_SLUG_MAX].strip("-")
        if slug:
            return slug
    return "project"


def _strings(value: object) -> tuple[str, ...]:
    return tuple(item for item in value if isinstance(item, str)) if isinstance(value, list) else ()


def _unlinked(value: object) -> tuple[datetime.date | None, bool]:
    """(the tombstone date, whether the value is valid); a value that is no date still tombstones."""
    if value is None:
        return None, True
    if isinstance(value, datetime.datetime):
        return value.date(), True
    if isinstance(value, datetime.date):
        return value, True
    if isinstance(value, str):
        try:
            return datetime.date.fromisoformat(value.strip()), True
        except ValueError:
            pass
    return UNLINKED_INVALID, False


def _link_of(slug: str, folder: Path, mapping: dict) -> tuple[Link, str | None]:
    name = mapping.get("name")
    unlinked, valid = _unlinked(mapping.get("unlinked"))
    problem = (
        None
        if valid
        else f"{folder / PROJECT_FILE}: `unlinked` must be a date; the link is unlinked"
    )
    link = Link(
        slug,
        folder,
        _strings(mapping.get("remotes")),
        _strings(mapping.get("aliases")),
        name if isinstance(name, str) else None,
        unlinked,
    )
    return link, problem


def _document(path: Path) -> tuple[dict | None, str | None]:
    """(the YAML mapping, a problem); a missing file is neither."""
    text, problem = read_small_file(path)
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


def _read_folder(folder: Path) -> tuple[Link | None, list[str]]:
    """The link of one project folder, if it has one, and its problems."""
    try:  # `is_file` hides a permission error as "missing"
        (folder / PROJECT_FILE).lstat()
    except FileNotFoundError:
        return None, []
    except OSError as error:
        return None, [f"{folder}: unreadable ({type(error).__name__})"]
    doc, problem = _document(folder / PROJECT_FILE)
    problems = [problem] if problem else []
    mapping = (doc or {}).get("link")
    if isinstance(mapping, dict):
        link, link_problem = _link_of(folder.name, folder, mapping)
        return link, [*problems, *([link_problem] if link_problem else [])]
    if mapping is not None:
        problems.append(f"{folder / PROJECT_FILE}: `link` must be a mapping")
    return None, problems


def read_links(store: Path) -> tuple[list[Link], list[str]]:
    """Every `store/projects/*/mem-project.yaml` with a `link:` mapping, by slug, and a problem per bad file
    or unreadable folder."""
    links: list[Link] = []
    problems: list[str] = []
    root = store / PROJECTS_DIR
    try:
        folders = sorted(path for path in root.iterdir() if path.is_dir())
    except FileNotFoundError:
        return links, problems
    except OSError as error:
        return links, [f"{root}: unreadable ({type(error).__name__})"]
    for folder in folders:
        link, found = _read_folder(folder)
        problems.extend(found)
        if link is not None:
            links.append(link)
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


def link_text(doc: dict | None, link: Link) -> str:
    """The text of a `mem-project.yaml` holding `doc` (the other keys) and the `link:` key of `link`."""
    mapping: dict[str, object] = {"remotes": list(link.remotes), "aliases": list(link.aliases)}
    if link.name is not None:
        mapping["name"] = link.name
    if link.unlinked is not None:
        mapping["unlinked"] = link.unlinked
    return yaml.safe_dump(
        {**(doc or {}), "link": mapping}, sort_keys=False, allow_unicode=True, width=10**6
    )


def _file_bytes(folder: Path, link: Link) -> bytes:
    """What `write_link` would write; ValueError when the file cannot be read or the result would pass `MAX_BYTES`
    (a larger file is never parsed again, so the store would refuse every link command)."""
    path = folder / PROJECT_FILE
    doc, problem = _document(path)
    if problem:
        raise ValueError(problem)
    data = link_text(doc, link).encode("utf-8")
    if len(data) > MAX_BYTES:
        raise ValueError(
            f"{path} would be {len(data)} bytes with the link, over the {MAX_BYTES // 1024} KiB limit; "
            "nothing was written."
        )
    return data


def check_link_fits(folder: Path, link: Link) -> None:
    """Raise ValueError when `write_link(folder, link)` would refuse; nothing is written."""
    _file_bytes(folder, link)


def write_link(folder: Path, link: Link) -> None:
    """Set the `link:` key of `folder/mem-project.yaml`; other keys stay. The file is rewritten through
    `safe_dump`: YAML comments are lost. It is never written larger than `MAX_BYTES`."""
    safe_io.replace_file(folder / PROJECT_FILE, _file_bytes(folder, link))


def matches_pattern(remote: str, patterns: Sequence[str]) -> bool:
    """`fnmatch` over a normalized remote, ignoring case: blank and `#` lines are skipped, a `!` line excludes;
    true when a plain line matches and no `!` line does."""
    included = False
    for raw in patterns:
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        negated = line.startswith("!")
        pattern = line[1:].strip() if negated else line
        if fnmatch.fnmatchcase(remote.lower(), pattern.lower()):
            if negated:
                return False
            included = True
    return included
