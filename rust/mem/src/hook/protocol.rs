//! `MEM_REQUIRE_PROTOCOL` as `core/protocol.py::require` judges it, for the one question the binary asks before it
//! runs a hook: would Python accept the value? Python reads it with `int()` and serves the revisions in `SERVED`; for
//! any other value it prints its refusal (exit 78), so the call goes to it unchanged.

use mem_core::config::Env;
use mem_core::py;

const VARIABLE: &str = "MEM_REQUIRE_PROTOCOL";
/// `PROTOCOLS` of `core/protocol.py`.
const SERVED: [u32; 2] = [1, 2];

/// The value `int(text)` gives, for the forms this port reads: surrounding whitespace, a `+`, ASCII digits with single
/// underscores between them, leading zeros. `None` for everything else (a `-`, digits of other scripts, a number too
/// long for a `u32`): Python reads those, serves none of them, and refuses.
fn python_int(text: &str) -> Option<u32> {
    let text = py::strip(text);
    let digits = match text.as_bytes().first()? {
        b'+' => &text[1..],
        _ => text, // a `-` falls out below: no negative number is a revision, so Python judges it
    };
    let bytes = digits.as_bytes();
    let well_formed = bytes.first().is_some_and(u8::is_ascii_digit)
        && bytes.last().is_some_and(u8::is_ascii_digit)
        && bytes.iter().all(|b| b.is_ascii_digit() || *b == b'_')
        && !digits.contains("__");
    if !well_formed {
        return None;
    }
    digits.replace('_', "").parse().ok()
}

/// Whether the environment lets the binary run a hook: the variable is unset or empty (Python then checks nothing), or
/// it names a revision Python serves.
pub(crate) fn accepted(env: &Env) -> bool {
    match env.get_exact(VARIABLE) {
        None | Some("") => true,
        Some(raw) => python_int(raw).is_some_and(|revision| SERVED.contains(&revision)),
    }
}

#[cfg(test)]
mod tests {
    use super::{accepted, python_int};
    use mem_core::config::Env;

    fn with(value: &str) -> Env {
        Env::from_pairs([("MEM_REQUIRE_PROTOCOL", value)])
    }

    #[test]
    fn the_forms_int_reads() {
        for (text, value) in [
            ("2", 2),
            (" 2", 2),
            ("2 \t\n", 2),
            ("+2", 2),
            ("02", 2),
            ("0_2", 2),
            ("1_0", 10),
            ("00", 0),
            ("\u{a0}2", 2),
        ] {
            assert_eq!(python_int(text), Some(value), "{text:?}");
        }
        for text in [
            "",
            " ",
            "x",
            "2x",
            "_2",
            "2_",
            "2__0",
            "+ 2",
            "- 2",
            "--2",
            "+-2",
            "2 2",
            "-2",
            "0x2",
            "2.0",
            "\u{662}",
            "99999999999999999999",
        ] {
            assert_eq!(python_int(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_the_revisions_python_serves_run_natively() {
        assert!(accepted(&Env::default()));
        for value in ["", "1", "2", " 2", "+2", "02", "0_2"] {
            assert!(accepted(&with(value)), "{value:?}");
        }
        for value in ["0", "3", "x", " ", "-1", "2_", "22", "1.0"] {
            assert!(!accepted(&with(value)), "{value:?}");
        }
    }
}
