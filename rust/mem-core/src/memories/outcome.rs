//! What a command answers: its output and exit code, or why Python must run it, and the refusals every
//! command words the same way.

use super::Unsupported;
use std::borrow::Cow;

/// Why a call is handed to Python, so a metric can tell a behavior that is not ported from one deferred only to copy
/// Python's exact text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The behavior itself is not ported.
    Unported,
    /// The behavior is ported in substance; only Python's exact bytes (a message, a layout) are not reproduced.
    ByteExact,
    /// Not yet judged: the honest default.
    Unclassified,
}

impl Kind {
    /// The word `mem: hand-over (<word>)` prints.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unported => "unported",
            Self::ByteExact => "byte-exact",
            Self::Unclassified => "unclassified",
        }
    }
}

/// A hand-over to Python: its [`Kind`] and, when known, the reason (empty when none was given).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deferral {
    pub kind: Kind,
    pub why: Cow<'static, str>,
}

impl Deferral {
    #[must_use]
    pub fn new(kind: Kind, why: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind,
            why: why.into(),
        }
    }

    /// A hand-over nobody has classified, with its reason.
    #[must_use]
    pub fn unclassified(why: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Kind::Unclassified, why)
    }

    /// A hand-over with neither a kind nor a reason.
    #[must_use]
    pub const fn bare() -> Self {
        Self {
            kind: Kind::Unclassified,
            why: Cow::Borrowed(""),
        }
    }
}

/// What a write command printed, or why Python must run it.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was written: Python answers.
    Defer(Deferral),
    Done {
        stdout: String,
        stderr: String,
        code: i32,
    },
}

impl Outcome {
    /// The unclassified hand-over for `why`.
    #[must_use]
    pub fn deferred(why: &str) -> Self {
        Self::Defer(Deferral::unclassified(why.to_owned()))
    }

    /// The hand-over for a behavior this port lacks.
    #[must_use]
    pub fn unported(why: &'static str) -> Self {
        Self::Defer(Deferral::new(Kind::Unported, why))
    }

    /// The hand-over made only to reproduce Python's exact bytes.
    #[must_use]
    pub fn byte_exact(why: &'static str) -> Self {
        Self::Defer(Deferral::new(Kind::ByteExact, why))
    }
}

/// # Errors
/// Always: the [`Outcome::Defer`] that hands the call to Python (unclassified).
pub fn defer<T>(why: &str) -> Result<T, Outcome> {
    Err(Outcome::deferred(why))
}

/// # Errors
/// Always: a hand-over because the behavior is not ported.
pub fn defer_unported<T>(why: &'static str) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::Unported, why)))
}

/// # Errors
/// Always: a hand-over for a location or link shape the resolver names (`shape` is its reason).
pub fn defer_shape<T>(shape: Unsupported) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::Unported, shape.0)))
}

/// # Errors
/// Always: a hand-over made only to reproduce Python's exact bytes.
pub fn defer_byte_exact<T>(why: &'static str) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::ByteExact, why)))
}

#[must_use]
pub fn done(stdout: String, stderr: String, code: i32) -> Outcome {
    Outcome::Done {
        stdout,
        stderr,
        code,
    }
}

/// The refusal for a location that cannot be resolved.
pub(super) fn cannot_resolve(why: &Unsupported) -> Outcome {
    refuse(&format!(
        "cannot resolve the project: {}; nothing was written.",
        why.0
    ))
}

/// The answer of a command that refuses before it writes: `mem: <message>` on stderr, exit 2.
pub(super) fn refuse(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// The answer of a command whose project is linked to a folder the store lacks (`LinkUnreachableError`, printed by
/// `common.refusal_code`): the reason on stderr, exit 1, nothing written.
pub(super) fn refuse_unreachable(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}
