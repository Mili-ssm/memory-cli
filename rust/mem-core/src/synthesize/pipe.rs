//! The ` | ` layout of the lines a model writes (claims, `REF:` lines), read as the regular expressions of
//! `pipeline.py` read them: fields without a `|`, each followed by the three characters ` | `.

/// The first `count` fields of `line` and what follows them. Each field ends at the next `|`, which must have a
/// space on both sides; `None` when a separator is missing. A field may be empty.
pub(super) fn fields(line: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    let mut found = Vec::with_capacity(count);
    let mut rest = line;
    for _ in 0..count {
        let bar = rest.find('|')?;
        let spaced =
            bar >= 1 && rest.as_bytes()[bar - 1] == b' ' && rest[bar + 1..].starts_with(' ');
        if !spaced {
            return None;
        }
        found.push(&rest[..bar - 1]);
        rest = &rest[bar + 2..];
    }
    Some((found, rest))
}
