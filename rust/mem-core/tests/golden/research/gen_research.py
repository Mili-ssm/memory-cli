# ruff: file-ignore[ambiguous-unicode-character-string,manual-list-comprehension,implicit-string-concatenation-in-collection-literal,function-uses-loop-variable,pytest-patch-with-lambda]
# A generator of test data: the ambiguous characters are the hostile corpus, the loops build tables, and the fake
# `fetch_raw` closes over the case on purpose.
"""Writes `cases.json`: what Python 3.12 answers for the cases of `tests/research_goldens.rs`.

Run from the repository root, on Python 3.12 (Unicode 15.0), so the file does not depend on the machine's Python:

    PYTHONPATH=. uv run --python 3.12 --no-project --with pyyaml python \
        rust/mem-core/tests/golden/research/gen_research.py

The inputs are the cases of tests/research/test_research_checks.py, test_web_text.py and
test_search_output_parsers.py (the parts that are decisions, not sockets) and a hostile corpus for the gate
(what may leave the machine): each refusal beside its harmless neighbours. Every output is what the Python function
returned; nothing here is written by hand.
"""

import json
import sys
import tempfile
from pathlib import Path
from unittest import mock

from memory_cli.research import checks as rc
from memory_cli.research import web

OUT = Path(__file__).with_name("cases.json")
assert sys.version_info[:2] == (3, 12), "the goldens are Python 3.12's"

TERMS = (
    "# comment\n\nZorbco\nCafé Münch\nMass\nstrasse\nistanbul\nKelvin\n"
    "soft: Plumbus\nsoft[note]: Gizmo\nsoft[finding]: Widget\n"
)
LONG = "The invented gadget survives ten thousand folding cycles"
HANDLE = "attention-replaces-recurrence"
TOKEN = "ghp_" + "a" * 36


def with_list(kind):
    """An environment whose forbidden-terms list is the corpus list (`terms`), unreadable (`bad`) or missing."""
    folder = Path(tempfile.mkdtemp())
    if kind != "none":
        target = folder / "agent-memory"
        target.mkdir()
        (target / "forbidden-terms").write_bytes(
            TERMS.encode() if kind == "terms" else b"\xff\xfe\x00bad"
        )
    return {"XDG_CONFIG_HOME": str(folder)}


def klass(reason):
    """The kind of a gate reason, so Rust may word it its own way."""
    if reason is None:
        return None
    for key in (
        "secret",
        "forbidden-terms list",
        "forbidden term",
        "not a global",
        "bad shape",
        "empty",
    ):
        if key in reason:
            return key
    return reason


# ---- the gate ----

# (text, why it is in the corpus); a hit in Python is a refusal
HOSTILE = [
    "What does Zorbco ship?",
    "what does zorbco ship?",
    "WHAT DOES ZORBCO SHIP?",
    "What does Zórbco ship?",
    "What does Zo\u0301rbco ship?",
    "What does Z\u0336orbco ship?",
    "What does \uff3a\uff4f\uff52\uff42\uff43\uff4f ship?",
    "What does Zor\u200bbco ship?",
    "What does Zor\u00adbco ship?",
    "What does Zor bco ship?",
    "What does Zorb\u0441o ship?",
    "Zorbco\nships",
    "Zor\nbco",
    "cafe\nmunch is closed",
    "CAFE   MUNCH",
    "Café\u00a0Münch",
    "Caf\u00e9 M\u00fcnch",
    "Cafe\u0301 Mu\u0308nch",
    "Maſſ of the star",
    "The Straße is long",
    "STRASSE",
    "İstanbul is large",
    "ISTANBUL",
    "30 \u212a\u0065lvin",
    "KELVIN",
    "Plumbus is soft",
    "A gizmo for notes",
    "A widget for findings",
    "A Zorbc",
    "Z o r b c o",
    "an unassigned \U0001e6f5 character beside Zorbco",
    "an unassigned \U0001e6f5 character alone",
    "a private use \ue000 character",
    "a lone combining \u0301 mark",
    "emoji \U0001f600 and Zorbco",
    f"Use token {TOKEN} for it",
    f"token {TOKEN[:-1]}",
    "AKIAABCDEFGHIJKLMNOP",
    "AKIAabcdefghijklmnop",
    "AKIAABCDEFGHIJKLMNO",
    "AKIA\uff21\uff22\uff23DEFGHIJKLMNOPQ",
    "-----BEGIN RSA PRIVATE KEY-----",
    "-----BEGIN PUBLIC KEY-----",
    "sk-" + "a" * 20,
    "sk-" + "a" * 19,
    "risk-" + "a" * 30,
    "xoxb-1234567890-abcdef",
    "xoxb-123",
    "see https://user:pw@example.com/x",
    "see https://example.com/user:pw",
    "password = hunter2hunter2",
    "password: <changeme>",
    "password=xxxxxxxx",
    "api_key: 'abcdefgh1234'",
    "API-KEY=abcdefgh",
    "token = abc",
    "secret\uff1d12345678",
    "A plain question about folding cycles?",
    "What is the capital of France?",
    "",
    "   ",
]


def gate_cases():
    out = []
    for kind in ("terms", "none", "bad"):
        env = with_list(kind)
        for text in HOSTILE:
            out.append({
                "list": kind,
                "text": text,
                "question": klass(rc.question_problem(text, env)),
                "claim": klass(
                    rc.web_input("q", [{"handle": "h", "claim": text}], env).dropped[0]["reason"]
                    if rc.web_input("q", [{"handle": "h", "claim": text}], env).dropped
                    else None
                ),
            })
    return out


NOTES = [
    {"handle": "a", "claim": "Folding cycles matter."},
    {"handle": "b", "claim": f"Use token {TOKEN} for it"},
    {"handle": "c", "claim": "Zorbco ships this"},
    {"handle": "d", "claim": "A local fact", "scope": "project"},
    {"handle": "e", "claim": "   "},
    {"handle": "f", "claim": "  spaced \n out\tclaim  ", "scope": "global"},
    {"handle": "g", "claim": "x", "scope": None},
    {"handle": "h", "claim": "x", "scope": 1},
    {"handle": "", "claim": "empty handle"},
    {"handle": 5, "claim": "int handle"},
    {"handle": "i", "claim": ["list"]},
    {"claim": "no handle"},
    {"handle": "j"},
    "junk",
    ["a", "b"],
    None,
    {"handle": "k", "claim": "a Plumbus claim"},
    {"handle": "l", "claim": "a Widget claim"},
]


def web_input_cases():
    out = []
    for kind in ("terms", "none", "bad"):
        env = with_list(kind)
        got = rc.web_input("What is the cycle limit?", NOTES, env)
        out.append({
            "list": kind,
            "question": "What is the cycle limit?",
            "notes": NOTES,
            "items": got.items,
            "dropped": [{"handle": d["handle"], "class": klass(d["reason"])} for d in got.dropped],
        })
    return out


# ---- replies, ids, text ----

REPLIES = [
    '[{"item": "q"}]',
    'Here you go:\n```json\n[{"item": "q"}]\n```\nDone.',
    "```\n[1, 2]\n```",
    "```js  \t\n[3]```",
    "```json[3]\n```",
    "````\n[4]\n````",
    "``` x\n[5]\n```\n```\n[6]\n```",
    "```\n```",
    "```\nnot json\n```\n[7]",
    "Found some pages",
    '{"item": "q"}',
    "",
    "   ",
    "```\nnot json\n```",
    "[1, 2",
    "[]",
    "null",
    "[NaN]",
    "[Infinity, -Infinity]",
    '[{"a": 1, "a": 2}]',
    '["\\u00e9\\ud83d\\ude00"]',
    "[1e999]",
    "[" * 200 + "]" * 200,
    "\ufeff[1]",
    "[1]\n\n\n",
    "\u00a0[1]\u00a0",
    '[{"item": "q", "url": "http://p/1", "stance": "supports", "source_kind": "official"}]',
]


def reply_cases():
    out = []
    for text in REPLIES:
        try:
            got = rc.parse_web_reply(text)
            out.append({"text": text, "rows_json": None if got is None else json.dumps(got)})
        except RecursionError:
            out.append({"text": text, "error": "recursion"})
    return out


ITEMS = [
    {"kind": "question", "text": "How many folding cycles does the gadget survive?"},
    {"kind": "claim", "handle": HANDLE, "text": LONG},
    {"kind": "claim", "handle": "b", "text": "t"},
    {"kind": "question", "text": "again?"},
]

QUOTE_TEXTS = [
    "He said “the  gadget survives” — ten\nthousand cycles",
    "\u2018a\u2019 \u201a \u201b \u2032 \u201c\u201d\u201e\u201f\u2033",
    "\u2010\u2011\u2012\u2013\u2014\u2015\u2212-",
    "\uff21\uff22\uff23 \ufb01 \u00bd \u2460 \u2126",
    "a\u00a0b\u2003c\x1c\x1d\x85d",
    "e\u0301 \u1e9b\u0323",
    "\ud55c\u1112\u1161\u11ab",
    "",
    "  ",
    "x\u0344y",
    "\U0001e6f5",
    "\u0378",
]


def normalize_cases():
    out = []
    for text in QUOTE_TEXTS:
        out.append({"text": text, "out": rc.normalize(text)})
    return out


PAGE = (
    "Intro words about nothing relevant at all.\n\n"
    "The gadget survives ten thousand folding cycles in the lab.\n\n"
    "The gadget colour is red.\n\n" + "gadget folding cycles " * 40
)
SELECT = [
    (PAGE, "gadget folding cycles survives", 1000),
    (PAGE, "gadget folding cycles survives", 3000),
    (PAGE, "gadget folding cycles survives", 19),
    (PAGE, "gadget folding cycles survives", 20),
    ("Nothing in common with it.", "gadget", 3000),
    ("short\n\nThe gadget survives many cycles of folding here.", "gadget cycles", 3000),
    (
        "one gadget cycles line here ok\ntwo gadget line is here ok ok\nthree nothing in here at all",
        "gadget cycles",
        3000,
    ),
    (
        "para one gadget cycles are here\n \t \n para two gadget is here again ok\n\r\n\n para three gadget cycles x",
        "gadget cycles",
        3000,
    ),
    ("a\n\n\n\nThe gadget survives many cycles of folding here.\n\n", "gadget", 3000),
    (
        "The caf\u00e9 gadget survives long enough in here\n\nThe CAFE gadget survives long enough here",
        "cafe GADGET",
        3000,
    ),
    ("The \uff47\uff41\uff44\uff47\uff45\uff54 survives long enough in here", "gadget", 3000),
    (
        "The gadget \U0001e6f5 survives long enough in here\n\nThe gadget survives long enough in there",
        "gadget",
        3000,
    ),
    ("The \u212a gadget survives long enough in here", "k gadget", 3000),
    (
        "The gadget survives long enough in here\x85The gadget in another para long enough\u2028x",
        "gadget",
        3000,
    ),
    ("Aaaa gadget " * 400, "gadget", 3000),
    ("x gadget " * 20 + "\n\n" + "y gadget " * 20, "gadget gadget", 100),
    (
        "The gadget survives; the gadgets do not survive though 1234 years",
        "gadget 1234 survive",
        3000,
    ),
]


def select_cases():
    return [
        {"page": p, "text": t, "limit": n, "out": rc.select_passages(p, t, n)} for p, t, n in SELECT
    ]


# ---- check_rows ----

ITEMS_BY_ID = {"q": ITEMS[0], "c1": ITEMS[1]}


def row(**kw):
    return {
        "item": "c1",
        "url": "http://p/1",
        "stance": "supports",
        "source_kind": "official",
        **kw,
    }


def page_of(url):
    return {
        "http://p/refused": ("refused", "non-public address"),
        "http://p/pdf": ("not_checked", "not checked: application/pdf"),
        "http://p/down": ("failed", "HTTP 500"),
        "http://p/off": "A page about something else entirely, nothing shared.",
        "http://p/utf": "intro\n\nThe invented gadget \u212a survives ten thousand folding cycles\n\nend",
    }.get(url, f"intro\n\n{LONG} in the lab\n\nthe end of it all")


ROW_SETS = {
    "reasons": (
        [
            row(),
            row(stance="contradicts"),
            row(),
            row(url="http://p/refused"),
            row(url="http://p/pdf"),
            row(url="http://p/down"),
            row(url="http://p/off"),
            row(stance="neutral"),
            row(source_kind="blog"),
            row(item="zz"),
            "junk",
            row(url="http://p/capped"),
        ],
        5,
    ),
    "caps": (
        [row(url=f"http://p/{i}") for i in range(5)]
        + [row(url="http://p/0", stance="contradicts")],
        2,
    ),
    "row limit": (
        [row(url="http://p/same", source_kind=k) for k in ("official", "paper", "other")] * 10
        + [row(url="http://p/late")],
        2,
    ),
    "shapes": (
        [
            None,
            5,
            [],
            {"item": 1},
            row(item=""),
            row(url="  "),
            row(stance=None),
            row(source_kind=3),
            row(stance="Supports"),
            row(item="q", url="http://p/q"),
            row(item="c1", url="http://p/\u00e9"),
        ],
        5,
    ),
    "utf": ([row(url="http://p/utf")], 5),
    "none": ([], 5),
}


def check_cases():
    out = []
    for name, (rows, max_urls) in ROW_SETS.items():
        calls, served = [], {}

        def fetch(url, calls=calls, served=served):
            calls.append(url)
            got = served[url] = page_of(url)
            if isinstance(got, tuple):
                raise {
                    "refused": web.FetchRefusedError,
                    "not_checked": web.NotCheckedError,
                    "failed": web.FetchFailedError,
                }[got[0]](got[1])
            return got

        got = rc.check_rows(rows, ITEMS_BY_ID, fetch=fetch, max_urls=max_urls)
        out.append({
            "name": name,
            "rows": rows,
            "max_urls": max_urls,
            "calls": calls,
            "served": served,
            "entries": got.entries,
            "pages": list(got.pages.items()),
            "dropped": got.dropped,
        })
    # the item budget (12000 characters over all the pages of one item) and the page budget (3000)
    page = "\n\n".join(f"The gadget survives cycle number {i} of the test." for i in range(400))
    rows = [
        row(url="http://p/a"),
        row(url="http://p/b"),
        row(url="http://p/c", stance="contradicts"),
        row(url="http://p/d", stance="contradicts"),
        row(url="http://p/e"),
    ]
    got = rc.check_rows(rows, ITEMS_BY_ID, fetch=lambda u: page, max_urls=5)
    out.append({
        "name": "budget",
        "rows": rows,
        "max_urls": 5,
        "calls": [r["url"] for r in rows],
        "served": {r["url"]: page for r in rows},
        "entries": got.entries,
        "pages": list(got.pages.items()),
        "dropped": got.dropped,
    })
    return out


# ---- finding_problem ----

FINDINGS = [
    ("It reaches 28.4 BLEU on the task here", "It reaches 28.4 BLEU on the task here, they say"),
    ("It reaches 28 BLEU on the task here", "It reaches 28.4 BLEU on the task here"),
    (
        "The gadget survives ten thousand folding cycles",
        "The gadget does not survive ten thousand folding cycles",
    ),
    (
        "The cache is enabled by default in every release",
        "The cache is disabled by default in every release",
    ),
    (
        "The cache is enabled by default",
        "Caching is described below. The cache is enabled by default. It is never shared, and no entry is kept without a key.",
    ),
    (
        "The gadget reports 30.1 BLEU on the task.",
        LONG + " in the lab, 28.4 BLEU were reported on the task",
    ),
    (LONG + " and also floats on water while glowing brightly purple.", LONG + " in the lab"),
    ("Version 3.10 is required", "Version 3.1 is required"),
    ("Version 3.1 is required", "Version 3.10 is required, 3.1 too"),
    ("It costs 1,000 units here", "It costs 1,000 units here"),
    ("It costs 1,000 units here", "It costs 1000 units here"),
    ("It costs 1. units here", "It costs 1.units here"),
    ("It costs \u0663 units here", "It costs 3 units here"),
    ("It costs \uff13 units here", "It costs 3 units here"),
    ("It costs \u00b2 units here ok", "It costs 2 units here ok"),
    ("The widget can work here", "The widget cannot work here"),
    ("The widget works here today", "A note.  The widget fails here today! Other."),
    ("The widget works here today", "The widget works here today?\u00a0\u2003It fails there"),
    ("a b", "a b"),
    ("", ""),
    ("The caf\u00e9 gadget survives long enough", "The CAFE gadget survives long enough here"),
    ("The \U0001e6f5 gadget survives long enough", "The gadget survives long enough"),
    ("The gadget survives long enough", "The \U0001e6f5 gadget survives long enough"),
    ("The gadget will start", "The gadget will stop"),
    ("The gadget isn't enabled here", "The gadget is enabled here"),
    ("The gadget isn\u2019t enabled here", "The gadget is enabled here"),
]


def finding_cases():
    return [{"claim": c, "quote": q, "out": rc.finding_problem(c, q)} for c, q in FINDINGS]


# ---- plan_commands ----

PAGE_P = f"Intro paragraph.\n\n{LONG} in the lab, 28.4 BLEU were reported on the task.\n\nOutro."
ENTRIES = [
    {
        "item": HANDLE,
        "url": "http://p/1",
        "stance": "supports",
        "source_kind": "other",
        "passages": ["x"],
    },
    {
        "item": HANDLE,
        "url": "http://p/2",
        "stance": "contradicts",
        "source_kind": "paper",
        "passages": ["x"],
    },
    {
        "item": HANDLE,
        "url": "http://p/3",
        "stance": "contradicts",
        "source_kind": "other",
        "passages": ["x"],
    },
    {
        "item": "other-note",
        "url": "http://p/1",
        "stance": "supports",
        "source_kind": "official",
        "passages": ["x"],
    },
]
PAGES = dict.fromkeys(("http://p/1", "http://p/2", "http://p/3"), PAGE_P)
SENT = [HANDLE, "other-note"]
Q = LONG + " in the lab"


def note_row(**kw):
    return {
        "note": HANDLE,
        "verdict": "confirmed",
        "url": "http://p/1",
        "quote": Q,
        "fact": "holds",
        **kw,
    }


def finding_row(claim="The gadget survives ten thousand folding cycles in the lab.", **kw):
    return {"claim": claim, "url": "http://p/1", "quote": Q, **kw}


PLANS = {
    "each verdict": (
        [
            note_row(),
            note_row(verdict="contradicted", url="http://p/2", fact="differs"),
            note_row(verdict="no source", url="", quote="", fact=""),
        ],
        [finding_row()],
    ),
    "note refusals": (
        [
            note_row(note="unsent"),
            note_row(url="http://p/9"),
            note_row(url=None),
            note_row(verdict="contradicted", url="http://p/1"),
            note_row(verdict="confirmed", url="http://p/2"),
            note_row(note="other-note", url="http://p/2"),
            note_row(verdict="contradicted", url="http://p/3"),
            note_row(quote="A sentence that the page does not carry"),
            note_row(quote=Q[:19]),
            note_row(quote=None),
            note_row(quote=["a list"]),
            note_row(quote={"a": "dict"}),
            note_row(fact="--force"),
            note_row(fact=""),
            note_row(fact="  "),
            note_row(fact=7),
            note_row(verdict="maybe"),
            note_row(verdict=["confirmed"]),
            note_row(note=["x"]),
            note_row(url="-http://p/1"),
            note_row(quote="  " + Q.upper()),
            "junk",
            5,
            None,
            note_row(quote=Q.replace(" ", "\u00a0")),
            note_row(quote=Q.replace("gadget", "\uff47adget")),
            note_row(quote=Q + " \U0001e6f5"),
            note_row(quote=Q.replace("The", "\u2018The\u2019")),
        ],
        [],
    ),
    "findings": (
        [],
        [
            finding_row(
                "The gadget reports 30.1 BLEU on the task.",
                quote=Q + ", 28.4 BLEU were reported on the task",
            ),
            finding_row(
                "The gadget survives ten thousand folding cycles in the lab and also floats on water while glowing brightly purple."
            ),
            finding_row("-The gadget survives ten thousand folding cycles in the lab."),
            finding_row(""),
            finding_row("   "),
            finding_row(7),
            finding_row(url="http://p/2"),
            finding_row(url=None),
            finding_row(url="http://p/9"),
            finding_row(quote="not on it at all, no"),
            finding_row(quote=None),
            finding_row(quote=[Q]),
            finding_row(url="-x"),
            "junk",
            [1],
            finding_row("The gadget survives ten thousand folding cycles", quote=Q),
        ],
    ),
}


def plan_cases():
    out = []
    for name, (notes, findings) in PLANS.items():
        verdicts = {"answer": "x", "notes": notes, "findings": findings}
        got = rc.plan_commands(verdicts, ENTRIES, PAGES, SENT)
        out.append({
            "name": name,
            "verdicts": verdicts,
            "commands": got.commands,
            "refused": got.refused,
        })
    for name, verdicts in {
        "not a dict": [1, 2],
        "notes not a list": {"notes": "x", "findings": {"a": 1}},
        "empty": {},
        "null": None,
        "dup keys": {"notes": [note_row()]},
    }.items():
        got = rc.plan_commands(verdicts, ENTRIES, PAGES, SENT)
        out.append({
            "name": name,
            "verdicts": verdicts,
            "commands": got.commands,
            "refused": got.refused,
        })
    return out


# ---- the page text ----

HTML = [
    "<p>shown</p><p hidden>SECRET</p><p>after</p>",
    '<p>shown</p><div style="display: none">SECRET</div><p>after</p>',
    "<p>one</p><script>var x=1;</script><style>p{}</style><noscript>SECRET</noscript><p>two</p>",
    "<p>a &amp; b &lt;c&gt; &eacute;</p>",
    "<table><tr><th>H1</th><th>H2</th></tr><tr><td>c1</td><td>c2</td></tr></table>",
    "<p>shown</p><script>swallowed to the end",
    "<ul><li hidden>SECRET<li>two<li>three</ul>",
    "<pre>line one\n\nline two\nline three</pre>",
    "<textarea>a\nb</textarea>",
    "<span>a\nb</span>",
    "<nav>menu</nav><header>top</header><main><header>head</header><p>body</p></main><footer>foot</footer>",
    "<select><option hidden>SECRET<option>two</select><p>after</p>",
    "<html><head><script>x<1</head><BODY>after</body>",
    "<p>before</p><style>var a=1;<p>QUOTE SENTENCE here</p>",
    "<title>T</title><svg>S</svg><button>B</button><aside>A</aside><p>P</p>",
    "<div aria-hidden='true'>HID3<p>HID4</div><span style='Color:red; DISPLAY : None'>HID5</span>"
    '<span style="visibility:  hidden">HID6<b>HID7</b></span><p>shown three<br/>and <img src=x>more</p>',
    "<p>Zorb<b>co</b> in <i>two</i> tags</p>",
    "&#x5A;orbco &#90;orbco &Zcaron;",
    "<!-- c --><p>x</p><![CDATA[y]]>",
    "",
]
# a (content type header, body bytes) per case: the decision of fetch_text after the network
FETCHES = [
    ("text/html; charset=utf-8", "<p>caf\u00e9 \u201cquoted\u201d</p><nav>menu</nav>".encode()),
    ("text/html", b"<p>no charset</p><script>x</script>"),
    ("Text/HTML; Charset=ISO-8859-1", b"<p>caf\xe9 \x80</p>"),
    ("text/html; charset=windows-1252", b"<p>caf\xe9 \x80 \x81 \x8d</p>"),
    ("text/html; charset=latin-1", b"<p>\xff\xfe</p>"),
    ("text/plain; charset=ascii", b"abc \xe9 def"),
    ("text/plain; charset=utf-8", b"bad \xff\xfe bytes \xc3 \xe2\x82 end \xf0\x9f\x98"),
    ("text/plain; charset=utf-8-sig", b"\xef\xbb\xbfplain"),
    ('text/plain; charset="UTF-8"', "q\u00e9".encode()),
    ("text/plain; charset='iso-8859-15'", b"\xa4 euro"),
    ("text/plain; charset=koi8-r", b"\xc1\xc2\xc3"),
    ("text/plain; charset=cp437", b"\x80\x81\xe1"),
    ("text/plain; charset=nonsense", b"unknown \xe9"),
    ("text/plain; charset=", b"empty \xe9"),
    ("text/plain; charset=utf-8; charset=latin-1", b"two \xe9"),
    ("text/plain; foo=bar", b"plain"),
    ("text/plain;charset=UTF8", b"compact"),
    ("text/plain", b"plain text with the words in a row"),
    ("application/json", b'{"a": "b"}'),
    ("application/xml", b"<a>x</a>"),
    ("application/xhtml+xml", b"<p>x</p><script>y</script>"),
    ("application/pdf", b"%PDF-1.4 binary"),
    ("image/png", b"\x89PNG"),
    ("", b"no type"),
    ("text/plain; charset=shift_jis", b"\x82\xa0"),
    ("text/plain; charset=utf-16", b"a\x00b\x00"),
    ("text/plain; charset=utf-7", b"a+AGE-"),
    ("text/plain; charset=base64", b"abc \xe9"),
    ("text/plain; charset=rot13", b"abc \xe9"),
    ("text/plain; charset=idna", b"abc"),
    ("text/plain; charset=utf_8", b"abc \xe9"),
    ("text/plain; charset=UTF-8 ", b"abc \xe9"),
]


def fetch_cases():
    out = []
    for header, body in FETCHES:

        def fake(url, limit_for, **kw):
            limit_for(header.lower().split(";")[0].strip())
            return body, header.lower()

        try:
            with (
                mock.patch.object(web, "fetch_raw", fake),
                mock.patch.object(web, "pdftotext_installed", lambda: False),
            ):
                got = {"text": web.fetch_text("http://p/")}
        except web.NotCheckedError as exc:
            got = {"error": "not_checked", "message": str(exc)}
        except Exception as exc:  # ruff: ignore[catch-exception-or-base-exception] - recorded, the Rust side must refuse too
            got = {"error": type(exc).__name__, "message": str(exc)}
        out.append({"header": header, "body_hex": body.hex(), **got})
    return out


def html_cases():
    return [
        {"markup": m, "out": web.html_text(m), "chrome": web.html_text(m, drop_chrome=True)}
        for m in HTML
    ]


# ---- the pieces of the pipeline ----


def apply_cases():
    plan = rc.plan_commands(
        {
            "notes": [note_row(), note_row(verdict="contradicted", url="http://p/2", fact="d")],
            "findings": [finding_row()],
        },
        ENTRIES,
        PAGES,
        SENT,
    )
    return {"commands": plan.commands}


def main():
    cases = {
        "python": sys.version.split()[0],
        "terms": TERMS,
        "gate": gate_cases(),
        "web_input": web_input_cases(),
        "item_ids": {
            "items": ITEMS,
            "ids": list(rc.item_ids(ITEMS).items()),
            "keys": [rc.item_key(i) for i in ITEMS],
        },
        "parse_web_reply": reply_cases(),
        "normalize": normalize_cases(),
        "select_passages": select_cases(),
        "check_rows": check_cases(),
        "finding_problem": finding_cases(),
        "plan_commands": plan_cases(),
        "fetch_text": fetch_cases(),
        "html_text": html_cases(),
        "entries": ENTRIES,
        "pages": PAGES,
        "sent": SENT,
    }
    OUT.write_text(
        json.dumps(cases, ensure_ascii=True, indent=1, sort_keys=False) + "\n", encoding="utf-8"
    )


main()
