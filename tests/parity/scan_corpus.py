"""The texts, term lists and sweeps of the scan differential test (`test_scan.py`): hand-written near misses for every
secret pattern and every Unicode trap, and seeded random mixes of the same pieces."""

from __future__ import annotations

import itertools
import random
from typing import Any

RNG_SEED = 20261206
LONG = 200_000

# What Python's IGNORECASE folds onto the ASCII letters of the keywords and placeholders besides their two cases.
EXTRA_CASES = {"s": "\u017f", "i": "\u0131\u0130", "k": "\u212a"}
KEYWORDS = ("password", "passwd", "secret", "api_key", "api-key", "apikey", "token")
PLACEHOLDERS = ("changeme", "example", "xxx")

SECRET_TEXTS = [
    "",
    "plain prose about risk-parity and the sky",
    "-----BEGIN RSA PRIVATE KEY-----",
    "-----BEGIN PRIVATE KEY-----",
    "-----BEGIN OPENSSH PRIVATE KEY-----",
    "-----begin rsa private key-----",
    "-----BEGIN rsa PRIVATE KEY-----",
    "-----BEGIN PRIVATE KEY----",
    "AKIAABCDEFGHIJKLMNOP",
    "AKIAABCDEFGHIJKLMNO",
    "AKIAABCDEFGHIJKLMNOPQ",
    "akiaabcdefghijklmnop",
    "AKIA abcdefghijklmnop",
    *(
        f"{p}{'a' * n}"
        for p in ("ghp_", "gho_", "ghu_", "ghs_", "ghr_", "ghx_", "github_pat_")
        for n in (19, 20, 21)
    ),
    "ghp_" + "a" * 10 + "-" * 10,
    "GHP_" + "a" * 20,
    *(
        f"{prefix}sk-{'a' * n}"
        for prefix in ("", " ", "(", "risk-", "_", "-", ".", "1", "a", "\u00e9", "\u00a0", "\n")
        for n in (19, 20, 21)
    ),
    "sk-" + "a" * 10 + "-" + "b" * 9,
    "sk-" + "a" * 10 + "\u00e9" + "b" * 10,
    "sk-" + "A1_-" * 5,
    "SK-" + "a" * 20,
    "asdsk-aaaaa_sk-" + "b" * 20,
    "asdsk-aaaaa-sk-" + "b" * 20,
    "xsk-" + "a" * 25 + " sk-short",
    "risk-parity-" + "a" * 25,
    "task-force-" + "a" * 25,
    *(f"xox{c}-{'a' * n}" for c in "bpars" for n in (9, 10)),
    "xoxz-" + "a" * 20,
    "xoxb-" + "a" * 5 + " " + "a" * 5,
    "xoxb-" + "a" * 5 + "\u00a0" + "a" * 5,
    "xoxb-" + "a" * 5 + "\u200b" + "a" * 5,
    "xoxb-" + "\u00e9" * 10,
    "https://user:secret@host.example",
    "https://user:pw@host",
    "https://user@host",
    "https://user:@host",
    "https://:pw@host",
    "ftp://u:p/path@host",
    "https://u:p w@host",
    "https://u:p\u00a0w@host",
    "https://u:p\x1cw@host",
    "https://u:p\u200bw@host",
    "https://u:p\nw@host",
    "https://u\u00e9:p\u00e9@host",
    "see https://example.com/a:b@c",
    "mailto:me@example.com",
    "token=abcdefgh",
    "token=abcdefg",
    "token = abcdefgh",
    "token: abcdefgh",
    "TOKEN=abcdefgh",
    "Token='abcdefgh'",
    'token="abcdefg',
    'token="abcdefgh',
    'token=""abcdefgh',
    "token=\n\nabcdefgh",
    "token=abcdefgh\n",
    'token"=abcdefgh',
    "token'  :  'abcdefgh",
    "token==abcdefgh",
    "tokens=abcdefgh",
    "mytoken=abcdefgh",
    "tokenizer=abcdefgh",
    "tokenx=abcdefgh",
    "token\u00e9=abcdefgh",
    "token\u0301=abcdefgh",
    "token_=abcdefgh",
    "token1=abcdefgh",
    "token\u00a0=\u00a0abcdefgh",
    "token\u3000=\u3000abcdefgh",
    "token\x1c=\x1cabcdefgh",
    "token\x85=\x85abcdefgh",
    "token\u2028=\u2028abcdefgh",
    "token\u200b=abcdefgh",
    "token\ufeff=abcdefgh",
    "token=abcdefg\u00a0h",
    "token=abcdefg\u200bh",
    "token=\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9",
    "token=\U0001f600" * 8,
    "token=" + "\U0001f600" * 8,
    "password=abcdefgh",
    "passwd=abcdefgh",
    "PASSWORD: hunter2hunter2",
    "Password = 'correct horse'",
    "secret=abcdefgh",
    "secret=abc defgh",
    "api_key=abcdefgh",
    "api-key=abcdefgh",
    "apikey=abcdefgh",
    "api key=abcdefgh",
    "API_KEY=abcdefgh",
    "api__key=abcdefgh",
    "api_-key=abcdefgh",
    "token=<your-token>",
    "token=<>",
    "token=<a b>",
    "token=<unclosed",
    "token=...",
    "token=..",
    "token=\u2026",
    "token=\u2026\u2026\u2026\u2026\u2026\u2026\u2026\u2026",
    "token=xxxxxxxx",
    "token=xx",
    "token=XXXXXXXX",
    "token=changeme",
    "token=CHANGEME_please",
    'token="changeme"',
    "token='<redacted>'",
    "token=example",
    "token=Example-value",
    "token=exampl",
    "token=changeme_token=realsecret12",
    "token=changeme token=realsecret12",
    "token=changeme\ntoken=realsecret12",
    "token=<x> token=realsecret12",
    "token=xxxxxxxx password=realsecret12",
    'token="abcdefg changeme"',
    'token="changem',
    'token=""changeme"',
    'token="xxx"xxxxx',
    "token='...'abcdefgh",
    "token=\u0131xxxxxxxx",
    "password=chang\u212aeme",
    "pa\u017f\u017fword=abcdefgh",
    "api_\u212aey=abcdefgh",
    "ap\u0131_key=abcdefgh",
    "ap\u0130_key=abcdefgh",
    "\u017fecret=abcdefgh",
    "TO\u212aEN=abcdefgh",
    "to\u212aen=abcdefgh",
    "\u0130\u0131\u017f\u212a=abcdefgh",
    "Pa\u00dfword=abcdefgh",
    "pass\u00f6rd=abcdefgh",
    "\u03c4oken=abcdefgh",
    "t\u043eken=abcdefgh",
    "\uff54oken=abcdefgh",
    "token\r\n=\r\nabcdefgh",
    "line one\r\nline two\r\ntoken=abcdefgh\r\n",
    "line one\r\nline two\r\nsk-" + "a" * 20 + "\r\n",
    "a\x00b token=abcdefgh",
    "\U0001f600 token=abcdefgh \U0001f600",
    "\u202etoken=abcdefgh",
    "tab\ttoken\t=\tabcdefgh",
    "token=abcdefgh" * 50,
    "token=" + "x" * 8 + "\ntoken=" + "realsecret1",
    "x" * LONG,
    "word " * (LONG // 5),
    "a " * LONG + "token=abcdefgh",
    "a" * LONG + "sk-" + "b" * 20,
    "sk-" * (LONG // 3),
    "sk-" + "a" * LONG,
    "token=" * (LONG // 6),
    'token="' * (LONG // 7),
    "://" + "a" * LONG + ":b@",
    "://" + "a:" * (LONG // 2),
    "xoxb-" + "a" * LONG,
    "\n" * LONG + "token=abcdefgh",
    "\u00a0" * LONG + "password=abcdefgh",
]

# Several texts at once: the check joins them with a line feed.
SECRET_TEXT_SETS = [
    [],
    [""],
    ["token=", "abcdefgh1"],
    ["token", "=abcdefgh1"],
    ["token=\n", "abcdefgh1"],
    ["password: ", "x"],
    ["sk-" + "a" * 10, "a" * 10],
    ["ghp_" + "a" * 10, "a" * 10],
    ["https://u", "p@host"],
    ["https://u:p", "@host"],
    ["plain", "sk-" + "a" * 20],
    ["token=changeme", "token=realsecret12"],
    ["token=<a", "b>"],
    ["clean", "also clean", "still clean"],
    ["-----BEGIN ", "PRIVATE KEY-----"],
    ["AKIA", "ABCDEFGHIJKLMNOP"],
    ["xoxb-aaaaa", "aaaaa"],
]


def folded_onto(word: str) -> list[tuple[str, str]]:
    """`(prefix, rest)` around each letter of `word` that IGNORECASE folds a further character onto, once per character."""
    return [
        (f"{word[:at]}{extra}", word[at + 1 :])
        for at, letter in enumerate(word)
        for extra in EXTRA_CASES.get(letter, "")
    ]


def keyword_variants() -> list[str]:
    """Every keyword with each of its letters replaced by what IGNORECASE folds onto it, and the same for the
    placeholders after a plain key."""
    found = [f"{head}{tail}=abcdefghij" for word in KEYWORDS for head, tail in folded_onto(word)]
    for word in PLACEHOLDERS:
        found.extend(f"token={head}{tail}" for head, tail in folded_onto(word))
        found.extend((f"token={word.upper()}", f"token={word.title()}"))
    return found


def random_secret_texts(count: int) -> list[str]:
    rng = random.Random(RNG_SEED)
    pieces = [
        "sk-", "risk-", "AKIA", "ghp_", "github_pat_", "xoxb-", "://", "user:pass@", "u:p@",
        "-----BEGIN RSA PRIVATE KEY-----", "token", "TOKEN", "password", "passwd", "api_key", "api-key",
        "apikey", "secret", "=", ":", " ", "\n", "\r\n", "\t", "\u00a0", "\u3000", "'", '"', "<", ">",
        "changeme", "example", "xxx", "...", "\u2026", "A1b2", "90210", "_", "-", "\u00e9", "\u00df",
        "\u0131", "\u0130", "\u017f", "\u212a", "\U0001f600", "\x1c", "\x85", "\u2028", "\u200b", "/", "@",
        "ABCDEFGHIJKLMNOP", "abcdefghijklmnopqrst", "hello world",
    ]  # fmt: skip
    found = []
    for _ in range(count):
        parts = [rng.choice(pieces) for _ in range(rng.randint(1, 14))]
        if rng.random() < 0.3:
            parts.insert(
                rng.randint(0, len(parts)),
                "".join(rng.choices("abcXYZ019_-", k=rng.randint(17, 23))),
            )
        found.append("".join(parts))
    return found


# Sweeps: the text is `before` + one code point + `after`, for every code point; each aims at a character class of
# one pattern (what `\s`, `\S` and the look-behind take).
SWEEPS = {
    "assignment-gap": ("token=", "abcdefgh"),
    "assignment-before-sign": ("token", "=abcdefgh1"),
    "assignment-value": ("token=abcd", "efgh"),
    "assignment-placeholder": ("token=", "hangeme_token=abcdefgh1"),
    "assignment-quote": ("token=", "abcdefg"),
    "api-key-before": ("", "sk-" + "a" * 20),
    "api-key-run": ("sk-" + "a" * 10, "a" * 10),
    "github-run": ("ghp_" + "a" * 10, "a" * 10),
    "slack-run": ("xoxb-aaaaa", "aaaaa"),
    "url-user": ("://u", ":p@"),
    "url-password": ("://u:p", "p@"),
    "url-gap": ("://u:p", "@host"),
    "private-key": ("-----BEGIN RSA", "PRIVATE KEY-----"),
    "aws": ("AKIA" + "A" * 8, "A" * 7),
}

# Terms files: name -> bytes.
TERM_FILES: dict[str, bytes] = {
    "plain": b"secret project\nacme corp\n",
    "header": (
        b"# Terms that must not reach the global scope, one per line.\n"
        b"# A plain line is a hard term.\n"
    ),
    "comments-and-blanks": b"# comment\n\n   \n\t\nhard one\n  # indented comment\n#hash\nhard two  \n",
    "soft": b"soft: acme\nsoft[rule]: internal\nsoft[note]: scratch\nsoft[synthesis]: digest\nhard\n",
    "soft-odd": (
        b"soft:\nsoft: \nsoft[rule]:\nsoft[Rule]: upper\nsoft[]: empty\nsoft [rule]: space\nsoft[rule] : sp\n"
        b"soft[a-b]: dash\nsoft[ru le]: inner\nSOFT: shout\nsoftx: acme\nsoft[rule]\nsoft\nsoft[rule]:[x]: y\n"
        b"  soft: indented soft\n\tsoft[rule]: tab soft\nsoft: a: b\nsoft[a]:soft[b]: nested\n"
    ),
    "bom": b"\xef\xbb\xbfsecret project\nacme\n",
    "double-bom": b"\xef\xbb\xbf\xef\xbb\xbfsecret project\nacme\n",
    "bom-only": b"\xef\xbb\xbf",
    "bom-in-line": b"acme\n\xef\xbb\xbfsecret project\nlast\n",
    "crlf": b"secret project\r\nsoft: acme\r\n\r\nlast\r\n",
    "cr": b"secret project\rsoft: acme\r\rlast",
    "mixed-breaks": (
        "one\x0btwo\x0cthree\x1cfour\x1dfive\x1esix\x85seven\u2028eight\u2029nine\r\ntwelve\n\nfourteen\n"
    ).encode(),
    "no-final-newline": b"secret project",
    "empty": b"",
    "whitespace-only": b"   \n\t\n",
    "unicode": "caf\u00e9\nSTRASSE\nStra\u00dfe\n\u039f\u0394\u03a5\u03a3\u03a3\u0395\u03a5\u03a3\nsoft: \u0130stanbul\nsoft[rule]: \u0131\u0131\n".encode(),
    "nfd": "cafe\u0301\nnai\u0308ve\nsoft: Jose\u0301\n".encode(),
    "long-line": b"a" * 100_000 + b"\nsoft: " + b"b" * 100_000 + b"\n",
    "invalid-utf8": b"fine\n\xff\xfe\nmore\n",
    "overlong": b"fine\n\xc0\x80\n",
    "surrogate": b"fine\n\xed\xa0\x80\n",
    "truncated": b"fine\n\xe2\x82",
    "latin1": "caf\u00e9\n".encode("latin-1"),
    "utf16": "secret\n".encode("utf-16"),
    "nul-byte": b"secret\x00project\nsoft: a\x00b\n",
    "term-with-newline-like": b"two\xc2\xa0words\nthree  \xe2\x80\x83spaced   words\n",
    "unassigned": "\U0001e6e3\nsoft: \U00016ea0\nplain\n".encode(),
}
# Not a file of bytes: a folder where the file belongs, and no file at all.
TERM_SPECIAL = ("directory", "missing")

TERM_TEXTS = [
    "",
    "nothing here",
    "the secret project is on",
    "The SECRET PROJECT is on",
    "secret\nproject",
    "secret\r\nproject",
    "secret\u00a0project",
    "secret\u3000\u3000project",
    "secret\x1cproject",
    "secretproject",
    "secret  \t project",
    "a secret",
    "Acme Corp",
    "ACME CORP",
    "acme\ncorp",
    "acme\u200bcorp",
    "acme corporation",
    "internal and acme",
    "scratch",
    "digest",
    "hard one",
    "hard\ntwo",
    "HARD TWO",
    "Caf\u00e9",
    "CAFE",
    "cafe\u0301",
    "CAFE\u0301",
    "caf\u00e9s are open",
    "Jos\u00e9",
    "Jose\u0301",
    "JOSE",
    "naive",
    "na\u00efve",
    "NAI\u0308VE",
    "Stra\u00dfe",
    "STRASSE",
    "strasse",
    "STRA\u1e9eE",
    "stra\u00dfe strasse",
    "\u039f\u0394\u03a5\u03a3\u03a3\u0395\u03a5\u03a3",
    "\u03bf\u03b4\u03c5\u03c3\u03c3\u03b5\u03c5\u03c2",
    "\u03bf\u03b4\u03c5\u03c3\u03c3\u03b5\u03c5\u03c3",
    "\u0130stanbul",
    "ISTANBUL",
    "istanbul",
    "\u0131stanbul",
    "I\u0307stanbul",
    "\u0131\u0131",
    "II",
    "ii",
    "\u0130\u0130",
    "\ufb01nal",
    "final",
    "\uff21\uff23\uff2d\uff25",
    "\u24b6\u24b8\u24c2\u24ba",
    "ACME",
    "\u212a",
    "k",
    "K",
    "\u00b2",
    "x2",
    "\u2460",
    "1",
    "\u33cf",
    "kg",
    "\u01c5",
    "\u1f80",
    "\u0149",
    "\ud55c\uae00",
    "\U0001f600 acme \U0001f600",
    "\U0001f600",
    "\U0001f1e6\U0001f1e7",
    "\u202eacme",
    "line one\nline two with acme\r\nline three",
    "multi\nline\nsecret\nproject\nend",
    "\u00a0acme\u00a0",
    "ACME" * 1000,
    "x" * 100_000 + " secret project",
    "ab" * 50_000,
    "\U0001e6e3",
    "\U00016ea0",
]

RANDOM_ALPHABET = list("abcAB19 \n\t\u00a0.-_") + list(
    "\u00e9\u00c9\u00df\u1e9e\u03c3\u03c2\u03a3\u0131\u0130\u212a\u0301\u0308\u00fc\u00d6\u00e5"
) + ["\U0001f600", "\u2028", "\u200b", "\ufb01", "\uff21", "\u00b2", "\u0149"]  # fmt: skip


def random_fold_words(count: int) -> list[str]:
    rng = random.Random(RNG_SEED + 1)
    return ["".join(rng.choices(RANDOM_ALPHABET, k=rng.randint(1, 12))) for _ in range(count)]


def random_term_lists(lists: int, per_list: int) -> list[bytes]:
    """Term files made of random words, some soft, some with a kind, some comments."""
    rng = random.Random(RNG_SEED + 2)
    words = random_fold_words(lists * per_list)
    out = []
    for i in range(lists):
        lines = []
        for word in words[i * per_list : (i + 1) * per_list]:
            roll = rng.random()
            if roll < 0.2:
                lines.append("soft: " + word.replace("\n", " "))
            elif roll < 0.35:
                lines.append(
                    f"soft[{rng.choice(['rule', 'note', 'lesson'])}]: " + word.replace("\n", " ")
                )
            elif roll < 0.4:
                lines.append("# " + word.replace("\n", " "))
            else:
                lines.append(word.replace("\n", " "))
        out.append(("\n".join(lines) + "\n").encode())
    return out


# Prose a memory holds: ASCII and Latin-1 only. A scan must give an answer on all of it, never "uncertain".
REALISTIC_TEXTS = [
    "Run `uv run pytest -q` before every push; the full suite gates the merge.",
    "The deploy script reads DATABASE_URL from the environment, never from a file.",
    "Jos\u00e9 prefers short answers in Spanish: se\u00f1ala el cambio y su verificaci\u00f3n.",
    "Il faut v\u00e9rifier l'\u00e9tat du d\u00e9p\u00f4t avant de fusionner; les r\u00e8gles d'\u00e9quipe changent.",
    "Gr\u00fc\u00dfe aus M\u00fcnchen: die Stra\u00dfe war gesperrt, \u00c4rger mit der B\u00fcrokratie.",
    "Lesson: a token budget is not a password; do not store either one in a note.",
    "The API returns 429 when the rate limit (60/min) is hit; back off for 2^n seconds.",
    "Use `git rebase --onto main topic~3 topic` to move three commits.\n\nSecond paragraph.\r\nThird.",
    "Prices: \u00a312, \u00a35, 10\u20ac is not Latin-1 but \u00b1 and \u00bd are; caf\u00e9 \u00d7 3 \u00f7 2.",
    "Sky-high risk-parity portfolios are not credentials; neither is task-force-alpha.",
    "path=/home/user/project/src/main.rs:42:7 error[E0308]: mismatched types",
    "key points: one, two, three; secretary of state; tokenizer config; passwords policy",
    "N\u00fa\u00f1ez wrote: \u00bfqu\u00e9 pasa con la \u00fanica soluci\u00f3n? \u00a1Nada!",
]


def realistic_cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = [{"op": "secret", "texts": [t]} for t in REALISTIC_TEXTS]
    cases.append({"op": "secret", "texts": REALISTIC_TEXTS})
    cases.extend({"op": "fold", "texts": [t]} for t in REALISTIC_TEXTS)
    return cases


def pairs(left: list[Any], right: list[Any]) -> list[tuple[Any, Any]]:
    return list(itertools.product(left, right))
