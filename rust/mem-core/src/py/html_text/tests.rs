//! Rules of `html_to_text`, one row per rule. The expected text of every row is what Python 3.12 gives; the corpus test
//! (`tests/html_text_corpus.rs`) holds the larger comparison with Python.

use super::UnsupportedCharset;
use super::html_to_text;
use super::unescape::unescape;

/// (rule, markup, text).
const MARKUP: &[(&str, &str, &str)] = &[
    (
        "block tags each start a line",
        "<h1>T</h1><p>one</p><div>two</div>tail",
        "T\n\none\n\ntwo\ntail\n",
    ),
    (
        "inline tags do not break",
        "<p>a <b>b</b><i>c</i> <a href=x>d</a></p>",
        "a bc d\n",
    ),
    (
        "skipped elements and their content",
        "a<script>x<p>y</p></script><style>b{}</style><template>t</template><noscript>n</noscript>z",
        "az\n",
    ),
    (
        "chrome is dropped",
        "<nav>m</nav><header>h</header>x<footer>f</footer><aside>a</aside><svg>s</svg><title>t</title><select><option>o</option></select><button>b</button>",
        "x\n",
    ),
    (
        "nested chrome closes with the matching tag",
        "<nav>a<nav>b</nav>still</nav>after",
        "after\n",
    ),
    (
        "unclosed chrome swallows the rest",
        "<nav>menu<p>two</p>",
        "\n",
    ),
    (
        "a header inside article or main is text",
        "<header>site</header><main><header>head</header>t</main><header>again</header>z",
        "head\nt\n\nz\n",
    ),
    (
        "hidden attribute",
        "<p hidden>a</p><div hidden><p>b</p></div>c",
        "c\n",
    ),
    (
        "aria-hidden true in any case",
        "<p aria-hidden=' TRUE '>a</p><p aria-hidden=false>b</p><p aria-hidden>c</p>",
        "b\n\nc\n",
    ),
    (
        "hidden style forms",
        "<p style='display : NONE'>a</p><p style='visibility:hidden'>b</p><p style='display:block'>c</p>",
        "c\n",
    ),
    (
        "hidden through a character reference",
        "<p style='display&#58;none'>a</p><p aria-hidden='&#116;rue'>b</p>c",
        "c\n",
    ),
    (
        "a hidden void element hides nothing",
        "<div hidden>a<img hidden src=x>b</div>c<br hidden>d",
        "c\nd\n",
    ),
    (
        "hidden stops when an implied end closes it",
        "<ul><li hidden>a<li>b</ul><p hidden>c<div>d</div>",
        "b\n\nd\n",
    ),
    (
        "void tags take no end tag",
        "a<br>b<hr>c<img src=x>d<input>e",
        "a\nbcde\n",
    ),
    (
        "a start tag closes an open paragraph",
        "<p>one<p>two<div>three<ul><li>four</ul>",
        "one\ntwo\nthree\n\nfour\n",
    ),
    (
        "list and definition items",
        "<ul><li>a<li>b</ul><dl><dt>t<dd>d<dt>u</dl>",
        "a\nb\n\nt\nd\nu\n",
    ),
    (
        "table cells and sections",
        "<table><thead><tr><th>h<tbody><tr><td>a<td>b<tr><td>c</table>",
        "h\n\na\nb\n\nc\n",
    ),
    (
        "scope stops an implied end",
        "<p>outer<div>in<p>inner</div>after",
        "outer\nin\ninner\nafter\n",
    ),
    (
        "pre keeps its lines",
        "<pre>a\n  b\n\n\n\nc</pre>",
        "a\nb\n\nc\n",
    ),
    (
        "textarea is preformatted raw text",
        "<textarea>x &amp; y\n <b>z</b></textarea>",
        "x & y\n<b>z</b>\n",
    ),
    (
        "title holds raw text",
        "<title>a <b>b</b> &amp; c</title>t",
        "t\n",
    ),
    (
        "named references with and without semicolon",
        "&amp; &lt &copy &notit; &AMP &frac34; &Aacutex",
        "& < \u{a9} \u{ac}it; & \u{be} \u{c1}x\n",
    ),
    (
        "numeric references",
        "&#65; &#x41; &#X41; &#65 x &#x1F600;",
        "A A A A x \u{1f600}\n",
    ),
    (
        "invalid numeric references",
        "&#0;|&#13;|&#128;|&#x9f;|&#xD800;|&#1114112;|&#99999999999999999999;|&#x7f;|&#1;",
        "\u{fffd}| |\u{20ac}|\u{0178}|\u{fffd}|\u{fffd}|\u{fffd}||\n",
    ),
    (
        "stray ampersands",
        "& && &; &#; &#x; &# 65; &verylongentitynamethatexceedsthirtytwocharacters; &",
        "& && &; &#; &#x; &# 65; &verylongentitynamethatexceedsthirtytwocharacters; &\n",
    ),
    (
        "comments, doctype, CDATA and processing instructions",
        "<!DOCTYPE html><p>a<!-- c -->b<![CDATA[ x ]]>c<?php x ?>d<!x>e</>f",
        "abcdef\n",
    ),
    (
        "a comment that never closes drops the rest",
        "a<!-- never <p>lost</p>",
        "a\n",
    ),
    (
        "a start tag that never ends drops the rest",
        "a<div class='x",
        "a\n",
    ),
    (
        "a lone less-than is text",
        "1 < 2 and 3 <4 and <",
        "1 < 2 and 3 <4 and <\n",
    ),
    ("end tag at the end of the input", "a</", "a</\n"),
    ("a bogus end tag", "a</ x>b</>c", "abc\n"),
    (
        "attributes: bare, quoted, spaced, slashed",
        "<p a=1 b='2' c=\"3\" d e = f g= 'h' k>t</p><br/><div hidden/>x</div>y",
        "t\n\nx\ny\n",
    ),
    (
        "an unterminated attribute quote leaves the tag incomplete: the rest is dropped",
        "<p a='x>text</p>after",
        "\n",
    ),
    (
        "a quote after = with a space reads an empty value",
        "<p a= 'x>t1</p><p>t2",
        "t1\n\nt2\n",
    ),
    (
        "an unclosed script resumes at the next tag",
        "a<script>var x = 1; <b>shown</b>",
        "ashown\n",
    ),
    (
        "an unclosed script with no tag in it",
        "a<script>var x = 1 < 2;",
        "a\n",
    ),
    (
        "script end tag with spaces and attributes",
        "<script>a</script foo=x>b<style>c</style\n>d",
        "bd\n",
    ),
    (
        "a character reference cut mid-document",
        "a &#12<b>x</b> &#; <i>y</i>",
        "a x &#; y\n",
    ),
    ("an ampersand at the very end", "x &amp", "x &\n"),
    (
        "text whitespace collapses, blank lines shrink",
        "<p>a\u{a0}b\u{3000}c</p><p></p><p></p><p></p><p>d</p>",
        "a b c\n\nd\n",
    ),
    ("empty page", "", "\n"),
];

#[test]
fn each_markup_rule_gives_the_text_python_gives() {
    for (rule, markup, want) in MARKUP {
        assert_eq!(
            html_to_text(markup.as_bytes()).as_deref(),
            Ok(*want),
            "{rule}: {markup:?}"
        );
    }
}

/// (rule, page bytes, text): the charset comes from a `<meta>` in the first 4,096 bytes.
const CHARSETS: &[(&str, &[u8], &str)] = &[
    (
        "no meta reads UTF-8",
        "<p>caf\u{e9} \u{4e2d}</p>".as_bytes(),
        "caf\u{e9} \u{4e2d}\n",
    ),
    (
        "a meta names UTF-8",
        b"<meta charset='utf-8'><p>caf\xc3\xa9",
        "caf\u{e9}\n",
    ),
    (
        "bytes that are not UTF-8 fall back to latin-1",
        b"<p>caf\xe9 \x80",
        "caf\u{e9} \u{80}\n",
    ),
    (
        "iso-8859-1 keeps 0x80 to 0x9F as controls, not as windows-1252",
        b"<meta charset=iso-8859-1><p>\x80\x93x",
        "\u{80}\u{93}x\n",
    ),
    (
        "latin1 and l1 are aliases of it",
        b"<META CHARSET=\"L1\"><p>\xe9",
        "\u{e9}\n",
    ),
    (
        "windows-1252 maps 0x80 and 0x93",
        b"<meta charset=windows-1252><p>\x80 \x93q\x94",
        "\u{20ac} \u{201c}q\u{201d}\n",
    ),
    (
        "a byte the code page leaves undefined falls back to latin-1",
        b"<meta charset=windows-1252><p>a \x81 \xe9",
        "a \u{81} \u{e9}\n",
    ),
    (
        "koi8-r",
        b"<meta charset=koi8-r><p>\xf0\xd2\xc9",
        "\u{41f}\u{440}\u{438}\n",
    ),
    (
        "an http-equiv content type",
        b"<meta http-equiv='Content-Type' content='text/html; charset=ISO-8859-2'><p>\xb1",
        "\u{105}\n",
    ),
    (
        "spaces around the equals sign and quotes",
        b"<meta charset = \"latin-1\" ><p>\xe9",
        "\u{e9}\n",
    ),
    (
        "ascii with a high byte falls back to latin-1",
        b"<meta charset=ascii><p>caf\xc3\xa9",
        "caf\u{c3}\u{a9}\n",
    ),
    (
        "an unknown name falls back to latin-1, not UTF-8",
        b"<meta charset=bogus-9><p>\xc3\xa9",
        "\u{c3}\u{a9}\n",
    ),
    (
        "a codec that is not a text encoding is unknown",
        b"<meta charset=hex><p>\xc3\xa9",
        "\u{c3}\u{a9}\n",
    ),
    (
        "a name with a dot is read through the aliases only",
        b"<meta charset=utf.8><p>\xc3\xa9",
        "\u{c3}\u{a9}\n",
    ),
    (
        "utf_8 and UTF8 are UTF-8",
        b"<meta charset=UTF8><p>\xc3\xa9",
        "\u{e9}\n",
    ),
    (
        "a byte order mark stays text with plain utf-8",
        b"\xef\xbb\xbf<p>x",
        "\u{feff}\nx\n",
    ),
    (
        "utf-8-sig drops the byte order mark",
        b"\xef\xbb\xbf<meta charset=utf-8-sig><p>x",
        "x\n",
    ),
    (
        "the first charset wins",
        b"<meta charset=latin1><meta charset=utf-8><p>\xc3\xa9",
        "\u{c3}\u{a9}\n",
    ),
    (
        "a quote with no name is no charset (and the tag never ends)",
        b"<meta charset='><p>\xc3\xa9",
        "\n",
    ),
    (
        "utf-16 of odd length falls back",
        b"<meta charset=utf-16><p>x</p>",
        "x\n",
    ),
];

#[test]
fn each_charset_rule_gives_the_text_python_gives() {
    for (rule, page, want) in CHARSETS {
        assert_eq!(html_to_text(page).as_deref(), Ok(*want), "{rule}");
    }
}

#[test]
fn a_charset_python_decodes_but_this_port_does_not_is_reported() {
    assert_eq!(
        html_to_text(b"<meta charset=shift_jis><p>x"),
        Err(UnsupportedCharset {
            codec: "shift_jis".to_owned()
        })
    );
    assert_eq!(
        html_to_text(b"<meta charset=cp037><p>x").unwrap_err().codec,
        "cp037"
    );
}

#[test]
fn unescape_reads_references_as_html_unescape_does() {
    for (text, want) in [
        ("no reference", "no reference"),
        ("&lt;&gt;&amp;&quot;", "<>&\""),
        ("&notit; &notin;", "\u{ac}it; \u{2209}"),
        ("&#x41;&#66;&#X43", "ABC"),
        ("&#0; &#xd800; &#x110000;", "\u{fffd} \u{fffd} \u{fffd}"),
        ("&#128;&#x81;", "\u{20ac}\u{81}"),
        ("&#1;&#xb;&#xfdd0;&#x10ffff;", ""),
        ("&;&#;&#x;&", "&;&#;&#x;&"),
        ("&ampx &amp; &lt3", "&x & <3"),
    ] {
        assert_eq!(unescape(text), want, "{text:?}");
    }
}
