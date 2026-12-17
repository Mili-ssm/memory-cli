//! The revisions `core/protocol.py` serves (`PROTOCOLS`, `HOOK_EVENTS`; `mem protocol` prints them) and the check
//! every entry point of Python runs first, `protocol.require` ([`preflight`]): a clock pin that is not a day (exit 2,
//! `core/today.py`), then a `MEM_REQUIRE_PROTOCOL` that `int()` does not read as a served revision (exit 78).
//! A spelling Python might read that this port cannot judge exactly is [`Preflight::Defer`]: Python answers.

use mem_core::config::{Env, is_day};
use mem_core::platform::text_mode;
use mem_core::py::repr;

const VARIABLE: &str = "MEM_REQUIRE_PROTOCOL";
/// `EXIT_UNSUPPORTED` of `core/protocol.py` (`EX_CONFIG`).
const EXIT_UNSUPPORTED: i32 = 78;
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

/// What `int(text)` makes of `MEM_REQUIRE_PROTOCOL`, as far as the refusal needs it.
#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    /// A served revision.
    Served,
    /// An integer below the first revision (zero or negative): the refusal tells the plugin to update.
    Below,
    /// Any other integer.
    Other,
    /// `int()` raises `ValueError`: the refusal is the one of a number above the revisions.
    NotAnInteger,
    /// Digits of other scripts (`int('٢')` is 2) or more digits than `int()` converts: only Python judges it.
    Unsure,
}

/// `int()`'s digit limit for a decimal string (`sys.int_info.default_max_str_digits` is 4300); a longer text is Python's.
const MAX_DIGITS: usize = 4000;

/// Python's `int(text)` for the forms this port reads: surrounding Unicode whitespace (not `str.strip()`'s `\x1c`-`\x1f`,
/// which `int()` rejects), a sign, ASCII digits with single underscores between them, leading zeros.
fn wanted(text: &str) -> Wanted {
    let text = text.trim_matches(char::is_whitespace);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let invalid_ascii = digits
        .bytes()
        .any(|b| b.is_ascii() && !b.is_ascii_digit() && b != b'_');
    let bytes = digits.as_bytes();
    let shaped = bytes.first().is_some_and(u8::is_ascii_digit)
        && bytes.last().is_some_and(u8::is_ascii_digit)
        && !digits.contains("__");
    if invalid_ascii || (digits.is_ascii() && !shaped) {
        return Wanted::NotAnInteger;
    }
    if !digits.is_ascii() || digits.len() > MAX_DIGITS {
        return Wanted::Unsure;
    }
    let number = digits.replace('_', "");
    match number.trim_start_matches('0') {
        "" => Wanted::Below,
        _ if negative => Wanted::Below,
        "1" | "2" => Wanted::Served,
        _ => Wanted::Other,
    }
}

/// `MEM_REQUIRE_PROTOCOL` and a pin of the clock are read by `protocol.require` as Python's text: a value that is not
/// UTF-8 is Python's to judge.
const GUARDED: [&str; 3] = ["MEM_TEST_CLOCK", "MEM_TODAY", "MEM_REQUIRE_PROTOCOL"];

/// A refusal Python prints on stderr before it runs anything.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: i32,
    pub text: String,
}

impl Refusal {
    /// Prints the line as `print(..., file=sys.stderr)` does and returns the exit status.
    #[must_use]
    pub fn print(&self) -> i32 {
        text_mode::write_stderr(&self.text);
        self.code
    }
}

/// What `protocol.require` decides for an environment.
#[derive(Debug, PartialEq, Eq)]
pub enum Preflight {
    /// Nothing is refused: the command runs.
    Go,
    Refused(Refusal),
    /// Python must answer the call (a spelling the port cannot judge exactly), for the reason given: always
    /// `Unported`, because which spellings Python accepts is validation this port does not do.
    Defer(&'static str),
}

/// `core/today.py::pin_from_env`, then `core/protocol.py::require`, in that order: what Python does before it
/// reads the command line.
#[must_use]
pub fn preflight(env: &Env) -> Preflight {
    if GUARDED.iter().any(|name| env.is_unreadable(name)) {
        return Preflight::Defer("an environment variable that is not text");
    }
    if env.get_exact("MEM_TEST_CLOCK") == Some("1")
        && let Some(day) = env.get("MEM_TODAY")
        && !is_day(day)
    {
        return if iso_spelling_python_may_read(day) {
            Preflight::Defer("a MEM_TODAY spelling only Python's date parser judges")
        } else {
            let shown = repr(day);
            Preflight::Refused(Refusal {
                code: 2,
                text: format!("memory: MEM_TODAY must be YYYY-MM-DD, got {shown}\n"),
            })
        };
    }
    let raw = match env.get_exact(VARIABLE) {
        None | Some("") => return Preflight::Go,
        Some(raw) => raw,
    };
    let fix = match wanted(raw) {
        Wanted::Served => return Preflight::Go,
        Wanted::Unsure => {
            return Preflight::Defer("a MEM_REQUIRE_PROTOCOL spelling only Python's int() judges");
        }
        Wanted::Below => "update the plugin or install an older memory-cli",
        Wanted::Other | Wanted::NotAnInteger => "run: uv tool install --upgrade memory-cli",
    };
    let listed = SERVED.map(|n| n.to_string()).join(", ");
    Preflight::Refused(Refusal {
        code: EXIT_UNSUPPORTED,
        text: format!(
            "memory: this mem (memory-cli {}) supports protocol {listed}, the plugin needs {raw}; {fix}\n",
            mem_core::version()
        ),
    })
}

/// Whether `date.fromisoformat` might read `text` although it is not `YYYY-MM-DD` (Python 3.11 added `YYYYMMDD` and
/// the week forms `YYYY-Www-D`, `YYYYWwwD`): a text of digits, `-` and `W` that is not of the shape `YYYY-MM-DD`, which
/// Python refuses when `is_day` does.
fn iso_spelling_python_may_read(text: &str) -> bool {
    let shaped = text.split('-').map(str::len).eq([4, 2, 2]);
    !shaped
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'W')
}

#[cfg(test)]
mod tests {
    use super::{Preflight, Refusal, Wanted, preflight, wanted};
    use mem_core::config::Env;

    fn check(pairs: &[(&str, &str)]) -> Preflight {
        preflight(&Env::from_pairs(pairs.iter().copied()))
    }

    fn refused(code: i32, text: &str) -> Preflight {
        Preflight::Refused(Refusal {
            code,
            text: text.to_owned(),
        })
    }

    fn protocol(value: &str) -> Preflight {
        check(&[("MEM_REQUIRE_PROTOCOL", value)])
    }

    #[test]
    fn the_forms_int_reads() {
        for (text, kind) in [
            ("2", Wanted::Served),
            (" 2", Wanted::Served),
            ("2 \t\n", Wanted::Served),
            ("+2", Wanted::Served),
            ("02", Wanted::Served),
            ("0_2", Wanted::Served),
            ("1_0", Wanted::Other),
            ("00", Wanted::Below),
            ("-0", Wanted::Below),
            ("-2", Wanted::Below),
            ("\u{a0}2", Wanted::Served),
            ("3", Wanted::Other),
            ("99999999999999999999", Wanted::Other),
        ] {
            assert_eq!(wanted(text), kind, "{text:?}");
        }
        for text in [
            "", " ", "x", "2x", "_2", "2_", "2__0", "+ 2", "- 2", "--2", "+-2", "2 2", "0x2",
            "2.0", "\u{1c}2", "2\u{1f}", "+", "-", "+_2",
        ] {
            assert_eq!(wanted(text), Wanted::NotAnInteger, "{text:?}");
        }
        for text in ["\u{662}", "2\u{a0}2", &"1".repeat(4001)] {
            assert_eq!(wanted(text), Wanted::Unsure, "{text:?}");
        }
    }

    #[test]
    fn a_served_revision_or_none_runs() {
        assert_eq!(check(&[]), Preflight::Go);
        for value in ["", "1", "2", " 2", "+2", "02", "0_2", "2 \t", "\u{a0}2"] {
            assert_eq!(protocol(value), Preflight::Go, "{value:?}");
        }
    }

    #[test]
    fn a_refused_revision_is_told_as_python_tells_it() {
        let line = |needs: &str, fix: &str| {
            format!(
                "memory: this mem (memory-cli {}) supports protocol 1, 2, the plugin needs {needs}; {fix}\n",
                mem_core::version()
            )
        };
        let older = "update the plugin or install an older memory-cli";
        let newer = "run: uv tool install --upgrade memory-cli";
        for (value, fix) in [
            ("0", older),
            ("-1", older),
            (" -0 ", older),
            ("3", newer),
            ("x", newer),
            (" ", newer),
            ("2_", newer),
            ("1.0", newer),
            ("22", newer),
            ("00", older),
            ("0x2", newer),
            ("_2", newer),
            ("+ 2", newer),
            ("2 2", newer),
            ("99999999999999999999", newer),
        ] {
            assert_eq!(protocol(value), refused(78, &line(value, fix)), "{value:?}");
        }
        assert!(matches!(protocol("\u{662}"), Preflight::Defer(_)));
    }

    #[test]
    fn a_pin_that_is_not_a_day_is_refused_before_the_protocol() {
        let pin = |day: &str| check(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", day)]);
        assert_eq!(
            pin("tomorrow"),
            refused(2, "memory: MEM_TODAY must be YYYY-MM-DD, got 'tomorrow'\n")
        );
        assert_eq!(
            pin("it's"),
            refused(2, "memory: MEM_TODAY must be YYYY-MM-DD, got \"it's\"\n")
        );
        assert_eq!(
            pin("2026-02-30"),
            refused(
                2,
                "memory: MEM_TODAY must be YYYY-MM-DD, got '2026-02-30'\n"
            )
        );
        assert_eq!(pin("2026-12-07"), Preflight::Go);
        assert_eq!(pin(""), Preflight::Go);
        // `date.fromisoformat` reads these (Python 3.11): only Python judges them
        for day in ["20261207", "2026-W50-1", "2026W501"] {
            assert!(matches!(pin(day), Preflight::Defer(_)), "{day}");
        }
        // gated by `MEM_TEST_CLOCK=1`
        assert_eq!(check(&[("MEM_TODAY", "tomorrow")]), Preflight::Go);
        assert_eq!(
            check(&[
                ("MEM_TEST_CLOCK", "1"),
                ("MEM_TODAY", "tomorrow"),
                ("MEM_REQUIRE_PROTOCOL", "9"),
            ]),
            pin("tomorrow")
        );
    }

    /// Every `MEM_TODAY` that is not a day, with Python's `repr` of it.
    const BAD_PINS: [(&str, &str); 12] = [
        ("tomorrow", "'tomorrow'"),
        ("2026-13-01", "'2026-13-01'"),
        ("2026-02-30", "'2026-02-30'"),
        ("it's", "\"it's\""),
        ("say \"hi\"", "'say \"hi\"'"),
        ("it's \"both\"", "'it\\'s \"both\"'"),
        ("caf\u{e9}-\u{fc}\u{f1}", "'caf\u{e9}-\u{fc}\u{f1}'"),
        ("\u{200b}\x07tab\there", "'\\u200b\\x07tab\\there'"),
        (" 2026-12-07", "' 2026-12-07'"),
        ("2026-12-07 ", "'2026-12-07 '"),
        ("0000-01-01", "'0000-01-01'"),
        ("2026/12/07", "'2026/12/07'"),
    ];

    fn pinned(day: &str, protocol: Option<&str>) -> Preflight {
        let mut pairs = vec![("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", day)];
        pairs.extend(protocol.map(|value| ("MEM_REQUIRE_PROTOCOL", value)));
        check(&pairs)
    }

    fn pin_refusal(shown: &str) -> Preflight {
        refused(
            2,
            &format!("memory: MEM_TODAY must be YYYY-MM-DD, got {shown}\n"),
        )
    }

    #[test]
    fn every_pin_that_is_not_a_day_is_refused_with_its_python_repr() {
        for (day, shown) in BAD_PINS {
            assert_eq!(pinned(day, None), pin_refusal(shown), "{day:?}");
        }
    }

    #[test]
    fn a_bad_pin_wins_over_every_refused_protocol() {
        let refused_protocols = [
            "0",
            "-1",
            " -0 ",
            "00",
            "3",
            "22",
            "x",
            " ",
            "2_",
            "1.0",
            "0x2",
            "_2",
            "99999999999999999999",
            "+ 2",
            "2 2",
        ];
        for (day, shown) in BAD_PINS {
            for value in refused_protocols {
                assert_eq!(
                    pinned(day, Some(value)),
                    pin_refusal(shown),
                    "{day:?} {value:?}"
                );
            }
        }
    }

    #[test]
    fn a_valid_pin_and_an_empty_protocol_run() {
        let env = [
            ("MEM_TEST_CLOCK", "1"),
            ("MEM_TODAY", "2026-12-07"),
            ("MEM_REQUIRE_PROTOCOL", ""),
        ];
        assert_eq!(check(&env), Preflight::Go);
    }

    #[cfg(unix)]
    #[test]
    fn a_guarded_value_that_is_not_text_is_left_to_python() {
        use std::os::unix::ffi::OsStringExt;
        for name in ["MEM_TEST_CLOCK", "MEM_TODAY", "MEM_REQUIRE_PROTOCOL"] {
            let env = Env::from_vars(
                false,
                [(name.into(), std::ffi::OsString::from_vec(vec![0xff]))],
            );
            assert!(matches!(preflight(&env), Preflight::Defer(_)), "{name}");
        }
    }
}
