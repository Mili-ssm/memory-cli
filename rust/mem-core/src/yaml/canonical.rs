//! The canonical JSON of a loaded value: the test-only exchange format between this loader and PyYAML.
//!
//! Every value is `[tag, payload...]`: `["null"]`, `["bool", true]`, `["int", "<decimal>"]`, `["float", "<16 hex digits
//! of the IEEE-754 bits, NaN as 7ff8000000000000>"]`, `["str", s]`, `["date", "YYYY-MM-DD"]`,
//! `["datetime", "YYYY-MM-DDTHH:MM:SS.ffffff", <offset seconds or null>]`, `["list", [v...]]` and
//! `["map", [[k, v]...]]` with the keys in order. `tests/parity/yaml_canon.py` produces the same from PyYAML.

use super::Value;
use std::fmt::Write;

fn string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                write!(out, "\\u{:04x}", u32::from(c)).expect("a String accepts writes");
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn list(out: &mut String, tag: &str, items: &[Value]) {
    write!(out, "[\"{tag}\",[").expect("a String accepts writes");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_value(out, item);
    }
    out.push_str("]]");
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("[\"null\"]"),
        Value::Bool(b) => write!(out, "[\"bool\",{b}]").expect("a String accepts writes"),
        Value::Int(digits) => {
            write!(out, "[\"int\",\"{digits}\"]").expect("a String accepts writes");
        }
        Value::Float(f) => {
            let bits = if f.is_nan() {
                0x7ff8_0000_0000_0000
            } else {
                f.to_bits()
            };
            write!(out, "[\"float\",\"{bits:016x}\"]").expect("a String accepts writes");
        }
        Value::Str(s) => {
            out.push_str("[\"str\",");
            string(out, s);
            out.push(']');
        }
        Value::Date(d) => write!(out, "[\"date\",\"{d}\"]").expect("a String accepts writes"),
        Value::DateTime { text, offset } => {
            write!(out, "[\"datetime\",\"{text}\",").expect("a String accepts writes");
            match offset {
                Some(seconds) => write!(out, "{seconds}"),
                None => write!(out, "null"),
            }
            .expect("a String accepts writes");
            out.push(']');
        }
        Value::List(items) => list(out, "list", items),
        Value::Map(pairs) => {
            out.push_str("[\"map\",[");
            for (i, (key, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('[');
                write_value(out, key);
                out.push(',');
                write_value(out, val);
                out.push(']');
            }
            out.push_str("]]");
        }
    }
}

/// The canonical JSON text of `value`.
#[must_use]
pub fn to_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

#[cfg(test)]
mod tests {
    use super::to_json;
    use crate::yaml::Value;

    #[test]
    fn tags_every_type_and_keeps_key_order() {
        let value = Value::Map(vec![
            (Value::Str("b\"\n".into()), Value::Float(f64::NAN)),
            (
                Value::Int("1".into()),
                Value::List(vec![Value::Null, Value::Bool(true)]),
            ),
        ]);
        assert_eq!(
            to_json(&value),
            r#"["map",[[["str","b\"\u000a"],["float","7ff8000000000000"]],[["int","1"],["list",[["null"],["bool",true]]]]]]"#
        );
    }
}
