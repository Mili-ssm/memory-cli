//! Code in a part, as `syntheses/units.py` and `syntheses/document.py` see it: fences (`_FENCE`, `_next_fence`),
//! the spans of a line (`_inline`) and the text `document._CODE_TEXT` removes before the shown numbers are read.

/// The marker of a line that opens or closes a fence (`units._FENCE`): up to three spaces, then three or more
/// backticks or tildes.
pub(super) fn fence_marker(line: &str) -> Option<u8> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take(3).take_while(|b| **b == b' ').count();
    let rest = &bytes[indent..];
    let marker = *rest.first().filter(|b| matches!(b, b'`' | b'~'))?;
    (rest.len() >= 3 && rest[..3].iter().all(|b| *b == marker)).then_some(marker)
}

/// `units._next_fence`: the state after a line with `marker`.
pub(super) fn next_fence(fence: Option<u8>, marker: u8) -> Option<u8> {
    if fence == Some(marker) {
        None
    } else {
        fence.or(Some(marker))
    }
}

fn run_of_ticks(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|b| **b == b'`').count()
}

/// The end of the code span that opens with the run of backticks at `open` (`units._inline`), if one closes on the
/// line: a run of the same length, no longer and no shorter.
pub(super) fn span_end(raw: &str, open: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    let n = run_of_ticks(bytes, open);
    let ticks = "`".repeat(n);
    let mut at = open + n;
    loop {
        at += raw[at..].find(&ticks)?;
        if run_of_ticks(bytes, at) == n {
            return Some(at + n);
        }
        at += run_of_ticks(bytes, at);
    }
}

/// `document._CODE_TEXT`: the end of the code that starts at `at` in `text`, a fenced block (it closes on any
/// later line that opens with a fence) or an inline span of one line.
fn code_end(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let line_start = at == 0 || bytes[at - 1] == b'\n';
    let fence = |p: usize| text[p..].starts_with("```") || text[p..].starts_with("~~~");
    if line_start && fence(at) {
        let close = text[at + 3..]
            .match_indices('\n')
            .map(|(n, _)| at + 3 + n + 1)
            .find(|p| fence(*p));
        if let Some(close) = close {
            return Some(
                text[close + 3..]
                    .find('\n')
                    .map_or(text.len(), |n| close + 3 + n),
            );
        }
    }
    if bytes[at] != b'`' {
        return None;
    }
    let length = bytes[at + 1..]
        .iter()
        .position(|b| matches!(b, b'`' | b'\n'))?;
    (bytes[at + 1 + length] == b'`').then_some(at + length + 2)
}

/// `_CODE_TEXT.sub("", text)`.
pub(super) fn without_code(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let (mut kept, mut at) = (0, 0);
    while at < bytes.len() {
        match matches!(bytes[at], b'`' | b'~')
            .then(|| code_end(text, at))
            .flatten()
        {
            Some(end) => {
                out.push_str(&text[kept..at]);
                (kept, at) = (end, end);
            }
            None => at += 1,
        }
    }
    out.push_str(&text[kept..]);
    out
}

#[cfg(test)]
mod tests;
