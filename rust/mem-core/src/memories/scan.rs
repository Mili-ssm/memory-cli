//! The secret and forbidden-term scans that keep a text out of the global scope (`memories/terms.py`: `secret_in`,
//! `parse_term`, `read_terms`, `term_hits`).
//!
//! These are safety checks on text that gets pushed: a scan that says "clean" where Python finds a hit would write a
//! secret or a forbidden term into a shared store. So each function is exact for what it covers and says
//! [`Uncertain`] for what it cannot vouch for; the caller then defers to Python and never reads it as "clean".
//! `tests/parity/test_scan.py` holds the differential proof through the hidden `mem __scan`.

mod fold;
mod list;
mod secret;

pub(crate) use fold::vouched;
pub use fold::{fold, term_hits};
pub use list::{ListError, Term, parse_term, read_terms};
pub use secret::secret_in;

/// The scan cannot say whether Python finds a hit in this input: the caller defers to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uncertain(pub &'static str);

#[cfg(test)]
mod tests;
