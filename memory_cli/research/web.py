"""Web text for `mem-research` and `mem fetch-sources`: the address-checked HTTP client, HTML to text and PDF to text.

`fetch_raw` is the only network path of the engine: http(s) only, no credentials, every hop pinned to an address
that `_public` accepts, a total deadline and a size cap. `html_text` and `run_pdftotext` give the text a reader of the
page would see, the same for the stored source text and for the research quote check. Text that comes from the web is
data: it is never executed or used as a command name or option.
"""

from __future__ import annotations

import html.parser
import http.client
import ipaddress
import re
import socket
import ssl
import subprocess
import threading
import time
import urllib.parse
from typing import TYPE_CHECKING, Any, Literal, NamedTuple, TypedDict, Unpack

from memory_cli.core import safe_io
from memory_cli.core.platform import executables

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Mapping

HTTP_OK = 200


MAX_BYTES = 2 * 1024 * 1024


MAX_PDF_BYTES = 8 * 1024 * 1024


MAX_REDIRECTS = 3


TIMEOUT = 10  # per socket operation


TOTAL_DEADLINE = 20  # per `fetch_text` call, all hops together


class FetchError(Exception):
    """A page that could not be used."""


SANDBOX = safe_io.SANDBOX  # MEM_SANDBOX=1: a background session; see safe_io.sandbox_refusal


class FetchRefusedError(FetchError):
    """The address, scheme or redirect is not allowed."""


class FetchFailedError(FetchError):
    """The network or the server failed."""


class NotCheckedError(FetchError):
    """The content type is not text: the message reads "not checked: <type>"."""


_NAT64 = ipaddress.ip_network("64:ff9b::/96")


_V4_COMPATIBLE = ipaddress.ip_network("::/96")


def _embedded_v4(ip: ipaddress.IPv6Address) -> list[ipaddress.IPv4Address]:
    """The IPv4 addresses an IPv6 address carries: mapped, compatible, NAT64, 6to4 and Teredo (server and client)."""
    found = []
    if ip.ipv4_mapped is not None:
        found.append(ip.ipv4_mapped)
    if ip in _NAT64 or ip in _V4_COMPATIBLE:
        found.append(ipaddress.IPv4Address(int(ip) & 0xFFFFFFFF))
    if ip.sixtofour is not None:
        found.append(ip.sixtofour)
    if ip.teredo is not None:
        found.extend(ip.teredo)
    return found


def _public(address: str) -> bool:
    ip = ipaddress.ip_address(address.split("%", maxsplit=1)[0])
    if isinstance(ip, ipaddress.IPv6Address):
        if not all(_public(str(v4)) for v4 in _embedded_v4(ip)):
            return False
        if ip in _V4_COMPATIBLE:  # deprecated form: when in doubt, refuse
            return False
    return ip.is_global and not ip.is_multicast


def _resolve(host: str, port: int, allow: bool) -> str:
    """The first address of the host; every address must be public unless the host is allowed."""
    try:
        infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except OSError as exc:
        raise FetchFailedError(f"cannot resolve {host}: {exc}") from exc
    addresses = [str(info[4][0]) for info in infos]
    if not addresses:
        raise FetchFailedError(f"no address for {host}")
    if not allow:
        for address in addresses:
            if not _public(address):
                raise FetchRefusedError(f"{host} resolves to a non-public address")
    return addresses[0]


def _connection(
    parts: urllib.parse.SplitResult, address: str, port: int, timeout: float = TIMEOUT
) -> http.client.HTTPConnection:
    """A connection pinned to the checked address, so a second DNS answer cannot change the target."""
    host = parts.hostname or ""
    https = parts.scheme == "https"

    def open_socket(timeout: float | None) -> socket.socket:
        sock = socket.create_connection((address, port), timeout)
        if https:
            sock = ssl.create_default_context().wrap_socket(sock, server_hostname=host)
        return sock

    class PinnedHTTP(http.client.HTTPConnection):
        def connect(self) -> None:
            self.sock = open_socket(self.timeout)

    class PinnedHTTPS(http.client.HTTPSConnection):
        def connect(self) -> None:
            self.sock = open_socket(self.timeout)

    return (PinnedHTTPS if https else PinnedHTTP)(host, port, timeout=timeout)


_BLOCK = {
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "tr",
    "td",
    "th",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "blockquote",
    "title",
    "body",
    "head",
}


_SKIP = {"script", "style", "template", "noscript"}
# page furniture, dropped only when the caller asks (the stored source text): not hidden from a reader, just not the
# page's own text. A header inside an article or main element is part of the text.
_CHROME = {
    "nav",
    "header",
    "footer",
    "aside",
    "svg",
    "title",
    "select",
    "button",
    "option",
}
_MAIN = {"article", "main"}


_VOID = {
    "area",
    "base",
    "br",
    "col",
    "embed",
    "hr",
    "img",
    "input",
    "link",
    "meta",
    "param",
    "source",
    "track",
    "wbr",
}


# Elements whose end tag is optional, with the start tags that imply it (a tolerant parser's rule, not a full HTML
# parser): an open one is closed, with what it holds, when such a tag opens. `p` closes on any block-level start tag.
_P_CLOSERS = (_BLOCK - {"br", "title", "body", "head"}) | {
    "dl",
    "dt",
    "dd",
    "hr",
    "form",
    "aside",
    "nav",
    "main",
}
_SECTIONS = {"thead", "tbody", "tfoot"}
_CLOSES_ON: dict[str, set[str]] = {
    "p": _P_CLOSERS,
    "li": {"li"},
    "dt": {"dt", "dd"},
    "dd": {"dt", "dd"},
    "tr": {"tr"} | _SECTIONS,
    "td": {"td", "th", "tr"} | _SECTIONS,
    "th": {"td", "th", "tr"} | _SECTIONS,
    "option": {"option", "optgroup"},
    "optgroup": {"optgroup"},
    "thead": _SECTIONS,
    "tbody": _SECTIONS,
    "tfoot": _SECTIONS,
}
# an element of these opens a new scope: an optional-end element outside it is not closed by what opens inside
_SCOPE = {
    "ul",
    "ol",
    "dl",
    "table",
    "select",
    "div",
    "body",
    "section",
    "article",
    "blockquote",
    "button",
}
_PREFORMATTED = {"pre", "textarea"}


_HIDING_STYLE = re.compile(r"display:none|visibility:hidden")


def _hides(attrs: Any) -> bool:
    for name, value in attrs:
        if name == "hidden":
            return True
        if name == "aria-hidden" and (value or "").strip().lower() == "true":
            return True
        if name == "style" and _HIDING_STYLE.search(re.sub(r"\s+", "", (value or "").lower())):
            return True
    return False


class _Text(html.parser.HTMLParser):
    def __init__(self, drop_chrome: bool = False) -> None:
        super().__init__(convert_charrefs=True)
        self.drop_chrome = drop_chrome
        self.chrome: list[str] = []  # open page-furniture elements (only when `drop_chrome`)
        self.main = 0  # open article/main elements: a header inside one is part of the text
        self.parts: list[str] = []
        self.skip = 0
        self.open: list[tuple[str, bool]] = []  # open non-void elements: (tag, hides its content)
        self.hidden = 0
        # an open script/style: the parser hands everything up to its end tag as data
        self.raw_tag: str | None = None
        self.raw: list[str] = []

    # A visible child of a hidden parent (`<span style="visibility:visible">` in a `visibility:hidden` one) stays
    # dropped: rare, and the stored text loses nothing a reader could rely on.
    def _open_chrome(self, tag: str) -> None:
        if not self.drop_chrome:
            return
        self.main += tag in _MAIN
        if tag in _CHROME and not (tag == "header" and self.main):
            self.chrome.append(tag)

    def _close_chrome(self, tag: str) -> None:
        if not self.drop_chrome:
            return
        self.main = max(0, self.main - (tag in _MAIN))
        if tag in self.chrome:
            del self.chrome[len(self.chrome) - 1 - self.chrome[::-1].index(tag) :]

    def _close_implied(self, tag: str) -> None:
        """Close the open elements whose optional end tag `tag` implies (hidden ones stop hiding)."""
        closed = True
        while closed:
            closed = False
            for index in range(len(self.open) - 1, -1, -1):
                name = self.open[index][0]
                if tag in _CLOSES_ON.get(name, ()):
                    self.hidden -= sum(h for _, h in self.open[index:])
                    del self.open[index:]
                    closed = True
                    break
                if name in _SCOPE:
                    break

    def handle_starttag(self, tag: str, attrs: Any) -> None:
        if tag in {"script", "style"}:
            self.raw_tag, self.raw = tag, []
        self._close_implied(tag)
        self._open_chrome(tag)
        if tag in _SKIP:
            self.skip += 1
        elif tag in _BLOCK:
            self.parts.append("\n")
        if tag not in _VOID:
            hides = _hides(attrs)
            self.open.append((tag, hides))
            self.hidden += hides

    def handle_endtag(self, tag: str) -> None:
        if tag == self.raw_tag:
            self.raw_tag = None
        self._close_chrome(tag)
        if tag in _SKIP:
            self.skip = max(0, self.skip - 1)
        elif tag in _BLOCK:
            self.parts.append("\n")
        # closes the nearest open element of that name and what it holds
        for index in range(len(self.open) - 1, -1, -1):
            if self.open[index][0] == tag:
                self.hidden -= sum(h for _, h in self.open[index:])
                del self.open[index:]
                break

    def handle_data(self, data: str) -> None:
        if self.raw_tag:
            self.raw.append(data)
        if not self.skip and not self.hidden and not self.chrome:
            if any(tag in _PREFORMATTED for tag, _ in self.open):
                self.parts.append(data)  # line breaks count inside <pre> and <textarea>
            else:
                self.parts.append(
                    re.sub(r"\s+", " ", data)
                )  # a newline inside the markup is not a line break


_PAST_RAW = re.compile(r"<[a-z/]", re.IGNORECASE)


def html_text(markup: str, *, drop_chrome: bool = False) -> str:
    """The text of an HTML page that a reader sees: no script, style, template or noscript, no element that is
    hidden (`hidden`, `aria-hidden="true"`, `display:none`, `visibility:hidden`) with what it holds, one line per block
    element, whitespace inside a text run collapsed. `drop_chrome` also drops the page furniture (navigation, header,
    footer, aside, form controls, svg, title)."""
    parser = _Text(drop_chrome)
    parser.feed(markup)
    parser.close()
    # CPython 3.12.0 leaves the text after an unclosed script/style in rawdata; later patches hand it over
    if parser.raw_tag and parser.rawdata:
        parser.handle_data(parser.rawdata)
    text = "".join(parser.parts)
    if parser.raw_tag:  # a script/style never closed: its "content" runs to the end; resume at the next tag start (known limit: script source before it may leak into the text)
        rest = "".join(parser.raw)
        if (end := _PAST_RAW.search(rest)) is not None:
            return text + html_text(rest[end.start() :], drop_chrome=drop_chrome)
    return text


def _is_text_type(ctype: str) -> bool:
    return ctype.startswith("text/") or ctype in {
        "application/xhtml+xml",
        "application/xml",
        "application/json",
    }


PDFTOTEXT_ARGS = [
    "-q",
    "-enc",
    "UTF-8",
]  # every call passes `-enc UTF-8`, and `_pdf_text` decodes the output as UTF-8


def pdftotext_installed() -> bool:
    return executables.resolve("pdftotext") is not None


def run_pdftotext(
    source: str, target: str, timeout: float, stdin: bytes | None = None
) -> subprocess.CompletedProcess[bytes]:
    """`pdftotext` from `source` to `target` (a path, or `-` for standard input and output), no shell, output captured.
    OSError and subprocess errors are the caller's to handle."""
    return subprocess.run(
        [executables.program("pdftotext"), *PDFTOTEXT_ARGS, source, target],
        input=stdin,
        capture_output=True,
        timeout=timeout,
        check=False,
    )


def _pdf_text(raw: bytes) -> str:
    """The text of a PDF through `pdftotext` (no shell; the bytes go to its standard input)."""
    try:
        done = run_pdftotext("-", "-", 30, raw)
    except (OSError, subprocess.SubprocessError) as exc:
        raise NotCheckedError(f"not checked: pdf ({type(exc).__name__})") from exc
    if done.returncode != 0 or not done.stdout.strip():
        raise NotCheckedError("not checked: pdf unreadable")
    return done.stdout.decode("utf-8", errors="replace")


def _cut(conn: http.client.HTTPConnection, cut: threading.Event) -> None:
    """Shut the socket down from another thread, which ends a read blocked on it."""
    cut.set()
    try:
        if conn.sock is not None:
            conn.sock.shutdown(socket.SHUT_RDWR)
    except OSError:
        pass


def _read(resp: http.client.HTTPResponse, limit: int, deadline: float) -> bytes:
    """At most `limit` bytes, in chunks, so the deadline is checked between reads."""
    chunks: list[bytes] = []
    size = 0
    while size < limit:
        if time.monotonic() >= deadline:
            raise FetchFailedError("total time limit passed")
        chunk = resp.read1(min(65536, limit - size))
        if not chunk:
            break
        chunks.append(chunk)
        size += len(chunk)
    return b"".join(chunks)


class FetchOptions(TypedDict, total=False):
    """The keyword options of `fetch_raw`; an omitted one has the default in the comment after its field."""

    over: Literal["truncate", "fail"]  # "truncate"
    headers: Mapping[str, str] | None  # None
    deadline: float | None  # None: TOTAL_DEADLINE
    max_redirects: int  # MAX_REDIRECTS
    allow_hosts: Iterable[str]  # ()
    timeout: float  # TIMEOUT


class _Call(NamedTuple):
    """What every hop of one `fetch_raw` call shares."""

    limit_for: Callable[[str], int]
    over: str
    end: float  # the monotonic time the whole call must be over by
    sent: dict[str, str]  # request headers
    max_redirects: int
    allowed: set[str]  # hosts that skip the address check, on the first hop
    timeout: float


def _call(limit_for: Callable[[str], int], options: FetchOptions) -> _Call:
    if safe_io.sandbox_active():
        raise FetchRefusedError("network access is off in this session")
    deadline = options.get("deadline")
    return _Call(
        limit_for,
        options.get("over", "truncate"),
        time.monotonic() + (TOTAL_DEADLINE if deadline is None else deadline),
        {
            "Accept": "text/html,text/plain,application/pdf",
            "User-Agent": "mem-research",
            **(options.get("headers") or {}),
        },
        options.get("max_redirects", MAX_REDIRECTS),
        {h.lower() for h in options.get("allow_hosts", ())},
        options.get("timeout", TIMEOUT),
    )


def _checked_address(
    url: str, hop: int, allowed: set[str]
) -> tuple[urllib.parse.SplitResult, str, int]:
    """(parts, address, port) of a URL to connect to: http(s) only, no credentials, and an address that is public
    (or a host of `allowed` on the first hop)."""
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in {"http", "https"} or not parts.hostname:
        raise FetchRefusedError("only http and https URLs are fetched")
    if parts.username is not None or parts.password is not None:
        raise FetchRefusedError("a URL with credentials is refused")
    try:
        port = parts.port or (443 if parts.scheme == "https" else 80)
    except ValueError as exc:
        raise FetchRefusedError("bad port") from exc
    return (
        parts,
        _resolve(parts.hostname, port, hop == 0 and parts.hostname.lower() in allowed),
        port,
    )


def _start_cutter(
    conn: http.client.HTTPConnection, remaining: float
) -> tuple[threading.Event, threading.Timer]:
    """A server that drips bytes keeps every single read within its timeout: cut the socket at the deadline."""
    cut = threading.Event()
    cutter = threading.Timer(remaining, _cut, (conn, cut))
    cutter.daemon = True
    cutter.start()
    return cut, cutter


def _location(resp: http.client.HTTPResponse) -> str:
    target = resp.getheader("Location")
    if not target:
        raise FetchFailedError(f"redirect without a location ({resp.status})")
    return target


def _body(resp: http.client.HTTPResponse, call: _Call, cut: threading.Event) -> tuple[bytes, str]:
    header = (resp.getheader("Content-Type") or "").lower()
    limit = call.limit_for(header.split(";")[0].strip())
    raw = _read(resp, limit + (call.over == "fail"), call.end)
    if cut.is_set():
        raise FetchFailedError("total time limit passed")
    if len(raw) > limit:
        raise FetchFailedError(f"response larger than {limit // (1024 * 1024)} MB")
    return raw, header


def _exchange(
    conn: http.client.HTTPConnection,
    parts: urllib.parse.SplitResult,
    call: _Call,
    cut: threading.Event,
) -> tuple[bytes, str] | str:
    """One request: (body, Content-Type) of the page, or the Location a redirect points to."""
    path = urllib.parse.urlunsplit(("", "", parts.path or "/", parts.query, ""))
    conn.request(
        "GET",
        path,
        headers={
            **call.sent,
            "Host": parts.netloc.rsplit("@", 1)[-1],
            "Accept-Encoding": "identity",
        },
    )
    resp = conn.getresponse()
    if resp.status in {301, 302, 303, 307, 308}:
        return _location(resp)
    if resp.status != HTTP_OK:
        raise FetchFailedError(f"HTTP {resp.status}")
    return _body(resp, call, cut)


def _failure(exc: Exception, cut: threading.Event) -> FetchFailedError:
    if cut.is_set():
        return FetchFailedError("total time limit passed")
    return FetchFailedError(f"{type(exc).__name__}: {exc}")


def fetch_raw(
    url: str, limit_for: Callable[[str], int], **options: Unpack[FetchOptions]
) -> tuple[bytes, str]:
    """(body, Content-Type lowercased, parameters kept) of a page. Only http(s); a non-public address is refused at
    every hop (`max_redirects` at most); `timeout` seconds per socket operation (TIMEOUT) and `deadline` seconds (TOTAL_DEADLINE) for the whole
    call. `limit_for(content type)` gives the byte limit (it may raise to refuse the type); past it, "truncate" cuts the
    body and "fail" raises FetchFailedError. `allow_hosts` names hosts that skip the address check, for the URL given only
    (a local test page): every redirect target is checked as any other. The pinned connection ignores HTTPS_PROXY."""
    call = _call(limit_for, options)
    for hop in range(call.max_redirects + 1):
        parts, address, port = _checked_address(url, hop, call.allowed)
        remaining = call.end - time.monotonic()
        if remaining <= 0:
            raise FetchFailedError("total time limit passed")
        conn = _connection(parts, address, port, min(call.timeout, remaining))
        cut, cutter = _start_cutter(conn, remaining)
        try:
            got = _exchange(conn, parts, call, cut)
        except (OSError, http.client.HTTPException) as exc:
            raise _failure(exc, cut) from exc
        finally:
            cutter.cancel()
            conn.close()
        if not isinstance(got, str):
            return got
        if hop == call.max_redirects:
            raise FetchRefusedError("too many redirects")
        url = urllib.parse.urljoin(url, got)
    raise FetchRefusedError("too many redirects")  # unreachable


def _charset(header: str) -> str:
    """The charset parameter of a Content-Type header (utf-8 when absent)."""
    charset = "utf-8"
    for piece in header.split(";")[1:]:
        key, _, value = piece.partition("=")
        if key.strip() == "charset" and value.strip():
            charset = value.strip().strip("\"'")
    return charset


def _decode(raw: bytes, charset: str) -> str:
    try:
        return raw.decode(charset, errors="replace")
    except LookupError:
        return raw.decode("utf-8", errors="replace")


def fetch_text(url: str, allow_hosts: Iterable[str] = (), deadline: float | None = None) -> str:
    """The visible text of a page, through `fetch_raw`: 3 redirects at most; 2 MB read at most (8 MB for a PDF, which
    `pdftotext` reads when installed; else it is not checked); any other non-text type is not checked."""
    pdf = False

    def limit_for(ctype: str) -> int:
        nonlocal pdf
        pdf = ctype == "application/pdf" and pdftotext_installed()
        if not (pdf or _is_text_type(ctype)):
            raise NotCheckedError(f"not checked: {ctype or 'unknown type'}")
        return MAX_PDF_BYTES if pdf else MAX_BYTES

    raw, header = fetch_raw(url, limit_for, allow_hosts=allow_hosts, deadline=deadline)
    if pdf:
        return _pdf_text(raw)
    text = _decode(raw, _charset(header))
    ctype = header.split(";")[0].strip()
    return html_text(text) if ctype in {"text/html", "application/xhtml+xml"} else text
