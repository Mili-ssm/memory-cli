//! The answer of every loader that cannot reproduce what Python does: the caller defers the command to Python.

use std::borrow::Cow;

/// An input or a case this port leaves to Python, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub Cow<'static, str>);

impl Unsupported {
    /// From a fixed reason or an owned one.
    pub fn new(reason: impl Into<Cow<'static, str>>) -> Self {
        Self(reason.into())
    }

    /// From a fixed reason, usable in a `const`.
    #[must_use]
    pub const fn fixed(reason: &'static str) -> Self {
        Self(Cow::Borrowed(reason))
    }
}
