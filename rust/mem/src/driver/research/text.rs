//! Text helpers of the run: what a model or `mem` wrote is shown with its control characters escaped (rule 8 of the
//! driver rules), and the briefs are filled in one pass.

/// `text` with every control character but a line feed or a tab shown as its escape (`\x1b`, `\u202e`), so a model's
/// or a child's text cannot move the cursor, recolor the terminal or hide what follows it. Python prints such text as
/// it is: this is an improvement over it.
pub(super) fn escaped(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let bidi = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}');
        if (c.is_control() && c != '\n' && c != '\t') || bidi {
            let code = u32::from(c);
            if code < 0x100 {
                let _ = write!(out, "\\x{code:02x}");
            } else {
                let _ = write!(out, "\\u{code:04x}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `text[:count]`.
pub(super) fn head(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

/// `render`: `{NAME}` replaced by its value in one pass, so a value that holds braces is never read as a placeholder;
/// a name without a value stays.
pub(super) fn render(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || *b == b'_')
            .count();
        let name = &after[..name_len];
        let closed = name_len > 0 && after[name_len..].starts_with('}');
        match values.iter().find(|(key, _)| *key == name) {
            Some((_, value)) if closed => {
                out.push_str(value);
                rest = &after[name_len + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{escaped, head, render};

    #[test]
    fn control_characters_are_shown_and_the_rest_is_kept() {
        assert_eq!(
            escaped("a\x1b[31mb\r\nc\td\u{202e}e\u{7f}é"),
            "a\\x1b[31mb\\x0d\nc\td\\u202ee\\x7fé"
        );
    }

    #[test]
    fn a_brief_is_filled_in_one_pass() {
        let got = render("{A} {B} {C} {a} {}", &[("A", "{B}"), ("B", "x")]);
        assert_eq!(got, "{B} x {C} {a} {}");
        assert_eq!(head("héllo", 2), "hé");
    }
}
