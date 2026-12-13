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

/// The class name and first message line PyYAML raises for `text`, or `None` when libyaml accepts it or the wording is
/// not certain.
#[must_use]
pub fn pyyaml_error(text: &str) -> Option<(&'static str, String)> {
    let mut input = text.as_bytes();
    let mut parser = Parser::new();
    parser.set_input_string(&mut input);
    let mut documents = 0;
    loop {
        let error = match parser.parse() {
            Ok(event) => {
                match event.data {
                    EventData::DocumentStart { .. } => documents += 1,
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
        let first = error.context().unwrap_or_else(|| error.problem());
        return Some((class, first.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::pyyaml_error;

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
    fn accepted_text_has_no_error() {
        assert_eq!(first("claim: fine\n"), None);
    }

    #[test]
    fn anchors_aliases_and_second_documents_stay_unmapped() {
        assert_eq!(first("a: &x 1\nb: [\n"), None);
        assert_eq!(first("a: *x\nb: [\n"), None);
        assert_eq!(first("a: 1\n---\nb: [\n"), None);
    }
}
