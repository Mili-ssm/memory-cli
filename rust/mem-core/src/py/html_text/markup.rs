//! The regular expressions of `html.parser` as scanners over bytes: every delimiter is ASCII, and a byte of a
//! multi-byte character never equals one, so a byte position is always a character boundary.
//!
//! Only the regex semantics the parser relies on are kept, including the one backtracking step that matters: a quoted
//! attribute value with no closing quote gives back a space after `=` and reads an empty value.

/// The five characters HTML calls whitespace: `[\t\n\r\f ]`.
pub(super) fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | b' ')
}

/// One attribute of a start tag.
pub(super) struct Attribute {
    pub(super) name: String,
    /// `None` when the attribute has no `=`; else the value between the quotes, references not yet resolved.
    pub(super) value: Option<String>,
}

fn skip(s: &[u8], mut at: usize, accept: impl Fn(u8) -> bool) -> usize {
    while s.get(at).is_some_and(|b| accept(*b)) {
        at += 1;
    }
    at
}

/// `(?<=['"\t\n\r\f /])`: the character before `at` ends a name or a value.
fn after_separator(s: &[u8], at: usize) -> bool {
    at > 0 && (matches!(s[at - 1], b'\'' | b'"' | b'/') || is_space(s[at - 1]))
}

/// `[^\t\n\r\f />][^\t\n\r\f /=>]*` at `at` with the lookbehind: the end of an attribute name.
fn attribute_name(s: &[u8], at: usize) -> Option<usize> {
    let first = *s.get(at)?;
    if !after_separator(s, at) || is_space(first) || matches!(first, b'/' | b'>') {
        return None;
    }
    Some(skip(s, at + 1, |b| {
        !(is_space(b) || matches!(b, b'/' | b'=' | b'>'))
    }))
}

/// `[\t\n\r\f ]*=[\t\n\r\f ]*('[^']*'|"[^"]*"|(?!['"])[^>\t\n\r\f ]*)` at `at`: where the value starts and ends.
fn attribute_value(s: &[u8], at: usize) -> Option<(usize, usize)> {
    let equals = skip(s, at, is_space);
    if s.get(equals) != Some(&b'=') {
        return None;
    }
    let spaces_from = equals + 1;
    let start = skip(s, spaces_from, is_space);
    match s.get(start) {
        Some(&quote @ (b'\'' | b'"')) => {
            if let Some(close) = s[start + 1..].iter().position(|b| *b == quote) {
                return Some((start, start + 1 + close + 1));
            }
            // No closing quote: the spaces give one back and the bare alternative reads nothing.
            (start > spaces_from).then(|| (start - 1, start - 1))
        }
        _ => Some((start, skip(s, start, |b| !(is_space(b) || b == b'>')))),
    }
}

/// `locatetagend` from the first character of a tag name: the end of the tag, after its `>` when there is one.
pub(super) fn locate_tag_end(s: &[u8], name_start: usize) -> usize {
    let name_end = skip(s, name_start + 1, |b| {
        !(is_space(b) || matches!(b, b'/' | b'>'))
    });
    let mut at = skip(s, name_end, |b| is_space(b) || b == b'/');
    while let Some(end) = attribute_name(s, at) {
        at = attribute_value(s, end).map_or(end, |(_, end)| end);
        at = skip(s, at, |b| is_space(b) || b == b'/');
    }
    if s.get(at) == Some(&b'>') {
        at += 1;
    }
    at
}

/// `(?:[\t\n\r\f ]|/(?!>))*`: spaces and slashes that do not start `/>`.
fn skip_tolerant(s: &[u8], mut at: usize) -> usize {
    while let Some(&b) = s.get(at) {
        if is_space(b) || (b == b'/' && s.get(at + 1) != Some(&b'>')) {
            at += 1;
        } else {
            break;
        }
    }
    at
}

/// `tagfind_tolerant` from the first character of a tag name: the name and where the attributes start.
pub(super) fn tag_name(s: &[u8], name_start: usize) -> (&str, usize) {
    let end = skip(s, name_start + 1, |b| {
        !(is_space(b) || matches!(b, b'/' | b'>'))
    });
    // The name's bounds are ASCII delimiters, so the slice is whole characters.
    let name = std::str::from_utf8(&s[name_start..end]).unwrap_or_default();
    (name, skip_tolerant(s, end))
}

/// `attrfind_tolerant` at `at`: the attribute and where the next one starts.
pub(super) fn attribute(s: &[u8], at: usize) -> Option<(Attribute, usize)> {
    let name_end = attribute_name(s, at)?;
    let value = attribute_value(s, name_end);
    let end = skip_tolerant(s, value.map_or(name_end, |(_, end)| end));
    let text = |from: usize, to: usize| String::from_utf8_lossy(&s[from..to]).into_owned();
    let value = value.map(|(from, to)| {
        let quoted = to - from >= 2 && matches!(s[from], b'\'' | b'"') && s[from] == s[to - 1];
        if quoted {
            text(from + 1, to - 1)
        } else {
            text(from, to)
        }
    });
    Some((
        Attribute {
            name: text(at, name_end),
            value,
        },
        end,
    ))
}

/// The first `-->` or `--!>` at or after `from`: where the comment text ends and where the markup resumes.
pub(super) fn comment_close(s: &[u8], from: usize) -> Option<(usize, usize)> {
    (from..s.len()).find_map(|at| {
        if !s[at..].starts_with(b"--") {
            return None;
        }
        match s.get(at + 2) {
            Some(b'>') => Some((at, at + 3)),
            Some(b'!') if s.get(at + 3) == Some(&b'>') => Some((at, at + 4)),
            _ => None,
        }
    })
}

/// `-?>` at `at`: the abrupt end of a comment (`<!-->`, `<!--->`).
pub(super) fn comment_abrupt_close(s: &[u8], at: usize) -> Option<usize> {
    let at = at + usize::from(s.get(at) == Some(&b'-'));
    (s.get(at) == Some(&b'>')).then_some(at + 1)
}

/// `</name(?=[\t\n\r\f />])` ignoring ASCII case: the first end tag of a raw text element at or after `from`.
pub(super) fn raw_text_end(s: &[u8], from: usize, name: &str) -> Option<usize> {
    let name = name.as_bytes();
    (from..s.len()).find(|&at| {
        s[at..].starts_with(b"</")
            && s.get(at + 2..at + 2 + name.len())
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
            && s.get(at + 2 + name.len())
                .is_some_and(|b| is_space(*b) || matches!(b, b'/' | b'>'))
    })
}
