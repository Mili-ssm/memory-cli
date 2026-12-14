//! `urllib.parse.unquote`.

/// `unquote(text)`: each run of ASCII characters has its `%XX` escapes read as bytes and decoded as UTF-8, an invalid
/// sequence becoming one U+FFFD per maximal subpart (`errors="replace"`, as `String::from_utf8_lossy` does).
#[must_use]
pub fn unquote(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let ascii = rest.find(|c: char| !c.is_ascii()).unwrap_or(rest.len());
        if ascii > 0 {
            out.push_str(&String::from_utf8_lossy(&decode(&rest.as_bytes()[..ascii])));
            rest = &rest[ascii..];
        } else {
            let length = rest.find(|c: char| c.is_ascii()).unwrap_or(rest.len());
            out.push_str(&rest[..length]);
            rest = &rest[length..];
        }
    }
    out
}

fn decode(run: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(run.len());
    let mut at = 0;
    while at < run.len() {
        let hex = |i: usize| run.get(i).and_then(|b| char::from(*b).to_digit(16));
        match (run[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(u8::try_from(high * 16 + low).unwrap_or(0));
                at += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::unquote;

    #[test]
    fn escapes_are_read_as_utf8_runs_of_ascii_text() {
        for (text, plain) in [
            ("a%20b", "a b"),
            ("l%72u.md", "lru.md"),
            ("%2e%2E/x", "../x"),
            ("%C3%A9t%c3%a9", "été"),
            ("a%20b%C3%A9%zz%4", "a bé%zz%4"),
            ("100%", "100%"),
            ("%zz%4", "%zz%4"),
            ("é%41é", "éAé"),
            ("plain", "plain"),
            ("%25", "%"),
        ] {
            assert_eq!(unquote(text), plain, "{text}");
        }
    }

    #[test]
    fn an_invalid_sequence_becomes_replacement_characters_as_python_decodes_it() {
        // Expected values from `urllib.parse.unquote` (CPython 3.15 and 3.12 agree).
        for (text, plain) in [
            ("%C3", "\u{fffd}"),
            ("%ff", "\u{fffd}"),
            ("%C3é%A9", "\u{fffd}é\u{fffd}"),
            ("a%E2%82", "a\u{fffd}"),
            ("%E2%82x", "\u{fffd}x"),
            ("%C3\u{e9}", "\u{fffd}\u{e9}"),
            ("\u{e9}%A9", "\u{e9}\u{fffd}"),
            ("%E2\u{20ac}%AC", "\u{fffd}\u{20ac}\u{fffd}"),
            ("%F0%9F\u{1f600}%98", "\u{fffd}\u{1f600}\u{fffd}"),
            ("%F0%9F%98", "\u{fffd}"),
            ("%C0%80", "\u{fffd}\u{fffd}"),
            ("%ED%A0%80", "\u{fffd}\u{fffd}\u{fffd}"),
            ("%F4%90%80%80", "\u{fffd}\u{fffd}\u{fffd}\u{fffd}"),
        ] {
            assert_eq!(unquote(text), plain, "{text}");
        }
    }
}
