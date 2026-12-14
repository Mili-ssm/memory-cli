//! `urllib.parse.unquote` for the texts whose result needs no replacement character.

/// `unquote(text)`: each run of ASCII characters has its `%XX` escapes read as bytes and decoded as UTF-8. `None`
/// where Python would put a replacement character for an invalid sequence.
#[must_use]
pub fn unquote(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_owned());
    }
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let ascii = rest.find(|c: char| !c.is_ascii()).unwrap_or(rest.len());
        if ascii > 0 {
            out.push_str(&String::from_utf8(decode(&rest.as_bytes()[..ascii])).ok()?);
            rest = &rest[ascii..];
        } else {
            let length = rest.find(|c: char| c.is_ascii()).unwrap_or(rest.len());
            out.push_str(&rest[..length]);
            rest = &rest[length..];
        }
    }
    Some(out)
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
            ("100%", "100%"),
            ("%zz%4", "%zz%4"),
            ("é%41é", "éAé"),
            ("plain", "plain"),
            ("%25", "%"),
        ] {
            assert_eq!(unquote(text).as_deref(), Some(plain), "{text}");
        }
    }

    #[test]
    fn an_invalid_sequence_is_not_judged() {
        for text in ["%C3", "%ff", "%C3é%A9", "a%E2%82"] {
            assert_eq!(unquote(text), None, "{text}");
        }
    }
}
