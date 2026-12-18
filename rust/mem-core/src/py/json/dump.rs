//! `json.dumps` of a [`PyValue`] in the layouts the stores and jobs write, byte for byte: [`Layout`] names the
//! `indent`, `sort_keys` and `separators` arguments, [`Mode`] `ensure_ascii`. Floats are `float.__repr__` (`NaN`,
//! `Infinity` and `-Infinity` for the three values with no JSON form), integers in full, `{}` and `[]` for an empty
//! container.

use super::value::PyValue;
use crate::py::json::{Mode, surrogate_of, write_code_points, write_string};
use crate::py::repr::repr_float;

/// The layout arguments of `json.dumps` (the default is `json.dumps(value)`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Layout {
    /// `indent=n`; none writes one line.
    pub indent: Option<usize>,
    /// `sort_keys=True`.
    pub sort_keys: bool,
    /// `separators=(",", ":")`; only for one line.
    pub compact: bool,
}

impl Layout {
    /// `indent=n`.
    #[must_use]
    pub const fn indented(width: usize) -> Self {
        Self {
            indent: Some(width),
            sort_keys: false,
            compact: false,
        }
    }

    /// `sort_keys=True`.
    #[must_use]
    pub const fn sorted(self) -> Self {
        Self {
            sort_keys: true,
            ..self
        }
    }

    /// `separators=(",", ":")`.
    #[must_use]
    pub const fn compact(self) -> Self {
        Self {
            compact: true,
            ..self
        }
    }
}

/// `json.dumps(value, indent=2, ensure_ascii=False)`, without the closing newline Python's callers add.
#[must_use]
pub fn dumps_indented(value: &PyValue) -> String {
    dumps_with(value, Mode::Utf8, Layout::indented(2))
}

/// `json.dumps(value, ...)` as `mode` and `layout` say.
#[must_use]
pub fn dumps_with(value: &PyValue, mode: Mode, layout: Layout) -> String {
    let mut out = String::new();
    write_value(&mut out, value, mode, layout, 0);
    out
}

/// Where the next element of a container starts: after `,` or `, ` on one line, on its own line when indented.
fn element(out: &mut String, first: bool, layout: Layout, level: usize) {
    match layout.indent {
        Some(width) => {
            out.push_str(if first { "\n" } else { ",\n" });
            out.extend(std::iter::repeat_n(' ', width * (level + 1)));
        }
        None if first => {}
        None => out.push_str(if layout.compact { "," } else { ", " }),
    }
}

fn close(out: &mut String, layout: Layout, level: usize, mark: char) {
    if let Some(width) = layout.indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', width * level));
    }
    out.push(mark);
}

/// The code points of a key as Python holds them: a stand-in character is its lone surrogate.
fn code_points(key: &str) -> impl Iterator<Item = u32> + '_ {
    key.chars()
        .map(|c| surrogate_of(c).unwrap_or_else(|| u32::from(c)))
}

fn write_value(out: &mut String, value: &PyValue, mode: Mode, layout: Layout, level: usize) {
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
        PyValue::Str(text) => write_string(out, text, mode),
        // Python's own `ensure_ascii` text; a UTF-8 file cannot hold one (the write raises), so no caller dumps it so
        PyValue::LoneStr(points) => write_code_points(out, points),
        PyValue::List(items) if items.is_empty() => out.push_str("[]"),
        PyValue::List(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                element(out, at == 0, layout, level);
                write_value(out, item, mode, layout, level + 1);
            }
            close(out, layout, level, ']');
        }
        PyValue::Dict(pairs) => write_pairs(out, pairs, mode, layout, level),
    }
}

/// A dict held as its pairs, as [`write_value`] writes it.
pub(super) fn write_pairs(
    out: &mut String,
    pairs: &[(String, PyValue)],
    mode: Mode,
    layout: Layout,
    level: usize,
) {
    if pairs.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push('{');
    let mut pair = |at: usize, (key, item): &(String, PyValue)| {
        element(out, at == 0, layout, level);
        write_string(out, key, mode);
        out.push_str(if layout.compact { ":" } else { ": " });
        write_value(out, item, mode, layout, level + 1);
    };
    if layout.sort_keys {
        let mut sorted: Vec<&(String, PyValue)> = pairs.iter().collect();
        sorted.sort_by(|a, b| code_points(&a.0).cmp(code_points(&b.0)));
        sorted
            .into_iter()
            .enumerate()
            .for_each(|(at, p)| pair(at, p));
    } else {
        pairs.iter().enumerate().for_each(|(at, p)| pair(at, p));
    }
    close(out, layout, level, '}');
}

#[cfg(test)]
mod tests {
    use super::{Layout, PyValue, dumps_indented, dumps_with};
    use crate::py::json::Mode;

    /// `json.dumps({"\uffff": 1, "\udc80": 2, "a": 3}, indent=1, sort_keys=True)` by Python 3.15: `"\udc80"` is held as
    /// the stand-in U+10FF80, which a Rust string orders after `"\uffff"` and Python before it.
    #[test]
    fn keys_sort_by_the_code_points_python_holds() {
        let value = PyValue::Dict(vec![
            ("\u{ffff}".into(), PyValue::Int(1)),
            ("\u{10ff80}".into(), PyValue::Int(2)),
            ("a".into(), PyValue::Int(3)),
        ]);
        assert_eq!(
            dumps_with(
                &value,
                Mode::AsciiSurrogateEscape,
                Layout::indented(1).sorted()
            ),
            "{\n \"a\": 3,\n \"\\udc80\": 2,\n \"\\uffff\": 1\n}"
        );
    }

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
