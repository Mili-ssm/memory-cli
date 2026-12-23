//! The revisions `core/protocol.py` serves (`PROTOCOLS`, `HOOK_EVENTS`; `mem protocol` prints them) and the check
//! every entry point of Python runs first, `protocol.require` ([`preflight`]): a clock pin that is not a day (exit 2,
//! `core/today.py`), then a `MEM_REQUIRE_PROTOCOL` that `int()` does not read as a served revision (exit 78).
//! Both are judged by Rust ports of Python's readers (`py::dates::iso_date` for `date.fromisoformat`, `py::int::int`
//! for `int`), so the answer is Python's without a hand-over.

use mem_core::config::Env;
use mem_core::platform::text_mode;
use mem_core::py::dates::iso_date;
use mem_core::py::{self, repr};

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
}

/// Python's `int(text)` read by [`py::int::int`] (surrounding whitespace, a sign, digits of any script, single
/// underscores); like Python it refuses more than 4300 digits (leading zeros counted), which the refusal words like
/// any number above the revisions.
fn wanted(text: &str) -> Wanted {
    match py::int::int(text) {
        None => Wanted::NotAnInteger,
        Some(n) if n <= 0 => Wanted::Below,
        Some(1 | 2) => Wanted::Served,
        Some(_) => Wanted::Other,
    }
}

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
    /// Never returned now; the drivers still match it.
    Defer(&'static str),
}

/// `core/today.py::pin_from_env`, then `core/protocol.py::require`, in that order: what Python does before it
/// reads the command line.
#[must_use]
pub fn preflight(env: &Env) -> Preflight {
    let not_text = |name: &str, code| {
        Preflight::Refused(Refusal {
            code,
            text: format!("memory: the environment variable {name} is not UTF-8 text\n"),
        })
    };
    if env.get_exact("MEM_TEST_CLOCK") == Some("1") && env.is_unreadable("MEM_TODAY") {
        return not_text("MEM_TODAY", 2);
    }
    if env.is_unreadable(VARIABLE) {
        return not_text(VARIABLE, EXIT_UNSUPPORTED);
    }
    if env.get_exact("MEM_TEST_CLOCK") == Some("1")
        && let Some(day) = env.get("MEM_TODAY")
        && iso_date(day).is_err()
    {
        let shown = repr(day);
        return Preflight::Refused(Refusal {
            code: 2,
            text: format!("memory: MEM_TODAY must be YYYY-MM-DD, got {shown}\n"),
        });
    }
    let raw = match env.get_exact(VARIABLE) {
        None | Some("") => return Preflight::Go,
        Some(raw) => raw,
    };
    let fix = match wanted(raw) {
        Wanted::Served => return Preflight::Go,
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
        // digits of another script count, as `int('\u{662}')` is 2; two groups of them split by a space do not
        assert_eq!(wanted("\u{662}"), Wanted::Served);
        assert_eq!(wanted("2\u{a0}2"), Wanted::NotAnInteger);
        assert_eq!(wanted(&"1".repeat(4001)), Wanted::Other);
        // `int()` raises "Exceeds the limit" past 4300 digits, leading zeros included
        assert_eq!(wanted(&("0".repeat(4299) + "2")), Wanted::Served);
        assert_eq!(wanted(&("0".repeat(5000) + "2")), Wanted::NotAnInteger);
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
        assert_eq!(protocol("\u{662}"), Preflight::Go);
        assert_eq!(protocol("\u{ff12}"), Preflight::Go);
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
        // `date.fromisoformat` reads these (Python 3.11): they are days too
        for day in ["20261207", "2026-W50-1", "2026W501"] {
            assert_eq!(pin(day), Preflight::Go, "{day}");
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
    fn a_needed_value_that_is_not_text_is_refused_by_name_and_another_is_ignored() {
        use std::os::unix::ffi::OsStringExt;
        let junk = || std::ffi::OsString::from_vec(vec![0xff]);
        let with = |name: &str, pinned: bool| {
            let pin = pinned.then(|| ("MEM_TEST_CLOCK".into(), "1".into()));
            preflight(&Env::from_vars(
                false,
                pin.into_iter().chain([(name.into(), junk())]),
            ))
        };
        for (name, pinned, code) in [("MEM_TODAY", true, 2), ("MEM_REQUIRE_PROTOCOL", false, 78)] {
            let Preflight::Refused(refusal) = with(name, pinned) else {
                panic!("{name} is not refused");
            };
            assert_eq!(refusal.code, code);
            assert!(refusal.text.contains(name), "{}", refusal.text);
        }
        assert_eq!(with("MEM_TODAY", false), Preflight::Go);
        assert_eq!(with("MEM_TEST_CLOCK", false), Preflight::Go);
    }
}
