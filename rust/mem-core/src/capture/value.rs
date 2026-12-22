//! Reading a decoded JSON value the way the Python decoders do (`dict.get`, `isinstance`, truthiness).

use crate::py::json::value::PyValue;
use std::borrow::Cow;

/// The text of a `str` value; a lone surrogate reads as U+FFFD (one code point, as in Python).
pub(super) fn text(value: &PyValue) -> Option<Cow<'_, str>> {
    match value {
        PyValue::Str(s) => Some(Cow::Borrowed(s)),
        PyValue::LoneStr(points) => Some(Cow::Owned(
            points
                .iter()
                .map(|&p| char::from_u32(p).unwrap_or('\u{fffd}'))
                .collect(),
        )),
        _ => None,
    }
}

/// `isinstance(value, dict)`.
pub(super) fn is_dict(value: &PyValue) -> bool {
    matches!(value, PyValue::Dict(_))
}

/// `value.get(key) == expected` for a text.
pub(super) fn is_text(value: Option<&PyValue>, expected: &str) -> bool {
    value.and_then(text).is_some_and(|t| t == expected)
}

/// `bool(value.get(key))`.
pub(super) fn truthy(value: Option<&PyValue>) -> bool {
    value.is_some_and(PyValue::truthy)
}

/// `value is None` for `dict.get`: an absent key or a JSON null.
pub(super) fn is_none(value: Option<&PyValue>) -> bool {
    matches!(value, None | Some(PyValue::Null))
}

/// The items of a list that are dicts (`_blocks`).
pub(super) fn blocks(content: Option<&PyValue>) -> Vec<&PyValue> {
    match content {
        Some(PyValue::List(items)) => items.iter().filter(|b| is_dict(b)).collect(),
        _ => Vec::new(),
    }
}
