"""The checks of the `mem-research` pipeline (stage 1b): the web step's input, the page check (passages, quotes), the
planning of the verdicts and their application. No model session and no third-party dependency here.

Not pure: `check_rows` fetches pages through `research.web` (the network) and `apply` runs `mem` as a subprocess; the
rest is plain data in, data out.

Text that comes from the web is data: no quote or claim is ever executed, used as a command name or as an option.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import unicodedata
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, NamedTuple, TypedDict, TypeGuard, Unpack

from memory_cli.core import resources
from memory_cli.memories import records
from memory_cli.research.web import (
    FetchError,
    FetchFailedError,
    FetchRefusedError,
    NotCheckedError,
    fetch_text,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Sequence
    from pathlib import Path

STANCES = ("supports", "contradicts")
SOURCE_KINDS = ("official", "paper", "other")
VERDICTS = ("confirmed", "contradicted", "no source")
MIN_QUOTE = 20
MIN_PARAGRAPH = 20  # a shorter paragraph is no passage
PAGE_CHARS = 3000  # passages handed to the verdict step, per page
ITEM_CHARS = 12000  # and per item, over all its pages
MIN_FINDING_WORDS = 0.7  # share of a finding's content words that its quote must hold
QUESTION = "(question)"  # the item key of the question; a note's key is its handle
ROWS_PER_URL = 4  # `check_rows` considers at most this many rows per allowed URL
MEM_ENTRY = resources.mem_command()


# ---- step 2: web input ----


class WebInput(NamedTuple):
    # {"kind": "question", "text"} then {"kind": "claim", "handle", "text"}
    items: list[dict[str, str]]
    dropped: list[dict[str, str]]  # {"handle", "reason"}


def _shaped(note: Mapping[str, Any]) -> tuple[str, str] | None:
    """(handle, claim) of a note that has both as text, else None."""
    handle = note.get("handle") if isinstance(note, Mapping) else None
    claim = note.get("claim") if isinstance(note, Mapping) else None
    if isinstance(handle, str) and handle and isinstance(claim, str) and claim.strip():
        return handle, claim
    return None


def _label(note: Mapping[str, Any]) -> str:
    handle = note.get("handle") if isinstance(note, Mapping) else None
    return handle if isinstance(handle, str) else "?"


def _web_problem(note: Mapping[str, Any], claim: str, env: Mapping[str, str]) -> str | None:
    """Why a well-shaped note may not go to the web (`claim` is its normalized claim), else None."""
    if note.get("scope", "global") != "global":
        return "not a global record"
    secret = records.secret_in([claim])
    if secret is not None:
        return f"looks like a secret ({secret})"
    try:
        hits = records.term_hits([claim], env, "note")
    except records.ForbiddenListError as exc:
        return f"forbidden-terms list unreadable ({exc})"
    return "contains a forbidden term" if hits else None


def web_input(
    question: str, notes: Sequence[Mapping[str, Any]], env: Mapping[str, str] | None = None
) -> WebInput:
    """What may go to the web: the question as given, and each note claim that passes the secret and the
    forbidden-terms checks of `mem remember`. A note is `{"handle", "claim"}` and, when given, `"scope": "global"`:
    a project-scope record is never accepted. A soft term counts as a hit too, since nobody can approve it here."""
    env = os.environ if env is None else env
    items = [{"kind": "question", "text": question}]
    dropped: list[dict[str, str]] = []
    for note in notes:
        shaped = _shaped(note)
        if shaped is None:
            dropped.append({"handle": _label(note), "reason": "bad shape"})
            continue
        handle, claim = shaped
        claim = " ".join(claim.split())
        reason = _web_problem(note, claim, env)
        if reason is None:
            items.append({"kind": "claim", "handle": handle, "text": claim})
        else:
            dropped.append({"handle": handle, "reason": reason})
    return WebInput(items, dropped)


def question_problem(question: str, env: Mapping[str, str] | None = None) -> str | None:
    """Why the question may not go to the web (the secret and forbidden-terms checks of `mem remember`), else None."""
    env = os.environ if env is None else env
    text = " ".join(question.split())
    if not text:
        return "the question is empty"
    secret = records.secret_in([text])
    if secret is not None:
        return f"the question looks like a secret ({secret})"
    try:
        hits = records.term_hits([text], env, "note")
    except records.ForbiddenListError as exc:
        return f"forbidden-terms list unreadable ({exc})"
    return "the question contains a forbidden term" if hits else None


def item_ids(items: Sequence[Mapping[str, str]]) -> dict[str, dict[str, str]]:
    """The id each item has in the web prompt (`q` for the question, `c1`, `c2`... for the claims) -> the item."""
    ids: dict[str, dict[str, str]] = {}
    n = 0
    for item in items:
        if item["kind"] == "question":
            ids["q"] = dict(item)
        else:
            n += 1
            ids[f"c{n}"] = dict(item)
    return ids


def item_key(item: Mapping[str, str]) -> str:
    return QUESTION if item["kind"] == "question" else item["handle"]


_FENCE = re.compile(r"```[A-Za-z]*[ \t]*\n(.*?)```", re.DOTALL)


def parse_web_reply(text: str) -> list[Any] | None:
    """The web session's final reply as a JSON list, a code fence tolerated; anything else is None (no web results)."""
    text = (text or "").strip()
    found = _FENCE.search(text)
    if found:
        text = found.group(1).strip()
    try:
        rows = json.loads(text)
    except ValueError:
        return None
    return rows if isinstance(rows, list) else None


# ---- step 4: quotes ----

_PLAIN = str.maketrans({
    "\u2018": "'",  # left single quotation mark
    "\u2019": "'",  # right single quotation mark
    "\u201a": "'",  # single low-9 quotation mark
    "\u201b": "'",  # single high-reversed-9 quotation mark
    "\u2032": "'",  # prime
    "\u201c": '"',  # left double quotation mark
    "\u201d": '"',  # right double quotation mark
    "\u201e": '"',  # double low-9 quotation mark
    "\u201f": '"',  # double high-reversed-9 quotation mark
    "\u2033": '"',  # double prime
    "\u2010": "-",  # hyphen
    "\u2011": "-",  # non-breaking hyphen
    "\u2012": "-",  # figure dash
    "\u2013": "-",  # en dash
    "\u2014": "-",  # em dash
    "\u2015": "-",  # horizontal bar
    "\u2212": "-",  # minus sign
})


def normalize(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).translate(_PLAIN).split())


def quote_found(quote: str, text: str) -> bool:
    """True when the quote, at least 20 characters long once normalized, occurs in the text word for word."""
    wanted = normalize(quote)
    return len(wanted) >= MIN_QUOTE and wanted in normalize(text)


class Checked(NamedTuple):
    # {"item": key, "url", "stance", "source_kind", "passages": [str]}
    entries: list[dict[str, Any]]
    pages: dict[str, str]  # url -> the text fetched (only URLs that were fetched)
    dropped: list[dict[str, Any]]  # {"row", "reason"}


_FIELDS = ("item", "url", "stance", "source_kind")


def _shape_problem(row: Any) -> str | None:
    if not isinstance(row, Mapping):
        return "bad shape: not an object"
    for key in _FIELDS:
        if not isinstance(row.get(key), str) or not row[key].strip():
            return f"bad shape: {key} missing or not text"
    if row["stance"] not in STANCES:
        return f"bad shape: unknown stance {row['stance']!r}"
    if row["source_kind"] not in SOURCE_KINDS:
        return f"bad shape: unknown source_kind {row['source_kind']!r}"
    return None


def _scored_paragraphs(page: str, terms: set[str]) -> list[tuple[int, int, str]]:
    """(-score, index, paragraph) of each paragraph of `page` that shares a term and is long enough; the paragraphs
    are blank-line separated, or line separated when the page has no blank line."""
    chunks = re.split(r"\n\s*\n", page)
    if len(chunks) == 1:
        chunks = page.split("\n")
    scored = []
    for index, chunk in enumerate(chunks):
        paragraph = " ".join(chunk.split())
        score = len(terms & set(records.tokenize(paragraph)))
        if score and len(paragraph) >= MIN_PARAGRAPH:
            scored.append((-score, index, paragraph))
    return scored


def select_passages(page: str, text: str, limit: int = PAGE_CHARS) -> list[str]:
    """Whole paragraphs of `page` that share content words with `text`, best first, about `limit` characters at most
    (one paragraph longer than that is cut). The engine's tokenizer and stop words."""
    terms = set(records.tokenize(text)) - records.STOPWORDS
    if limit < MIN_QUOTE:
        return []
    chosen: list[str] = []
    used = 0
    for _, _, paragraph in sorted(_scored_paragraphs(page, terms)):
        cut = paragraph[:limit]
        if used + len(cut) > limit:
            continue
        chosen.append(cut)
        used += len(cut)
    return chosen


def _allowed_urls(
    rows: Sequence[Any], items: Mapping[str, Mapping[str, str]], max_urls: int
) -> list[str]:
    """The first `max_urls` distinct URLs of the rows that are well shaped and name a known item."""
    allowed: list[str] = []
    for row in rows:
        if (
            _shape_problem(row) is None
            and row["item"] in items
            and row["url"] not in allowed
            and len(allowed) < max_urls
        ):
            allowed.append(row["url"])
    return allowed


def _fetch_page(fetch: Callable[[str], str], url: str) -> str | FetchError:
    """The page text, or the error that says why it is not usable."""
    try:
        return fetch(url)
    except FetchRefusedError as exc:
        return FetchRefusedError(f"fetch refused: {exc}")
    except NotCheckedError as exc:
        return exc
    except (FetchError, OSError, ValueError) as exc:
        return FetchFailedError(f"fetch failed: {exc}")


class _RowCheck:
    """The state of one `check_rows` run: what each row adds to the entries or to the dropped rows."""

    def __init__(
        self,
        items: Mapping[str, Mapping[str, str]],
        fetch: Callable[[str], str],
        allowed: list[str],
        dropped: list[dict[str, Any]],
    ) -> None:
        self.items, self.fetch, self.allowed, self.dropped = items, fetch, allowed, dropped
        self.entries: list[dict[str, Any]] = []
        self.pages: dict[str, str | FetchError] = {}
        self.spent: dict[str, int] = {}
        self.seen: set[tuple[str, str, str]] = set()

    def _rejection(self, row: Any) -> str | None:
        problem = _shape_problem(row)
        if problem:
            return problem
        if row["item"] not in self.items:
            return "unknown item id"
        if row["url"] not in self.allowed:
            return "over the page limit"
        return None

    def _page(self, url: str) -> str | FetchError:
        if url not in self.pages:
            self.pages[url] = _fetch_page(self.fetch, url)
        return self.pages[url]

    def _keep(self, row: Any, item: Mapping[str, str], page: str) -> None:
        key = item_key(item)
        passages = select_passages(
            page, item["text"], min(PAGE_CHARS, ITEM_CHARS - self.spent.get(key, 0))
        )
        if not passages:
            self.dropped.append({
                "row": row,
                "reason": "no passage of the page shares terms with the item (or the item's budget is spent)",
            })
            return
        self.spent[key] = self.spent.get(key, 0) + sum(len(p) for p in passages)
        self.entries.append({
            "item": key,
            "url": row["url"],
            "stance": row["stance"],
            "source_kind": row["source_kind"],
            "passages": passages,
        })

    def add(self, row: Any) -> None:
        reason = self._rejection(row)
        if reason is not None:
            self.dropped.append({"row": row, "reason": reason})
            return
        item = self.items[row["item"]]
        mark = (item_key(item), row["url"], row["stance"])
        if mark in self.seen:
            return
        self.seen.add(mark)
        page = self._page(row["url"])
        if isinstance(page, FetchError):
            self.dropped.append({"row": row, "reason": str(page)})
            return
        self._keep(row, item, page)

    def result(self) -> Checked:
        return Checked(
            self.entries, {u: p for u, p in self.pages.items() if isinstance(p, str)}, self.dropped
        )


def check_rows(
    rows: Iterable[Any],
    items: Mapping[str, Mapping[str, str]],
    fetch: Callable[[str], str] = fetch_text,
    max_urls: int = 5,
) -> Checked:
    """The web session's rows (`item` is an id of `items`, see `item_ids`) -> entries with the passages of their page.
    Only the first `4 * max_urls` rows are considered and only the first `max_urls` distinct URLs among them are
    fetched, each once, after all rows are checked for shape: a row of any other URL is dropped before any fetch.
    A row whose page could not be fetched, or whose page shares no term with its item, is dropped with its reason."""
    rows = list(rows)
    dropped: list[dict[str, Any]] = []
    limit = ROWS_PER_URL * max_urls
    if len(rows) > limit:
        dropped.append({"row": f"{len(rows) - limit} more rows", "reason": "over the row limit"})
        rows = rows[:limit]
    check = _RowCheck(items, fetch, _allowed_urls(rows, items, max_urls), dropped)
    for row in rows:
        check.add(row)
    return check.result()


# ---- step 6: apply ----


class Plan(NamedTuple):
    # arguments after the program: ["note", "confirm", NOTE, "--fact", ...]
    commands: list[list[str]]
    # {"row", "reason"}; reason "downgraded to no source" for a weak contradiction
    refused: list[dict[str, Any]]


def _dash(values: Iterable[str]) -> str | None:
    return next((v for v in values if v.startswith("-")), None)


_NUMBER = re.compile(r"\d+(?:[.,]\d+)*")


_SENTENCE = re.compile(r"(?<=[.!?])\s+")


def finding_problem(claim: str, quote: str) -> str | None:
    """Why a finding says more than its quote or says the opposite: a number of the claim missing from the quote,
    fewer than 70% of the claim's content words in it, or a negation or opposite present on only one side of the claim
    and the sentence of the quote it rests on. None when it is covered."""
    wanted = set(_NUMBER.findall(normalize(claim)))
    if not wanted <= set(_NUMBER.findall(normalize(quote))):
        return "a number of the claim is not in its quote"
    if records.containment(records.tokenize(claim), records.tokenize(quote)) < MIN_FINDING_WORDS:
        return "the claim says more than its quote (under 70% of its content words are in it)"
    claim_tokens = records.tokenize(claim)
    rests_on = max(
        _SENTENCE.split(quote.strip()),
        key=lambda s: records.containment(claim_tokens, records.tokenize(s)),
    )
    if any(not any(c.isdigit() for c in w) for w in records.flagged_words(claim, rests_on)):
        return "the claim and its quote differ by a negation or an opposite"
    return None


_QUOTE_OFF_PAGE = (
    "the quote is not on the fetched page word for word (or is shorter than 20 characters)"
)


class _Planner:
    """The state of one `plan_commands` run: the commands kept, the rows refused and the quote lookups."""

    def __init__(
        self, entries: Sequence[Mapping[str, Any]], pages: Mapping[str, str], sent: Iterable[str]
    ) -> None:
        self.entries, self.pages, self.sent = entries, pages, set(sent)
        self.commands: list[list[str]] = []
        self.refused: list[dict[str, Any]] = []
        self.found: dict[tuple[str, str], bool] = {}
        self.normalized: dict[str, str] = {}  # url -> its page, normalized once

    def refuse(self, row: Any, reason: str) -> None:
        self.refused.append({"row": row, "reason": reason})

    def on_page(self, quote: Any, url: str) -> TypeGuard[str]:
        if not isinstance(quote, str):  # also unhashable as a lookup key
            return False
        key = (url, quote)
        if key not in self.found:
            if url not in self.normalized:
                self.normalized[url] = normalize(self.pages.get(url, ""))
            wanted = normalize(quote)
            self.found[key] = len(wanted) >= MIN_QUOTE and wanted in self.normalized[url]
        return self.found[key]

    def _verdict_problem(self, row: Mapping[str, Any]) -> str | None:
        note = row.get("note")
        if not isinstance(note, str) or note not in self.sent:
            return "note was not sent to the web"
        if row.get("verdict") not in VERDICTS:
            return "unknown verdict"
        return None

    def _source_problem(self, row: Mapping[str, Any]) -> str | None:
        note, verdict, url = row.get("note"), row.get("verdict"), row.get("url")
        stance = "supports" if verdict == "confirmed" else "contradicts"
        match = [
            e
            for e in self.entries
            if e["item"] == note and e["url"] == url and e["stance"] == stance
        ]
        if not isinstance(url, str) or not match:
            return f"the web step gave no {stance} URL like this one for the note"
        if verdict == "contradicted" and not any(
            e["source_kind"] in {"official", "paper"} for e in match
        ):
            return "downgraded to no source: the source is neither official nor a paper"
        return None

    def _text_problem(self, row: Mapping[str, Any]) -> str | None:
        note, url, fact, quote = row["note"], row["url"], row.get("fact"), row.get("quote")
        if not self.on_page(quote, url):
            return _QUOTE_OFF_PAGE
        if not isinstance(fact, str) or not fact.strip():
            return "the fact is empty"
        if _dash([note, fact, url, quote]) is not None:
            return "a value starts with '-'"
        return None

    def _note_problem(self, row: Mapping[str, Any]) -> str | None:
        reason = self._verdict_problem(row)
        if reason is not None or row.get("verdict") == "no source":
            return reason
        return self._source_problem(row) or self._text_problem(row)

    def note(self, row: Mapping[str, Any]) -> None:
        """Plan the command of a note row, or refuse it; a `no source` verdict plans nothing."""
        reason = self._note_problem(row)
        if reason is not None:
            self.refuse(row, reason)
        elif row["verdict"] != "no source":
            verb = "confirm" if row["verdict"] == "confirmed" else "dispute"
            self.commands.append([
                "note",
                verb,
                row["note"],
                "--fact",
                row["fact"],
                "--source",
                row["url"],
                "--quote",
                row["quote"],
            ])

    def _quote_problem(self, claim: str, url: str, quote: Any) -> str | None:
        if not self.on_page(quote, url):
            return _QUOTE_OFF_PAGE
        why = finding_problem(claim, quote)
        if why is not None:
            return why
        if _dash([claim, url]) is not None:
            return "a value starts with '-'"
        return None

    def _finding_problem(self, row: Mapping[str, Any]) -> str | None:
        claim, url = row.get("claim"), row.get("url")
        if not isinstance(claim, str) or not claim.strip():
            return "the claim is empty"
        if not isinstance(url, str) or not any(
            e["url"] == url and e["stance"] == "supports" for e in self.entries
        ):
            return "the web step gave no supporting URL like this one"
        return self._quote_problem(claim, url, row.get("quote"))

    def finding(self, row: Mapping[str, Any]) -> None:
        """Plan the command of a finding row, or refuse it."""
        reason = self._finding_problem(row)
        if reason is not None:
            self.refuse(row, reason)
        else:
            self.commands.append([
                "remember",
                "--global",
                "--kind",
                "finding",
                "--origin",
                "web",
                "--source",
                row["url"],
                "--claim",
                row["claim"],
            ])

    def rows(self, rows: Any, plan_row: Callable[[Mapping[str, Any]], None]) -> None:
        for row in rows if isinstance(rows, list) else []:
            if isinstance(row, Mapping):
                plan_row(row)
            else:
                self.refuse(row, "bad shape")


def plan_commands(
    verdicts: Mapping[str, Any],
    entries: Sequence[Mapping[str, Any]],
    pages: Mapping[str, str],
    sent: Iterable[str],
) -> Plan:
    """The commands for a parsed `verdicts.json`. `entries` and `pages` are what `check_rows` kept; `sent` holds the
    handles that went to the web. A row is kept only when its URL was returned by the web step for that item with the
    matching stance and its quote is on the text fetched for that URL word for word. Every value is one argument;
    a value that starts with `-` refuses its row."""
    planner = _Planner(entries, pages, sent)
    notes = verdicts.get("notes", []) if isinstance(verdicts, Mapping) else []
    findings = verdicts.get("findings", []) if isinstance(verdicts, Mapping) else []
    planner.rows(notes, planner.note)
    planner.rows(findings, planner.finding)
    return Plan(planner.commands, planner.refused)


class ApplyOptions(TypedDict, total=False):
    """The keyword options of `apply`; an omitted one has the default named beside it."""

    mem_cmd: Sequence[str]  # MEM_ENTRY
    root: str | Path | None  # None
    timeout: int  # 120
    env: Mapping[str, str] | None  # None


def apply(
    verdicts: Mapping[str, Any],
    entries: Sequence[Mapping[str, Any]],
    pages: Mapping[str, str],
    sent: Iterable[str],
    **options: Unpack[ApplyOptions],
) -> dict[str, Any]:
    """Run the planned commands, no shell, through `mem_cmd` (this installation's `mem` by default),
    with `env` as their environment (the inherited one when None).
    Report: applied (argument lists), refused (rows with reasons), failed (argument list, exit code, stderr)."""
    plan = plan_commands(verdicts, entries, pages, sent)
    root, env = options.get("root"), options.get("env")
    prefix = [
        *options.get("mem_cmd", MEM_ENTRY),
        *(["--root", str(root)] if root is not None else []),
    ]
    applied: list[list[str]] = []
    failed: list[dict[str, Any]] = []
    for args in plan.commands:
        try:
            done = subprocess.run(
                [*prefix, *args],
                shell=False,
                check=False,
                capture_output=True,
                text=True,
                encoding="utf-8",
                timeout=options.get("timeout", 120),
                env=resources.child_env(env),
            )
            code, err = done.returncode, done.stderr.strip()
        except (OSError, subprocess.TimeoutExpired) as exc:
            code, err = -1, f"{type(exc).__name__}: {exc}"
        if code == 0:
            applied.append(args)
        else:
            failed.append({"args": args, "code": code, "stderr": err})
    return {"applied": applied, "refused": plan.refused, "failed": failed}
