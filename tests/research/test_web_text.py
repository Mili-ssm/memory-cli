"""`research.web`: the one HTML rule set and the one `pdftotext` call behind the stored source text and the quote check."""

import subprocess

import pytest
from memory_cli.commands import sources
from memory_cli.research import checks, web

PAGES = {
    "hidden attribute": ("<p>shown</p><p hidden>SECRET</p><p>after</p>", "shown after"),
    "display none": (
        '<p>shown</p><div style="display: none">SECRET</div><p>after</p>',
        "shown after",
    ),
    "visibility hidden": (
        '<p>shown</p><div style="visibility:hidden">SECRET</div><p>after</p>',
        "shown after",
    ),
    "aria-hidden true": (
        '<p>shown</p><span aria-hidden="true">SECRET</span><p>after</p>',
        "shown after",
    ),
    "aria-hidden false": ('<p>shown</p><span aria-hidden="false">seen</span>', "shown seen"),
    "nested hidden": ("<div hidden><p>a</p><div><p>SECRET</p></div></div><p>after</p>", "after"),
    "script style noscript": (
        "<p>one</p><script>var x=1;</script><style>p{}</style><noscript>SECRET</noscript><p>two</p>",
        "one two",
    ),
    "template": ("<p>one</p><template><p>SECRET</p></template><p>two</p>", "one two"),
    "entities": ("<p>a &amp; b &lt;c&gt; &eacute;</p>", "a & b <c> é"),
    "nested blocks": (
        "<div><div><p>one</p><p>two</p></div><ul><li>a</li><li>b</li></ul></div>",
        "one two a b",
    ),
    "table": (
        "<table><tr><th>H1</th><th>H2</th></tr><tr><td>c1</td><td>c2</td></tr></table>",
        "H1 H2 c1 c2",
    ),
    "unclosed script": ("<p>shown</p><script>swallowed to the end", "shown"),
}


@pytest.mark.parametrize(("markup", "expected"), PAGES.values(), ids=PAGES.keys())
def test_both_callers_read_the_same_visible_text(markup, expected):
    """The quote check (`html_text`) and the stored source text (`html_to_text`) hide the same things."""
    assert checks.normalize(web.html_text(markup)) == expected
    assert " ".join(sources.html_to_text(markup.encode()).split()) == expected


def test_only_the_stored_text_drops_page_furniture():
    page = "<nav>menu</nav><header>top</header><main><header>head</header><p>body</p></main><footer>foot</footer>"
    assert checks.normalize(web.html_text(page)) == "menu top head body foot"
    assert " ".join(sources.html_to_text(page.encode()).split()) == "head body"


class _Done:
    returncode = 0
    stdout = b"text"


@pytest.fixture
def ran(monkeypatch):
    calls = []
    monkeypatch.setattr(web.subprocess, "run", lambda cmd, **kw: calls.append((cmd, kw)) or _Done())
    return calls


def test_every_pdftotext_call_asks_for_utf8(ran, tmp_path):
    assert web._pdf_text(b"%PDF") == "text"
    web.run_pdftotext(str(tmp_path / "a.pdf"), str(tmp_path / "a.txt"), 60)
    for cmd, kw in ran:
        assert cmd[:4] == ["pdftotext", "-q", "-enc", "UTF-8"] and kw["check"] is False
    assert ran[0][0][4:] == ["-", "-"] and ran[0][1]["input"] == b"%PDF"
    assert ran[1][0][4:] == [str(tmp_path / "a.pdf"), str(tmp_path / "a.txt")]


def test_pdftotext_errors_reach_the_caller(monkeypatch, tmp_path):
    def boom(*a, **k):
        raise subprocess.TimeoutExpired("pdftotext", 1)

    monkeypatch.setattr(web.subprocess, "run", boom)
    with pytest.raises(subprocess.SubprocessError):
        web.run_pdftotext("a", "b", 1)
