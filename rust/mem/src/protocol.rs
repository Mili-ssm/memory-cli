//! The revisions `core/protocol.py` serves (`PROTOCOLS`, `HOOK_EVENTS`; `mem protocol` prints them) and
//! `MEM_REQUIRE_PROTOCOL` as `core/protocol.py::require` judges it, for the one question a binary asks before it
//! runs a command: would Python accept the value? Python reads it with `int()` and serves the revisions in `SERVED`; for
//! any other value it prints its refusal (exit 78), so the call goes to it unchanged.

use mem_core::config::{Env, is_day};

const VARIABLE: &str = "MEM_REQUIRE_PROTOCOL";
/// `PROTOCOLS` of `core/protocol.py`.
pub const SERVED: [u32; 2] = [1, 2];
/// `HOOK_EVENTS` of `core/protocol.py`: the events `mem hook` handles, sorted.
pub const HOOK_EVENTS: [&str; 8] = [
    "offload-policy",
    "post-compact",
    "pre-compact",
    "session-end",
    "session-env",
    "session-index",
    "session-start-sync",
    "subagent-start",
];

/// The value `int(text)` gives, for the forms this port reads: surrounding Unicode whitespace (not `str.strip()`'s
/// `\x1c`-`\x1f`, which `int()` rejects), a `+`, ASCII digits with single underscores between them, leading zeros.
/// `None` for everything else (a `-`, digits of other scripts such as `'٢'`, which `int()` reads as 2, a number too long
/// for a `u32`): the call then defers, and Python judges it.
fn python_int(text: &str) -> Option<u32> {
    let text = text.trim_matches(char::is_whitespace);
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

/// Whether `MEM_TEST_CLOCK=1` pins `MEM_TODAY` to something that is not a day: `core/today.py` refuses it at start
/// (exit 2), where a valid pin, or none, changes nothing for a command that prints no date.
#[must_use]
pub fn bad_clock_pin(env: &Env) -> bool {
    env.get("MEM_TEST_CLOCK") == Some("1") && env.get("MEM_TODAY").is_some_and(|day| !is_day(day))
}

/// Whether the environment lets the binary run a hook: the variable is unset or empty (Python then checks nothing), or
/// it names a revision Python serves.
#[must_use]
pub fn accepted(env: &Env) -> bool {
    match env.get_exact(VARIABLE) {
        None | Some("") => true,
        Some(raw) => python_int(raw).is_some_and(|revision| SERVED.contains(&revision)),
    }
}

#[cfg(test)]
mod tests {
    use super::{accepted, bad_clock_pin, python_int};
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
            "\u{1c}2",
            "2\u{1f}",
            "99999999999999999999",
        ] {
            assert_eq!(python_int(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_a_pin_that_is_not_a_day_is_bad() {
        let bad = |pairs: &[(&str, &str)]| bad_clock_pin(&Env::from_pairs(pairs.iter().copied()));
        assert!(bad(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "tomorrow")]));
        assert!(!bad(&[
            ("MEM_TEST_CLOCK", "1"),
            ("MEM_TODAY", "2026-12-07")
        ]));
        assert!(!bad(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "")]));
        assert!(!bad(&[("MEM_TEST_CLOCK", "1")]));
        assert!(!bad(&[("MEM_TODAY", "tomorrow")]));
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
