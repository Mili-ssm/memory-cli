//! YAML emitting for the records the engine writes: the Rust twin of its `yaml.safe_dump` calls.
//!
//! The emitter is `libyaml-safer` (a safe port of libyaml, the reference PyYAML's scalar analysis follows). It
//! decides plain, single-quoted or double-quoted style; this module is the *representer* only: it tells the emitter
//! which plain scalars would read back as another type (`'yes'`, `'2026-01-01'`) with the same resolver table the
//! loader uses, and picks the collection style per [`Layout`]. Unicode is kept and lines are never folded.
//!
//! Contract (owner decision, 2026-12-05): not byte parity with PyYAML but (1) PyYAML's Safe and Hub loaders read
//! back the value that was written, (2) emitting what was emitted gives the same bytes, (3) plain readable block
//! YAML. `tests/parity/test_yaml_emit.py` measures all three; the byte-match rate is reported, not required.
//! Accepted divergences from `yaml.safe_dump`, pinned by the tests below:
//! - characters beyond the BMP (emoji) stay as they are in double-quoted text; PyYAML writes `\U0001F600`;
//! - NEL, LS and PS (U+0085, U+2028, U+2029) are escaped (`"\N"`) and round-trip; PyYAML single-quotes them and
//!   then reads them back changed;
//! - an empty-string key is written `'': v`; PyYAML writes `? ''` then `: v`; a key holding CR is the reverse
//!   (`? "\r"` here, `"\r": v` there); both read back the same;
//! - a datetime is written as PyYAML does (`isoformat(' ')`, plain) in [`Layout::Block`] only; in the flow layouts it
//!   is refused, because libyaml cannot keep the colon of a time plain in a flow collection, which PyYAML writes as
//!   `!!timestamp '...'`.

use super::python::str_of;
use super::scalar::{self, Kind};
use super::{Error, Profile, Value};
use libyaml_safer::{Emitter, Encoding, Event, MappingStyle, ScalarStyle, SequenceStyle};

const TAG_PREFIX: &str = "tag:yaml.org,2002:";
const WIDTH: i32 = 1_000_000;

/// Collection style, named by the engine call site it reproduces (`default_flow_style` of its `safe_dump`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `default_flow_style=False` (or unset): block everywhere. Memory records, `mem-project.yaml`.
    Block,
    /// `default_flow_style=None`: a collection that holds no collection is flow (`[a, b]`), the rest block. Notes
    /// (`commands.edit._dump_frontmatter`) and syntheses.
    LeafFlow,
    /// `default_flow_style=True`: flow everywhere. The `topics.yaml` entries of `mem import`.
    Flow,
}

fn is_collection(value: &Value) -> bool {
    matches!(value, Value::List(_) | Value::Map(_))
}

fn flow(value: &Value, layout: Layout) -> bool {
    match layout {
        Layout::Block => false,
        Layout::Flow => true,
        Layout::LeafFlow => match value {
            Value::List(items) => !items.iter().any(is_collection),
            Value::Map(pairs) => !pairs
                .iter()
                .any(|(key, item)| is_collection(key) || is_collection(item)),
            _ => true,
        },
    }
}

/// The text PyYAML's `represent_float` writes.
fn float_text(number: f64) -> String {
    if number.is_nan() {
        ".nan".into()
    } else if number.is_infinite() {
        if number < 0.0 { "-.inf" } else { ".inf" }.into()
    } else {
        let repr = crate::py::repr::repr_float(number);
        match repr.split_once('e') {
            // `1e+22` reads as a string in YAML 1.1: the mantissa needs a point.
            Some((mantissa, exponent)) if !mantissa.contains('.') => {
                format!("{mantissa}.0e{exponent}")
            }
            _ => repr,
        }
    }
}

fn scalar_event(tag: &str, text: &str, plain: bool, quoted: bool) -> Event {
    Event::scalar(
        None,
        Some(&format!("{TAG_PREFIX}{tag}")),
        text,
        plain,
        quoted,
        ScalarStyle::Any,
    )
}

fn emit_value(emitter: &mut Emitter, value: &Value, layout: Layout) -> Result<(), Error> {
    let event = match value {
        Value::Null => scalar_event("null", "null", true, false),
        Value::Bool(b) => scalar_event("bool", if *b { "true" } else { "false" }, true, false),
        Value::Int(digits) => scalar_event("int", digits, true, false),
        Value::Float(number) => scalar_event("float", &float_text(*number), true, false),
        Value::Date(text) => scalar_event("timestamp", text, true, false),
        // Only a text that plain style would read back as a string may be plain.
        Value::Str(text) => scalar_event(
            "str",
            text,
            scalar::resolve(text, Profile::Safe) == Kind::Str,
            true,
        ),
        Value::DateTime { .. } if layout != Layout::Block => {
            return Err(Error::new(
                "a datetime cannot be written in a flow collection",
            ));
        }
        // `represent_datetime`: `data.isoformat(' ')`, which is Python's `str(datetime)`.
        Value::DateTime { .. } => scalar_event("timestamp", &str_of(value), true, false),
        Value::List(items) => {
            let style = if flow(value, layout) {
                SequenceStyle::Flow
            } else {
                SequenceStyle::Block
            };
            emitter.emit(Event::sequence_start(
                None,
                Some(&format!("{TAG_PREFIX}seq")),
                true,
                style,
            ))?;
            for item in items {
                emit_value(emitter, item, layout)?;
            }
            return Ok(emitter.emit(Event::sequence_end())?);
        }
        Value::Map(pairs) => {
            let style = if flow(value, layout) {
                MappingStyle::Flow
            } else {
                MappingStyle::Block
            };
            emitter.emit(Event::mapping_start(
                None,
                Some(&format!("{TAG_PREFIX}map")),
                true,
                style,
            ))?;
            for (key, item) in pairs {
                emit_value(emitter, key, layout)?;
                emit_value(emitter, item, layout)?;
            }
            return Ok(emitter.emit(Event::mapping_end())?);
        }
    };
    Ok(emitter.emit(event)?)
}

impl From<libyaml_safer::Error> for Error {
    fn from(error: libyaml_safer::Error) -> Self {
        Error::new(error.to_string())
    }
}

/// The YAML document text of `value` in the given layout, as `yaml.safe_dump(value, sort_keys=False,
/// allow_unicode=True, width=10**6, default_flow_style=...)` would write it, within the divergences listed in the
/// module documentation.
///
/// # Errors
/// When the value holds a datetime in a flow layout, or the emitter refuses it.
pub fn dump(value: &Value, layout: Layout) -> Result<String, Error> {
    let mut out = Vec::new();
    {
        let mut emitter = Emitter::new();
        emitter.set_output_string(&mut out);
        emitter.set_unicode(true);
        emitter.set_width(WIDTH);
        emitter.emit(Event::stream_start(Encoding::Utf8))?;
        emitter.emit(Event::document_start(None, &[], true))?;
        emit_value(&mut emitter, value, layout)?;
        emitter.emit(Event::document_end(true))?;
        emitter.emit(Event::stream_end())?;
        emitter.flush()?;
    }
    String::from_utf8(out).map_err(|e| Error::new(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{Layout, dump};
    use crate::yaml::{Profile, Value, load};

    fn s(text: &str) -> Value {
        Value::Str(text.into())
    }

    fn map(pairs: Vec<(&str, Value)>) -> Value {
        Value::Map(pairs.into_iter().map(|(k, v)| (s(k), v)).collect())
    }

    fn block(value: &Value) -> String {
        dump(value, Layout::Block).expect("a writable value")
    }

    #[test]
    fn quotes_exactly_the_strings_that_would_read_back_as_another_type() {
        let quoted = [
            "2026-11-07",
            "yes",
            "null",
            "1234",
            "1.5",
            "0x1f",
            "12:30",
            "",
            " ",
            "- a",
            "a: b",
        ];
        for text in quoted {
            assert_eq!(
                block(&map(vec![("k", s(text))])),
                format!("k: '{text}'\n"),
                "{text:?}"
            );
        }
        for text in ["a:b", "a#b", "it's", "?a", "2026-11", "1.5.0", "café ✓"] {
            assert_eq!(
                block(&map(vec![("k", s(text))])),
                format!("k: {text}\n"),
                "{text:?}"
            );
        }
        assert_eq!(block(&map(vec![("k", s("'q'"))])), "k: '''q'''\n");
    }

    #[test]
    fn the_layouts_follow_the_engine_call_sites() {
        let list = Value::List(vec![s("a"), s("b")]);
        let nested = map(vec![("sources", list), ("n", Value::Int("1".into()))]);
        assert_eq!(
            dump(&nested, Layout::Block).unwrap(),
            "sources:\n- a\n- b\nn: 1\n"
        );
        assert_eq!(
            dump(&nested, Layout::LeafFlow).unwrap(),
            "sources: [a, b]\nn: 1\n"
        );
        let leaf = map(vec![("a", s("x")), ("b", Value::Int("1".into()))]);
        assert_eq!(dump(&leaf, Layout::LeafFlow).unwrap(), "{a: x, b: 1}\n");
        let deep = map(vec![
            ("outer", nested.clone()),
            ("empty", Value::List(vec![])),
        ]);
        assert_eq!(
            dump(&deep, Layout::LeafFlow).unwrap(),
            "outer:\n  sources: [a, b]\n  n: 1\nempty: []\n"
        );
        assert_eq!(
            dump(&deep, Layout::Flow).unwrap(),
            "{outer: {sources: [a, b], n: 1}, empty: []}\n"
        );
    }

    #[test]
    fn scalars_are_written_like_pyyaml() {
        let value = map(vec![
            ("nil", Value::Null),
            ("bool", Value::Bool(false)),
            ("big", Value::Int("-100000000000000000000".into())),
            ("date", Value::Date("2026-12-05".into())),
            ("float", Value::Float(1.5)),
        ]);
        assert_eq!(
            block(&value),
            "nil: null\nbool: false\nbig: -100000000000000000000\ndate: 2026-12-05\nfloat: 1.5\n"
        );
    }

    #[test]
    fn a_datetime_is_written_as_pyyaml_does_in_block_layout_only() {
        let at = |text: &str, offset| Value::DateTime {
            text: text.into(),
            offset,
        };
        let value = map(vec![
            ("naive", at("2026-12-01T10:00:00.000000", None)),
            ("micro", at("2026-12-01T10:00:00.250000", None)),
            ("utc", at("2026-12-01T10:00:00.000000", Some(0))),
            ("east", at("2026-12-01T10:00:00.000000", Some(19800))),
            ("west", at("2026-12-01T10:00:00.000000", Some(-3600))),
        ]);
        let text = block(&value);
        assert_eq!(
            text,
            "naive: 2026-12-01 10:00:00\nmicro: 2026-12-01 10:00:00.250000\nutc: 2026-12-01 10:00:00+00:00\n\
             east: 2026-12-01 10:00:00+05:30\nwest: 2026-12-01 10:00:00-01:00\n"
        );
        assert_eq!(load(&text, Profile::Safe).unwrap(), value);
        for layout in [Layout::LeafFlow, Layout::Flow] {
            assert!(dump(&value, layout).is_err(), "{layout:?}");
        }
    }

    #[test]
    fn accepted_divergence_empty_key_stays_a_simple_key() {
        // PyYAML: `? ''\n: x`
        assert_eq!(block(&map(vec![("", s("x"))])), "'': x\n");
    }

    #[test]
    fn accepted_divergence_cr_key_is_explicit() {
        // PyYAML: `"\r": x`
        assert_eq!(block(&map(vec![("\r", s("x"))])), "? \"\\r\"\n: x\n");
    }

    #[test]
    fn what_is_written_loads_back_and_writes_the_same_bytes() {
        let value = map(vec![
            ("kind", s("decision")),
            ("claim", s("yes: 'no' # 2026-01-01 \u{85} 😀\t")),
            ("created", Value::Date("2026-12-05".into())),
            ("n", Value::Int("3".into())),
            ("sources", Value::List(vec![s("a b"), s("1e3"), s("")])),
            (
                "nested",
                map(vec![("x", Value::Null), ("f", Value::Float(1e22))]),
            ),
        ]);
        for layout in [Layout::Block, Layout::LeafFlow, Layout::Flow] {
            let first = dump(&value, layout).unwrap();
            let loaded = load(&first, Profile::Safe).unwrap();
            assert_eq!(loaded, value, "{layout:?}\n{first}");
            assert_eq!(dump(&loaded, layout).unwrap(), first, "{layout:?}");
        }
    }
}
