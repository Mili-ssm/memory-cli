//! `html.unescape`: named and numeric character references, as Python 3.12 reads them.

use std::borrow::Cow;

use super::data::entities;

/// A numeric reference is a decimal or a hexadecimal number; anything past this is out of range anyway.
const OVERFLOW: u32 = 0x11_0000;

/// The text of `source` with every character reference replaced, as `html.unescape` does.
pub(super) fn unescape(source: &str) -> Cow<'_, str> {
    if !source.contains('&') {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (replacement, used) = reference(after);
        match replacement {
            Some(text) => out.push_str(&text),
            None => out.push('&'),
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The replacement for the reference that starts right after an `&` and how many bytes it takes; `None` when no
/// reference starts there.
fn reference(after: &str) -> (Option<String>, usize) {
    let Some(number) = after.strip_prefix('#') else {
        return named(after);
    };
    let (digits, radix, prefix) = match number.as_bytes().first() {
        Some(b'x' | b'X') => (&number[1..], 16, 2),
        _ => (number, 10, 1),
    };
    let length = digits
        .bytes()
        .take_while(|b| (*b as char).is_digit(radix))
        .count();
    if length == 0 {
        // `&#` and `&#x` without digits: the first form (decimal) failed and the second needs a hex digit; the named
        // branch cannot start with `#`.
        return (None, 0);
    }
    let value = digits[..length].bytes().fold(0u32, |acc, b| {
        let digit = (b as char).to_digit(radix).unwrap_or(0);
        acc.saturating_mul(radix)
            .saturating_add(digit)
            .min(OVERFLOW)
    });
    let semicolon = usize::from(digits.as_bytes().get(length) == Some(&b';'));
    (Some(number_text(value)), prefix + length + semicolon)
}

/// `_replace_charref` for a number.
fn number_text(value: u32) -> String {
    let table = entities();
    if let Some(text) = table.replaced.get(&value) {
        return text.clone();
    }
    if (0xD800..=0xDFFF).contains(&value) || value > 0x10_FFFF {
        return "\u{fffd}".to_owned();
    }
    if table.dropped.contains(&value) {
        return String::new();
    }
    char::from_u32(value).map(String::from).unwrap_or_default()
}

/// A name of 1 to 32 characters other than tab, newline, form feed, space, `<`, `&`, `#` and `;`, and an optional `;`.
fn named(after: &str) -> (Option<String>, usize) {
    let is_name = |c: char| !matches!(c, '\t' | '\n' | '\x0c' | ' ' | '<' | '&' | '#' | ';');
    let name_end = after
        .char_indices()
        .take_while(|&(_, c)| is_name(c))
        .take(32)
        .last()
        .map(|(at, c)| at + c.len_utf8());
    let Some(name_end) = name_end else {
        return (None, 0);
    };
    let used = name_end + usize::from(after.as_bytes().get(name_end) == Some(&b';'));
    let name = &after[..used];
    let table = entities();
    if let Some(text) = table.named.get(name) {
        return (Some(text.clone()), used);
    }
    // The longest prefix that is a name, `range(len(s) - 1, 1, -1)` in characters.
    let boundaries: Vec<usize> = name.char_indices().map(|(at, _)| at).collect();
    for prefix in (2..boundaries.len()).rev() {
        let cut = boundaries[prefix];
        if let Some(text) = table.named.get(&name[..cut]) {
            return (Some(format!("{text}{}", &name[cut..])), used);
        }
    }
    (Some(format!("&{name}")), used)
}
