//! The JSON of a background job's files as Python's `json` reads and writes it: objects keep the order of their
//! keys (a rewritten status file keeps every key where it was), `json.dumps` separators with ASCII escapes, and
//! floats as `repr` prints them. `serde_json::Value` sorts its keys, so it cannot carry a file back to disk.

use mem_core::py::json::{self as py_json, OnlyPython};
use mem_core::py::repr_float;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::fmt::{self, Write as _};

/// A JSON value; an object is a list of pairs in file order, a repeated key keeps its first place and last value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Int(i64),
    /// An integer past `i64` (Python's `int` has no limit); only read back and written as it came.
    Big(String),
    Float(f64),
    Str(String),
    List(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// The value of `key` of an object.
    #[must_use]
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Python truthiness.
    #[must_use]
    pub(crate) fn truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(flag) => *flag,
            Json::Int(n) => *n != 0,
            Json::Big(_) => true,
            Json::Float(f) => *f != 0.0,
            Json::Str(s) => !s.is_empty(),
            Json::List(items) => !items.is_empty(),
            Json::Obj(pairs) => !pairs.is_empty(),
        }
    }

    /// `json.dumps(value)`.
    #[must_use]
    pub(crate) fn dumps(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, true, None, 0);
        out
    }

    /// `json.dumps(value, ensure_ascii=False, indent=1)`.
    #[must_use]
    pub(crate) fn dumps_indented(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, false, Some(1), 0);
        out
    }

    fn write(&self, out: &mut String, ascii: bool, indent: Option<usize>, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
            Json::Int(n) => {
                let _ = write!(out, "{n}");
            }
            Json::Big(digits) => out.push_str(digits),
            Json::Float(f) if f.is_nan() => out.push_str("NaN"),
            Json::Float(f) if f.is_infinite() => {
                out.push_str(if *f < 0.0 { "-Infinity" } else { "Infinity" });
            }
            Json::Float(f) => out.push_str(&repr_float(*f)),
            Json::Str(text) => write_string(out, text, ascii),
            Json::List(items) => write_items(
                out,
                items.iter().map(|v| (None, v)),
                '[',
                ']',
                ascii,
                indent,
                depth,
            ),
            Json::Obj(pairs) => write_items(
                out,
                pairs.iter().map(|(k, v)| (Some(k.as_str()), v)),
                '{',
                '}',
                ascii,
                indent,
                depth,
            ),
        }
    }
}

/// The elements of a list or object between `open` and `close`, each as `key: value` when it has a key.
fn write_items<'a>(
    out: &mut String,
    items: impl ExactSizeIterator<Item = (Option<&'a str>, &'a Json)>,
    open: char,
    close: char,
    ascii: bool,
    indent: Option<usize>,
    depth: usize,
) {
    out.push(open);
    let empty = items.len() == 0;
    for (i, (key, value)) in items.enumerate() {
        match indent {
            Some(width) => {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                out.push_str(&" ".repeat(width * (depth + 1)));
            }
            None if i > 0 => out.push_str(", "),
            None => {}
        }
        if let Some(key) = key {
            write_string(out, key, ascii);
            out.push_str(": ");
        }
        value.write(out, ascii, indent, depth + 1);
    }
    if let (Some(width), false) = (indent, empty) {
        out.push('\n');
        out.push_str(&" ".repeat(width * depth));
    }
    out.push(close);
}

/// `json.encoder`'s string: `\n`-style escapes and `\u00XX` for control characters; with `ascii`, everything
/// above `~` as `\uXXXX` (a surrogate pair past the BMP).
fn write_string(out: &mut String, text: &str, ascii: bool) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if ascii && (c as u32) > 0x7e => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Json;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }

            fn visit_bool<E>(self, flag: bool) -> Result<Json, E> {
                Ok(Json::Bool(flag))
            }

            fn visit_i64<E>(self, n: i64) -> Result<Json, E> {
                Ok(Json::Int(n))
            }

            fn visit_u64<E>(self, n: u64) -> Result<Json, E> {
                Ok(i64::try_from(n).map_or_else(|_| Json::Big(n.to_string()), Json::Int))
            }

            fn visit_f64<E>(self, f: f64) -> Result<Json, E> {
                Ok(Json::Float(f))
            }

            fn visit_str<E>(self, text: &str) -> Result<Json, E> {
                Ok(Json::Str(text.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::List(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut pairs: Vec<(String, Json)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Json>()? {
                    match pairs.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = value,
                        None => pairs.push((key, value)),
                    }
                }
                Ok(Json::Obj(pairs))
            }
        }
        deserializer.deserialize_any(Reader)
    }
}

/// `json.loads(text)`: `Ok(None)` when Python raises `ValueError` too.
///
/// # Errors
/// [`OnlyPython`] for text Python reads and this reader does not (`NaN`, a number out of range, a lone surrogate
/// escape, nesting past 128).
pub(crate) fn parse(text: &str) -> Result<Option<Json>, OnlyPython> {
    match serde_json::from_str::<Json>(text) {
        Ok(value) => Ok(Some(value)),
        Err(_) => py_json::parse(text).map(|_| None),
    }
}

#[cfg(test)]
mod tests {
    use super::{Json, parse};

    fn read(text: &str) -> Json {
        parse(text).expect("readable").expect("json")
    }

    #[test]
    fn an_object_keeps_the_order_of_its_keys_and_a_repeated_key_its_first_place() {
        let value = read(r#"{"b": 1, "a": {"z": 1, "y": 2}, "b": 3}"#);
        assert_eq!(value.dumps(), r#"{"b": 3, "a": {"z": 1, "y": 2}}"#);
    }

    #[test]
    fn dumps_is_json_dumps_with_ascii_escapes_and_float_reprs() {
        let value = Json::Obj(vec![
            ("t".into(), Json::Str("é\u{1F600}\"\n\u{1}".into())),
            ("f".into(), Json::Float(1.5e-5)),
            ("g".into(), Json::Float(0.0)),
            (
                "n".into(),
                Json::List(vec![Json::Null, Json::Bool(true), Json::Int(-2)]),
            ),
            ("e".into(), Json::List(vec![])),
        ]);
        assert_eq!(
            value.dumps(),
            r#"{"t": "\u00e9\ud83d\ude00\"\n\u0001", "f": 1.5e-05, "g": 0.0, "n": [null, true, -2], "e": []}"#
        );
    }

    #[test]
    fn the_indented_form_is_indent_one_without_ascii_escapes() {
        let value = read(r#"[{"a": "é", "b": []}, {}]"#);
        assert_eq!(
            value.dumps_indented(),
            "[\n {\n  \"a\": \"é\",\n  \"b\": []\n },\n {}\n]"
        );
    }

    #[test]
    fn what_only_python_reads_is_told_apart() {
        assert!(parse("[NaN]").is_err());
        assert_eq!(parse("{"), Ok(None));
        assert_eq!(read("18446744073709551615").dumps(), "18446744073709551615");
    }
}
