r"""Differential test of the text rules of the native `mem remember` (Task 12c of the Rust port plan).

`mem __remember-text` answers, for each text, the file name of the claim, its words as `_same_claim` reads them and
its tokens and whether the screen for the secret scan holds it. Python's `slug_of`, `re.findall(r"\\w+", casefold)`,
`tokenize` and `secret_in` are the oracle: every Unicode scalar value is compared alone (the case folding, the NFKD
tables and the word characters of the two languages must agree character by character), except those the binary
calls `uncertain` (marks, letters of scripts whose tables grow, circled letters: Python and Rust differ there and a
call with one goes to Python). The test fails when a character the binary trusts differs, and when it distrusts
the characters of everyday text. The screen must hold every text the scan refuses.
"""

from __future__ import annotations

import itertools
import json
import re
import subprocess

import pytest
from memory_cli.memories import terms
from memory_cli.memories.matching import tokenize
from memory_cli.memories.model import slug_of

pytestmark = pytest.mark.slow

CHUNK = 50_000
SURROGATES = range(0xD800, 0xE000)
SECRETS = [
    "-----BEGIN RSA PRIVATE KEY-----",
    "AKIAABCDEFGHIJKLMNOP",
    "ghp_abcdefghijklmnopqrstu",
    "github_pat_abcdefghijklmnopqrstu",
    "sk-abcdefghijklmnopqrstuvwx",
    "xoxb-1234567890",
    "https://user:pw@host/x",
    "ftp://a:b@c",
    "password = hunter2hunter2",
    "Password: 'hunter2hunter2'",
    "the API_KEY: abcdefgh",
    "api-key=abcdefghij",
    "apikey =abcdefghij",
    "token\u00a0=\u2003abcdefghij",
    "SECRET  :  abcdefghijk",
    "\u017fecret = abcdefghij",
    "to\u212aen = abcdefghij",
    "pass\u200bword = abcdefghij",
]
PLAIN = [
    "A plain claim",
    "risk-parity and tokens",
    "see https://example.org/a",
    "the key to it",
    "Café ñandú — 日本語 ✓",
    "a token of thanks",
]


def words(text: str) -> list[str]:
    return re.findall(r"\w+", text.casefold())


def ask(mem_binary, texts: list[str]) -> list[dict]:
    done = subprocess.run(
        [str(mem_binary), "__remember-text"],
        input=json.dumps(texts),
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
        timeout=300,
    )
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def scalars():
    return (chr(cp) for cp in range(0x110000) if cp not in SURROGATES)


def test_every_character_has_the_slug_and_the_words_python_gives(mem_binary):
    bad = []
    for batch in itertools.batched(scalars(), CHUNK):
        texts = list(batch)
        for text, got in zip(texts, ask(mem_binary, texts), strict=True):
            if got["uncertain"]:
                continue
            if (got["slug"], got["words"], got["tokens"]) != (
                slug_of(text),
                words(text),
                tokenize(text),
            ):
                bad.append(f"U+{ord(text):04X}")
    assert bad == [], bad[:20]


def test_the_characters_of_everyday_text_are_trusted(mem_binary):
    everyday = [
        *"abcXYZ019 _-.,;:!?\"'()[]{}<>/\\@#$%^&*+=~`|\t\n",
        *"éèñüöçåøßÀÉÑ¿¡«»“”\u2018\u2019\u2013—…•·€£¥™©®°±\u00d7÷→←↑↓✓✗⚠",
        *"αβγΔΩабвГДЖ日本語한국어ひらがなカタカナ😀🚀👍",
    ]
    got = ask(mem_binary, everyday)
    assert [c for c, item in zip(everyday, got, strict=True) if item["uncertain"]] == []


def test_words_and_slugs_agree_across_character_pairs_and_mixed_scripts(mem_binary):
    texts = [
        "Straße STRASSE",
        "ΟΔΥΣΣΕΥΣ odysseus",
        "\u0130stanbul i\u0307stanbul",
        "ﬁne fine",
        "½ cup",
        "á b",
        "x\u200dy",
        "snake_case and ‿ link",
        "Ⓐ circled",
        "٣ arabic digit",
        "²³ powers",
        "Ǆ ǅ ǆ",
        "  spaced\u00a0out\u3000text  ",
        *[f"{a}{b}" for a, b in itertools.product("aZ_e\u0307ß٣", repeat=2)],
    ]
    flagged = []
    for text, got in zip(texts, ask(mem_binary, texts), strict=True):
        if got["uncertain"]:
            flagged.append(text)
            continue
        assert (got["slug"], got["words"]) == (slug_of(text), words(text)), text
    assert {"Ⓐ circled", "٣ arabic digit", "a\u0301 b"} <= set(flagged)


def test_the_screen_holds_every_text_the_scan_refuses(mem_binary):
    texts = [*SECRETS, *PLAIN, *(f"x {s} y" for s in SECRETS)]
    for text, got in zip(texts, ask(mem_binary, texts), strict=True):
        if terms.secret_in([text]) is not None:
            assert got["secret"], text
    for batch in itertools.batched(scalars(), CHUNK):
        singles = [f"token{c}= abcdefghij" for c in batch]
        for text, got in zip(singles, ask(mem_binary, singles), strict=True):
            if terms.secret_in([text]) is not None:
                assert got["secret"], text


def test_the_screen_lets_the_plain_claims_through(mem_binary):
    got = ask(mem_binary, PLAIN)
    assert [item["secret"] for item in got] == [False] * len(PLAIN)
