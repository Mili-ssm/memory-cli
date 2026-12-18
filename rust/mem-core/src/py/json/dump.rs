//! `json.dumps(value, indent=2, ensure_ascii=False)` of a [`PyValue`], byte for byte: two spaces a level, `,` at the
//! end of a line and `": "` after a key, `{}` and `[]` for an empty container, floats as `float.__repr__` words them
//! (`NaN`, `Infinity` and `-Infinity` for the three values with no JSON form), integers in full.

use super::value::PyValue;
use crate::py::json::{Mode, write_code_points, write_string};
use crate::py::repr::repr_float;

/// `json.dumps(value, indent=2, ensure_ascii=False)`, without the closing newline Python's callers add.
#[must_use]
pub fn dumps_indented(value: &PyValue) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0);
    out
}

fn indent(out: &mut String, level: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n("  ", level));
}

fn write_value(out: &mut String, value: &PyValue, level: usize) {
    match value {
        PyValue::Null => out.push_str("null"),
        PyValue::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
        PyValue::Int(n) => out.push_str(&n.to_string()),
        PyValue::Big(digits) => out.push_str(digits),
        PyValue::Float(f) if f.is_nan() => out.push_str("NaN"),
        PyValue::Float(f) if f.is_infinite() => {
            out.push_str(if *f < 0.0 { "-Infinity" } else { "Infinity" });
        }
        PyValue::Float(f) => out.push_str(&repr_float(*f)),
        PyValue::Str(text) => write_string(out, text, Mode::Utf8),
        // only the settle state holds one, and it is never written through here
        PyValue::LoneStr(points) => write_code_points(out, points),
        PyValue::List(items) if items.is_empty() => out.push_str("[]"),
        PyValue::List(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                indent(out, level + 1);
                write_value(out, item, level + 1);
            }
            indent(out, level);
            out.push(']');
        }
        PyValue::Dict(pairs) if pairs.is_empty() => out.push_str("{}"),
        PyValue::Dict(pairs) => {
            out.push('{');
            for (at, (key, item)) in pairs.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                indent(out, level + 1);
                write_string(out, key, Mode::Utf8);
                out.push_str(": ");
                write_value(out, item, level + 1);
            }
            indent(out, level);
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PyValue, dumps_indented};

    #[test]
    fn containers_and_the_three_non_json_floats_dump_as_python_does() {
        let value = PyValue::Dict(vec![
            ("a".into(), PyValue::List(vec![])),
            ("b".into(), PyValue::Dict(vec![])),
            (
                "c".into(),
                PyValue::List(vec![
                    PyValue::Float(f64::NAN),
                    PyValue::Float(f64::NEG_INFINITY),
                    PyValue::Float(-0.0),
                    PyValue::Int(i128::MAX),
                    PyValue::List(vec![PyValue::Null]),
                ]),
            ),
        ]);
        assert_eq!(
            dumps_indented(&value),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    NaN,\n    -Infinity,\n    -0.0,\n    170141183460469231731687303715884105727,\n    [\n      null\n    ]\n  ]\n}"
        );
    }
}
