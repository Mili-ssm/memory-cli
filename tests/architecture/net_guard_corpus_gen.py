"""Generates `net_guard_corpus.json`: Python's verdicts on addresses, URLs and redirect joins for the Rust address
guard (`rust/mem-core/src/net`).

The inputs are deterministic (fixed seed). The verdicts come from `memory_cli.research.web` itself, with a fake
resolver, once per Python version: the corpus keeps both columns because CPython 3.12 and 3.15 differ in places
(`urljoin(base, "?")`, `;params`). The Rust guard must refuse whatever either version refuses.

    python tests/architecture/net_guard_corpus_gen.py write      # runs under 3.12 (uv) and this Python, rewrites the file
    python tests/architecture/net_guard_corpus_gen.py verdicts   # this Python's verdicts as JSON on stdout
"""

# ruff: file-ignore[ambiguous-unicode-character-string]  # the corpus needs look-alike characters

from __future__ import annotations

import ipaddress
import json
import random
import socket
import subprocess
import sys
import urllib.parse
from pathlib import Path
from unittest import mock

from memory_cli.research import web

CORPUS = Path(__file__).with_name("net_guard_corpus.json")
SEED = 20261216
# the answers of Rust's `FakeResolver`, by host prefix
CANNED = {
    "empty.": [],
    "private.": ["10.0.0.1"],
    "v6private.": ["fd00::1"],
    "mixed.": ["93.184.216.34", "10.0.0.1"],
}
PUBLIC = "93.184.216.34"


def _fake_getaddrinfo(host: str, port: int, type: int = 0) -> list[tuple]:  # ruff: ignore[builtin-argument-shadowing]
    try:
        ipaddress.ip_address(host.split("%", maxsplit=1)[0])
        answers = [host]
    except ValueError:
        if host.startswith("fail."):
            raise OSError(-2, "Name or service not known") from None
        answers = next((a for prefix, a in CANNED.items() if host.startswith(prefix)), [PUBLIC])
    return [(socket.AF_INET, type, 0, "", (a, port)) for a in answers]


# ---------------------------------------------------------------- address inputs


def _v4(value: int) -> str:
    return str(ipaddress.IPv4Address(value & 0xFFFFFFFF))


def _v4_samples(rng: random.Random) -> list[int]:
    """Edges of every IPv4 special-purpose network, +-1, and random addresses."""
    consts = ipaddress.IPv4Address._constants  # type: ignore[attr-defined]
    nets = [
        *consts._private_networks,
        *consts._private_networks_exceptions,
        consts._public_network,
        consts._multicast_network,
        ipaddress.ip_network("192.0.0.0/29"),
    ]
    values: set[int] = set()
    for net in nets:
        first, last = int(net.network_address), int(net.broadcast_address)
        values.update(
            v
            for v in (first - 1, first, last, last + 1, (first + last) // 2)
            if 0 <= v <= 0xFFFFFFFF
        )
    values.update({
        0,
        1,
        0x7F000001,
        0x08080808,
        0x5DB8D822,
        0xFFFFFFFF,
        0xE0000001,
        0xEFFFFFFF,
        0xF0000000,
    })
    values.update(rng.getrandbits(32) for _ in range(120))
    return sorted(values)


def _v6_networks() -> list[ipaddress.IPv6Network]:
    consts = ipaddress.IPv6Address._constants  # type: ignore[attr-defined]
    extra = [
        "64:ff9b::/96", "::/96", "::ffff:0:0/96", "2002::/16", "2001::/32", "2000::/3", "5f00::/16", "ff00::/8",
        "2620:4f:8000::/48", "2001:200::/23", "2a00::/12", "100::/8", "fec0::/10",
    ]  # fmt: skip
    return [
        *consts._private_networks,
        *consts._private_networks_exceptions,
        *consts._reserved_networks,
        consts._linklocal_network,
        consts._multicast_network,
        *map(ipaddress.IPv6Network, extra),
    ]


def _embedded_forms(value: int, rng: random.Random) -> list[str]:
    """One IPv6 address per form `_embedded_v4` reads, each carrying the IPv4 address `value`."""
    hi, lo = (value >> 16) & 0xFFFF, value & 0xFFFF
    dotted = _v4(value)
    return [
        f"::ffff:{dotted}",
        f"::ffff:{hi:x}:{lo:x}",
        f"::{dotted}",
        f"::{hi:x}:{lo:x}",
        f"64:ff9b::{dotted}",
        f"64:ff9b::{hi:x}:{lo:x}",
        f"64:ff9b:1::{hi:x}:{lo:x}",
        f"2002:{hi:x}:{lo:x}::",
        f"2002:{hi:x}:{lo:x}:1:2:3:4:5",
        f"2001:0:{hi:x}:{lo:x}:1:2:{hi ^ 0xFFFF:x}:{lo ^ 0xFFFF:x}",  # Teredo server = value
        f"2001:0:{rng.getrandbits(16):x}:{rng.getrandbits(16):x}::{hi ^ 0xFFFF:x}:{lo ^ 0xFFFF:x}",  # client = value
        f"2001:0:808:808:0:0:{hi ^ 0xFFFF:x}:{lo ^ 0xFFFF:x}",  # public server, client = value
    ]


def _v6_edges(rng: random.Random) -> list[str]:
    out = []
    for net in _v6_networks():
        first, last = int(net.network_address), int(net.broadcast_address)
        values = (
            first - 1,
            first,
            first + 1,
            last - 1,
            last,
            last + 1,
            (first + last) // 2,
            rng.randint(first, last),
        )
        out.extend(str(ipaddress.IPv6Address(v)) for v in values if 0 <= v < 1 << 128)
    return out


def _v6_random(rng: random.Random) -> list[str]:
    out = [str(ipaddress.IPv6Address(rng.getrandbits(128))) for _ in range(300)]
    out += [str(ipaddress.IPv6Address((0x2 << 124) | rng.getrandbits(125))) for _ in range(200)]
    for prefix, bits in (
        (0x2001, 16),
        (0x2002, 16),
        (0xFE80, 16),
        (0xFC, 8),
        (0x0064FF9B, 32),
        (0, 0),
    ):
        out += [
            str(ipaddress.IPv6Address((prefix << (128 - bits)) | rng.getrandbits(128 - bits)))
            for _ in range(40)
        ]
    return out


SPELLINGS = [
    "::1", "0:0:0:0:0:0:0:1", "0000:0000:0000:0000:0000:0000:0000:0001", "::FFFF:127.0.0.1", "::Ffff:7f00:1", "1::", "::",
    "0::0", "FE80::1", "2001:DB8::1", "2606:4700:4700::1111", "2001:4860:4860::8888",
]  # fmt: skip

ZONES = ["1", "eth0", "", "%", "a%b", "é", " ", "0"]

NOT_ADDRESSES = [
    "", " ", "1.2.3", "1.2.3.4.5", "01.2.3.4", "1.2.3.256", "1.2.3.-1", "1.2.3.4/32", "+1.2.3.4", "1.2.3.4 ", " 1.2.3.4",
    "１.２.３.４", "1.2.3.٤", "0x7f.0.0.1", "127.1", "2130706433", ":::", "::1::", "1:2:3:4:5:6:7:8:9",
    "1:2:3:4:5:6:7", "::g", "12345::", "::ffff:1.2.3", ":1::2", "1::2:", "1:::2", "[::1]", "::1/128", "localhost",
    "example.com", "1.2.3.4%", "%eth0", "::ffff:01.2.3.4", "::1.2.3.4.5", "::ffff:1.2.3.4:5", "1:2:3:4:5:6:1.2.3.4:5",
    "1:2:3:4:5:6:7:1.2.3.4", "::1\n", "::1\x00", "ｆｅ80::1",
]  # fmt: skip


def addresses(rng: random.Random) -> list[str]:
    out: dict[str, None] = {}
    v4s = _v4_samples(rng)
    for value in v4s:
        out.update(dict.fromkeys([_v4(value), *_embedded_forms(value, rng)]))
    out.update(dict.fromkeys([*_v6_edges(rng), *_v6_random(rng), *SPELLINGS]))
    # zone ids (getaddrinfo prints them for link-local addresses): split off at the first '%'
    out.update(dict.fromkeys(f"{text}%eth0" for text in rng.sample(list(out), 150)))
    for text in (
        "fe80::1",
        "2606:4700:4700::1111",
        "::1",
        "::ffff:10.0.0.1",
        "8.8.8.8",
        "10.0.0.1",
    ):
        out.update(dict.fromkeys(f"{text}%{zone}" for zone in ZONES))
    # text that is not an address: Python raises ValueError, Rust must say "not public"
    out.update(dict.fromkeys(NOT_ADDRESSES))
    return list(out)


# ---------------------------------------------------------------- URL inputs

SCHEMES = [
    "http", "https", "HTTP", "HtTpS", "ftp", "file", "javascript", "", "http ", " http", "\thttp", "ht\ttp", "http\n",
    "\x00http", "h ttp", "1http", "+http", "ｈttp", "http+x", "gopher",
]  # fmt: skip
SEPS = ["://", ":/", ":", ":///", "://", "://", ":\\\\", ":/\\", ":\\/", "//"]
USERINFOS = [
    "",
    "",
    "",
    "",
    "u@",
    "u:p@",
    "@",
    ":@",
    "u:@",
    ":p@",
    "u\\@",
    "a@b@",
    "u%40x@",
    "a\\b@",
    "u[x]@",
]
HOSTS = [
    "example.com", "EXAMPLE.com", "Example.COM.", "a.b-c_d.example", "localhost", "127.0.0.1", "0.0.0.0", "10.1.2.3",
    "169.254.169.254", "100.64.0.1", "192.0.0.9", "8.8.8.8", "93.184.216.34", "2130706433", "0x7f.1", "0177.0.0.1",
    "127.1", "1.2.3", "[::1]", "[::]", "[::ffff:127.0.0.1]", "[::FFFF:7f00:1]", "[2606:4700:4700::1111]",
    "[2001:db8::1]", "[fe80::1]", "[fe80::1%eth0]", "[fe80::1%25eth0]", "[fe80::1%]", "[fe80::1%a%b]", "[FE80::1%ETH0]",
    "[64:ff9b::7f00:1]", "[2002:7f00:1::]", "[::1", "::1]", "[::1]]", "[[::1]]", "[127.0.0.1]", "[v1.x]", "[v.x]",
    "[vFF.y]", "[]", "[x]", "[::1]x", "x[::1]", "[::1]:", "[::1]:80", "[::1]:0", "[::1]:99999", "[::1]:x",
    "a b", "a%20b", "ex%61mple.com", "%65xample.com", "exa\\mple.com", "example.com\\.evil.com", "example.com\\",
    "\\example.com", "ex;ample.com", "ex!ample.com", "ex'ample.com", "ex(ample).com", "ex,ample.com", "ex=ample.com",
    "ex~ample.com", "exämple.com", "例え.jp", "xn--n3h.com", "ｅxample.com", "example.com。evil",
    "example℀.com", "ex℀ample", "example.com\x7f", "ex\x01ample.com", "ex\x0bample.com", "ex\x0campl.com",
    "ex\x1fample.com", "ex\u0085ample.com", "fail.example", "empty.example", "private.example", "v6private.example",
    "mixed.example", "localhost.", "..", ".", "", "-", "_", "a" * 70, ("a" * 63 + ".") * 5, "ex.com.", "0", "00",
    "1.1.1.1", "01.1.1.1", "1.1.1.1.", "::1", "1:2", "a:b", "a:80:90",
]  # fmt: skip
PORTS = [
    "", "", "", ":", ":80", ":443", ":8080", ":0", ":00", ":00080", ":65535", ":65536", ":99999", ":99999999999999999999",
    ":-1", ":+80", ":8 0", ":80 ", ": 80", ":x", ":0x50", ":1e2", ":8.0", ":٨٠", ":１２", ":²",
    ":80:80", ":80x", ":" + "9" * 5000, "::", ":\t80", ":8\n0",
]  # fmt: skip
TAILS = [
    "", "", "/", "/p", "/p?q=1", "?q", "#f", "/#f", "?", "/?#", "\\", "/\\evil.com", "\\evil.com", "/%2e%2e/",
    "/path;params", "/é", "/\x00", " ", "/ x", "\n", "?@evil.com", "#@evil.com", "/@evil.com", ";@evil.com",
]  # fmt: skip
NOT_URLS = [
    "", " ", "example.com", "//example.com", "/path", "?q", "#f", "http:example.com", "http:/example.com", "http:",
    "http://", "http:///", "http:///example.com", "http:////example.com", "https://?", "https://#", "https://:80",
    "https://@", "https://@/", "https://u@/", "https://:@", "mailto:a@b", "data:text/plain,x",
    "http://example.com:80:80", "HTTP://EXAMPLE.COM", "http://EXAMPLE.com:0080/",
]  # fmt: skip
CONTROLS = [
    "\x00",
    "\x01",
    "\t",
    "\n",
    "\x0b",
    "\x0c",
    "\r",
    "\x1f",
    " ",
    "\x7f",
    "\x85",
    "\xa0",
    " ",
    "\u200b",
]
ALLOWED = ("private.example", "localhost", "127.0.0.1", "::1", "10.0.0.5", "mixed.example")
MUTATION_BASES = [
    "http://example.com/",
    "https://u:p@example.com:8080/a?b#c",
    "http://[fe80::1%eth0]:81/",
    "http://10.0.0.1:80/",
]
MUTATION_ALPHABET = [
    "@",
    ":",
    "\\",
    "[",
    "]",
    "%",
    "/",
    "?",
    "#",
    ".",
    "é",
    " ",
    "\t",
    "0",
    "x",
    "-",
    ";",
    "&",
]


def _row(url: str, hop: int = 0, allowed: tuple[str, ...] = ()) -> dict:
    return {"url": url, "hop": hop, "allowed": list(allowed)}


def _random_urls(rng: random.Random) -> list[str]:
    out = []
    for _ in range(1500):
        scheme = rng.choice(SCHEMES) if rng.random() < 0.35 else rng.choice(["http", "https"])
        sep = rng.choice(SEPS) if rng.random() < 0.3 else "://"
        out.append(
            scheme
            + sep
            + rng.choice(USERINFOS)
            + rng.choice(HOSTS)
            + rng.choice(PORTS)
            + rng.choice(TAILS)
        )
    return out


def _framed_urls() -> list[str]:
    out = [
        f"{frame}{host}{tail}"
        for host in HOSTS
        for frame, tail in (("http://", "/"), ("https://", ""))
    ]
    for port in PORTS:
        out += [
            f"http://example.com{port}/",
            f"https://[::1]{port}/",
            f"https://private.example{port}/",
        ]
    out += [f"http://{userinfo}example.com/" for userinfo in USERINFOS]
    out += [f"{scheme}://example.com/" for scheme in SCHEMES]
    return out


def _control_urls() -> list[str]:
    forms = (
        "{c}http://example.com/", "http://{c}example.com/", "http://example.com{c}/", "http://example.com:80{c}/",
        "http://example.com{c}:80/", "http{c}://example.com/", "http://[::1{c}]/", "http://u{c}@example.com/",
    )  # fmt: skip
    return [form.format(c=control) for control in CONTROLS for form in forms]


def _mutated_urls(rng: random.Random) -> list[str]:
    out = []
    for _ in range(400):
        chars = list(rng.choice(MUTATION_BASES))
        for _ in range(rng.randint(1, 3)):
            pos = rng.randrange(len(chars) + 1)
            if rng.random() < 0.3:
                del chars[min(pos, len(chars) - 1)]
            else:
                chars.insert(pos, rng.choice(MUTATION_ALPHABET))
        out.append("".join(chars))
    return out


def urls(rng: random.Random) -> list[dict]:
    texts = [*_random_urls(rng), *_framed_urls(), *NOT_URLS, *_control_urls(), *_mutated_urls(rng)]
    rows = [_row(text) for text in texts]
    # `allow`: an allowed host passes on hop 0 only; the case of the host counts
    for host in (
        "private.example",
        "PRIVATE.example",
        "localhost",
        "127.0.0.1",
        "[::1]",
        "10.0.0.5",
        "mixed.example",
    ):
        rows += [
            _row(f"http://{host}/", hop, allowed) for hop in (0, 1) for allowed in (ALLOWED, ())
        ]
    seen: set[str] = set()
    unique = []
    for row in rows:
        key = json.dumps(row, sort_keys=True)
        if key not in seen:
            seen.add(key)
            unique.append(row)
    return unique


# ---------------------------------------------------------------- join inputs

JOIN_BASES = [
    "http://example.com/a/b/c?x=1#f", "https://example.com", "https://example.com/", "http://example.com/dir/",
    "http://example.com/a;p/b;q?z", "http://example.com:8080/x", "http://[::1]:8080/a/b", "http://u:p@example.com/",
    "http://example.com/a/b/c;p", "ftp://example.com/x", "file:///etc/x", "HTTP://EXAMPLE.com/Q", "http://example.com?q=1",
    "http://example.com/a?q=1#frag", "http:/example.com/a", "http:example.com/a", "/rel/base", "", "example.com/x",
    "http://[::1/x", "http://[fe80::1%eth0]/p", " http://example.com/ws", "http://example.com/a\\b",
]  # fmt: skip
JOIN_RELS = [
    "", "?", "?x=2", "#g", "/abs", "/abs/../x", "rel", "rel/", "./rel", "../rel", "../../../up", "..", ".", "./", "../",
    "//other.com/p", "//other.com", "//10.0.0.1/", "//[::1]/", "//u@other.com/", "//other.com:99999/", "//", "///",
    "http://other.com/", "https://other.com:444/x?y#z", "HTTP://OTHER.com", "ftp://x/y", "javascript:alert(1)",
    "mailto:a@b", "http:other", "http:/other", "http:", "https:", "x;p", "x;p/y", "a;b?c", "/;p", "?a;b", ";p",
    "//é.com/", "//other.com\\@evil.com/", "\\\\other.com/", "/\\other.com", "/\\/other.com", "\\",
    "http:\\\\other.com", "//[::1", "//[v1.x]/", " //other.com/", "\t/ab", "/a\nb", "//other.com/%2e%2e/",
    "a/b/../../../c", "a//b///c", "#", "?#", "x?", "x#", "/x?", "/x#", "http://other.com?", "http://other.com#",
]  # fmt: skip


def joins(rng: random.Random) -> list[dict]:
    rows = [{"base": b, "rel": r} for b in JOIN_BASES for r in JOIN_RELS]
    rng.shuffle(rows)
    return rows


# ---------------------------------------------------------------- verdicts (this Python)


def _guard(url: str, hop: int, allowed: list[str]) -> str:
    try:
        parts, address, port = web._checked_address(url, hop, set(allowed))
    except web.FetchFailedError as exc:
        return f"failed\t{exc}"
    except web.FetchRefusedError as exc:
        return f"refused\t{exc}"
    except ValueError as exc:
        return f"error\t{type(exc).__name__}"
    return f"ok\t{parts.hostname}\t{port}\t{address}"


def _public(text: str) -> str:
    try:
        return "public" if web._public(text) else "private"
    except ValueError:
        return "error"


def _join(base: str, rel: str) -> dict:
    try:
        joined = urllib.parse.urljoin(base, rel)
    except ValueError as exc:
        return {"joined": None, "guard": f"error\t{type(exc).__name__}"}
    return {"joined": joined, "guard": _guard(joined, 1, [])}


def verdicts(inputs: dict) -> dict:
    with mock.patch.object(socket, "getaddrinfo", _fake_getaddrinfo):
        return {
            "addresses": [_public(text) for text in inputs["addresses"]],
            "urls": [_guard(r["url"], r["hop"], r["allowed"]) for r in inputs["urls"]],
            "joins": [_join(r["base"], r["rel"]) for r in inputs["joins"]],
        }


def make_inputs() -> dict:
    rng = random.Random(SEED)
    return {"addresses": addresses(rng), "urls": urls(rng), "joins": joins(rng)}


def _run(python: list[str]) -> dict:
    out = subprocess.run(
        [*python, str(Path(__file__)), "verdicts"],
        check=True,
        capture_output=True,
        text=True,
        cwd=CORPUS.parents[2],
    )
    return json.loads(out.stdout)


def write() -> None:
    results = {
        "3.12": _run([
            "uv",
            "run",
            "--python",
            "3.12",
            "--no-project",
            "--with-editable",
            ".",
            "python",
        ]),
        "current": _run([sys.executable]),
    }
    corpus = {
        "note": "generated by net_guard_corpus_gen.py; one verdict column per Python ('current' ran `write`)",
        "current_python": f"{sys.version_info.major}.{sys.version_info.minor}",
        **make_inputs(),
        "verdicts": results,
    }
    text = json.dumps(corpus, ensure_ascii=True, indent=0, separators=(",", ":")) + "\n"
    CORPUS.write_text(text, newline="\n", encoding="ascii")


if __name__ == "__main__":
    if sys.argv[1:] == ["write"]:
        write()
    elif sys.argv[1:] == ["verdicts"]:
        sys.stdout.write(json.dumps(verdicts(make_inputs())))
    else:
        sys.exit(__doc__)
