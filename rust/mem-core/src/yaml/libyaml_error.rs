//! The first line of the message PyYAML's C parser (`CSafeLoader`, libyaml) gives a text it refuses, for the texts
//! where that is certain. `libyaml-safer` is a port of libyaml, so its scanner and parser errors carry the words
//! libyaml hands PyYAML, but the port's own YAML loader (`saphyr-parser`) words its errors differently.
//!
//! `str(MarkedYAMLError)` starts with the `context` when libyaml gave one, else with the `problem`; `shown_error`
//! cuts the message to that first line. Anything this module cannot vouch for is `None`: a reader error (invalid
//! characters), and a text with an anchor, an alias or a second document before the failure, because PyYAML composes
//! while it parses and its composer errors would then come first.
//!
//! Python falls back to the pure-Python `SafeLoader` (other wording, e.g. "mapping values are not allowed here") only
//! when PyYAML was built without libyaml; the published wheels bundle it, so the binary follows the C parser's words.

use libyaml_safer::{ErrorKind, EventData, Parser};

/// What libyaml refused in a text, where its words can be vouched for.
struct Refusal {
    class: &'static str,
    context: Option<&'static str>,
    problem: &'static str,
    /// 0-based line of the problem mark (`problem_mark.line`).
    line: usize,
}

/// The class name and first message line PyYAML raises for `text`, or `None` when libyaml accepts it or the wording is
/// not certain.
#[must_use]
pub fn pyyaml_error(text: &str) -> Option<(&'static str, String)> {
    let refusal = refusal(text)?;
    Some((
        refusal.class,
        refusal.context.unwrap_or(refusal.problem).to_owned(),
    ))
}

/// The `problem` of the `MarkedYAMLError` PyYAML raises for `text` and the 0-based line of its `problem_mark` (what
/// `notes.note._yaml_problem` reports), or `None` as for [`pyyaml_error`].
#[must_use]
pub fn pyyaml_problem(text: &str) -> Option<(&'static str, usize)> {
    let refusal = refusal(text)?;
    Some((refusal.problem, refusal.line))
}

/// [`pyyaml_error`] for a text `yaml.safe_load` reads whole: a second document that follows a first one that parsed is
/// the `ComposerError` PyYAML raises before it reads on, whatever the second document holds.
#[must_use]
pub fn pyyaml_load_error(text: &str) -> Option<(&'static str, String)> {
    let refusal = refusal_of(text, true)?;
    Some((
        refusal.class,
        refusal.context.unwrap_or(refusal.problem).to_owned(),
    ))
}

fn refusal(text: &str) -> Option<Refusal> {
    refusal_of(text, false)
}

fn refusal_of(text: &str, single_document: bool) -> Option<Refusal> {
    let mut input = text.as_bytes();
    let mut parser = Parser::new();
    parser.set_input_string(&mut input);
    let mut documents = 0;
    loop {
        let error = match parser.parse() {
            Ok(event) => {
                match event.data {
                    EventData::DocumentStart { .. } => {
                        documents += 1;
                        if documents > 1 && single_document {
                            return Some(Refusal {
                                class: "ComposerError",
                                context: Some("expected a single document in the stream"),
                                problem: "but found another document",
                                line: usize::try_from(event.start_mark.line).ok()?,
                            });
                        }
                    }
                    EventData::StreamEnd
                    | EventData::Alias { .. }
                    | EventData::Scalar {
                        anchor: Some(_), ..
                    }
                    | EventData::SequenceStart {
                        anchor: Some(_), ..
                    }
                    | EventData::MappingStart {
                        anchor: Some(_), ..
                    } => return None,
                    _ => {}
                }
                if documents > 1 {
                    return None;
                }
                continue;
            }
            Err(error) => error,
        };
        let class = match error.kind() {
            ErrorKind::Scanner => "ScannerError",
            ErrorKind::Parser => "ParserError",
            _ => return None,
        };
        let mark = error.problem_mark()?;
        return Some(Refusal {
            class,
            context: error.context(),
            problem: error.problem(),
            line: usize::try_from(mark.line).ok()?,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{pyyaml_error, pyyaml_problem};

    fn first(text: &str) -> Option<String> {
        pyyaml_error(text).map(|(_, line)| line)
    }

    #[test]
    fn context_comes_before_problem() {
        assert_eq!(
            pyyaml_error("claim: [oops\n"),
            Some(("ParserError", "while parsing a flow sequence".to_owned()))
        );
    }

    #[test]
    fn a_scanner_problem_without_context_is_the_first_line() {
        assert_eq!(
            first("a: b: c\n").as_deref(),
            Some("mapping values are not allowed in this context")
        );
    }

    #[test]
    fn the_problem_and_its_line_are_the_marked_ones() {
        assert_eq!(
            pyyaml_problem("a: 1\nb: [oops\n"),
            Some(("did not find expected ',' or ']'", 2))
        );
        assert_eq!(
            pyyaml_problem("a: [\n"),
            Some(("did not find expected node content", 1))
        );
        assert_eq!(pyyaml_problem("a: fine\n"), None);
    }

    #[test]
    fn accepted_text_has_no_error() {
        assert_eq!(first("claim: fine\n"), None);
    }

    #[test]
    fn anchors_aliases_and_second_documents_stay_unmapped() {
        assert_eq!(first("a: &x 1\nb: [\n"), None);
        assert_eq!(first("a: *x\nb: [\n"), None);
        assert_eq!(first("a: 1\n---\nb: [\n"), None);
    }

    #[test]
    fn a_second_document_is_a_composer_error_for_a_text_read_whole() {
        assert_eq!(
            super::pyyaml_load_error("a: 1\n---\nb: [\n"),
            Some((
                "ComposerError",
                "expected a single document in the stream".to_owned()
            ))
        );
        assert_eq!(
            super::pyyaml_load_error("a: [\n---\nb: 1\n").map(|e| e.0),
            Some("ParserError")
        );
    }
}
