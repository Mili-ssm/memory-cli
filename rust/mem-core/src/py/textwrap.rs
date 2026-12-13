//! `textwrap.fill(text, width)` for a text of single spaces (what `" ".join(text.split())` leaves): the words and the
//! breaks of a word longer than the line, as Python's `TextWrapper` with its defaults. A hyphen is where Python may
//! also break a word, a rule this port does not carry: a text with one wider than the line is `None`. So is a word
//! that must be cut where the line is already full: Python 3.12 and 3.15 differ on the space left at its end.

/// The text broken into lines of at most `width` characters joined by newlines; `None` where Python's hyphen rules
/// could change the breaks (a `-` in a text longer than the line, a cut at a full line). `width` is at least 1.
#[must_use]
pub fn fill(text: &str, width: usize) -> Option<String> {
    if text.chars().count() <= width {
        return Some(text.to_owned());
    }
    if text.contains('-') {
        return None;
    }
    let mut chunks = chunks_of(text);
    chunks.reverse();
    let mut lines: Vec<String> = Vec::new();
    while !chunks.is_empty() {
        let mut line: Vec<String> = Vec::new();
        let mut used = 0;
        if !lines.is_empty() && chunks.last().is_some_and(|c| is_blank(c)) {
            chunks.pop();
        }
        while let Some(chunk) = chunks.last() {
            let size = chunk.chars().count();
            if used + size > width {
                break;
            }
            used += size;
            line.push(chunks.pop().unwrap_or_default());
        }
        if chunks.last().is_some_and(|c| c.chars().count() > width) {
            if used == width {
                return None;
            }
            break_long_word(&mut chunks, &mut line, width - used);
        }
        if line.last().is_some_and(|c| is_blank(c)) {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.concat());
        }
    }
    Some(lines.join("\n"))
}

fn is_blank(chunk: &str) -> bool {
    chunk.chars().all(|c| c == ' ')
}

/// The words and the single spaces between them.
fn chunks_of(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    for (n, word) in text.split(' ').enumerate() {
        if n > 0 {
            chunks.push(" ".to_owned());
        }
        if !word.is_empty() {
            chunks.push(word.to_owned());
        }
    }
    chunks
}

/// `_handle_long_word` with `break_long_words`: the first `room` characters of the word end the line.
fn break_long_word(chunks: &mut [String], line: &mut Vec<String>, room: usize) {
    let Some(word) = chunks.last_mut() else {
        return;
    };
    let cut = word
        .char_indices()
        .nth(room)
        .map_or(word.len(), |(at, _)| at);
    line.push(word[..cut].to_owned());
    *word = word[cut..].to_owned();
}

#[cfg(test)]
mod tests {
    use super::fill;

    #[test]
    fn a_short_text_is_left_alone_and_a_long_one_breaks_at_spaces() {
        assert_eq!(fill("one two", 7).as_deref(), Some("one two"));
        assert_eq!(fill("aaa bbb ccc", 7).as_deref(), Some("aaa bbb\nccc"));
        assert_eq!(fill("aaa bbb ccc", 8).as_deref(), Some("aaa bbb\nccc"));
    }

    #[test]
    fn a_word_longer_than_the_line_is_cut_where_the_line_ends() {
        assert_eq!(fill("ab cdefghij", 5).as_deref(), Some("ab cd\nefghi\nj"));
        assert_eq!(fill("abcdefgh ij", 3).as_deref(), Some("abc\ndef\ngh\nij"));
        assert_eq!(fill("héllo wörld", 4).as_deref(), Some("héll\no wö\nrld"));
    }

    #[test]
    fn a_hyphen_in_a_long_text_is_left_to_python() {
        assert_eq!(fill("aaa-bbb ccc", 5), None);
        assert_eq!(fill("a-b", 5).as_deref(), Some("a-b"));
    }

    #[test]
    fn a_cut_at_a_full_line_is_left_to_python() {
        assert_eq!(fill("A global decision", 7), None);
        assert_eq!(fill("abc defghij", 4), None);
    }
}
