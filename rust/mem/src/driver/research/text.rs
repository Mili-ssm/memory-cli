//! Text helpers of the run: what a model or `mem` wrote is shown with its control characters escaped (rule 8 of the
//! driver rules), and the briefs are filled in one pass.

use mem_core::research::unfit;

/// `text` with every control character but a line feed or a tab shown as its escape (`\x1b`, `\u202e`), so a model's
/// or a child's text cannot move the cursor, recolor the terminal or hide what follows it. Python prints such text as
/// it is: this is an improvement over it.
pub(super) fn escaped(text: &str) -> String {
    escape(text, false)
}

/// [`escaped`] and also the invisible characters of mem-core's set for stored values (zero-width, soft hyphen, tag
/// characters, ...): for what a person reads in a report, a log or a saved reply, where one could hide a word.
pub(super) fn shown(text: &str) -> String {
    escape(text, true)
}

fn escape(text: &str, invisible: bool) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let bidi = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}');
        let kept = c == '\n' || c == '\t';
        if !kept && (c.is_control() || bidi || (invisible && unfit(c))) {
            let code = u32::from(c);
            let _ = match code {
                0..0x100 => write!(out, "\\x{code:02x}"),
                0x100..0x1_0000 => write!(out, "\\u{code:04x}"),
                _ => write!(out, "\\U{code:08x}"),
            };
        } else {
            out.push(c);
        }
    }
    out
}

/// `text` cut at `cap` characters, with `…` where it was cut: a cut is never silent.
pub(super) fn cut(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_owned();
    }
    format!("{}…", head(text, cap))
}

/// One line of a model's text for a report: white space collapsed, cut at `cap` characters (marked), hidden and
/// control characters shown as escapes.
pub(super) fn model_line(text: &str, cap: usize) -> String {
    shown(&cut(&mem_core::py::squash(text), cap))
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
    use super::{cut, escaped, head, model_line, render, shown};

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

    #[test]
    fn invisible_characters_are_shown_by_shown_only() {
        let text = "a\u{200b}b\u{e0041}c\u{ad}d\ne\tf";
        assert_eq!(shown(text), "a\\u200bb\\U000e0041c\\xadd\ne\tf");
        assert_eq!(
            escaped(text),
            text,
            "the model's brief keeps what it was given"
        );
    }

    #[test]
    fn a_model_line_is_one_line_cut_with_a_mark_and_escaped() {
        assert_eq!(model_line("a \n b\r\u{200b}c\x1b", 99), "a b \\u200bc\\x1b");
        assert_eq!(model_line("abcdef", 3), "abc…");
        assert_eq!(model_line("abc", 3), "abc");
        assert_eq!(cut("héllo", 2), "hé…");
    }
}
