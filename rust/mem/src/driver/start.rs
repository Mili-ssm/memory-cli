//! What the `mem-*` commands read alike before a run: `--budget` and the `claude` binary.

use mem_core::config::Env;
use mem_core::platform::executables;
use mem_core::py;

/// What a run says when [`claude_of`] finds nothing.
pub(crate) const NO_CLAUDE: &str =
    "no claude binary (--claude, MEM_CLAUDE, CLAUDE_CODE_EXECPATH or PATH)";

/// The `claude` binary of a run: `--claude`, else `MEM_CLAUDE`, else `CLAUDE_CODE_EXECPATH`, else `claude` on an
/// absolute `PATH` entry; an empty variable counts as unset. `None` when there is none, or `--claude` is empty.
pub(crate) fn claude_of(flag: Option<&str>, env: &Env) -> Option<String> {
    let variable = |name: &str| env.get(name).map(str::to_owned);
    flag.map(str::to_owned)
        .or_else(|| variable("MEM_CLAUDE"))
        .or_else(|| variable("CLAUDE_CODE_EXECPATH"))
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
        .filter(|claude| !claude.is_empty())
}

/// A budget in USD, a finite number above 0 as `float()` reads it: the value of every `--budget`.
pub(crate) fn budget(text: &str) -> Result<f64, String> {
    py::float(text)
        .filter(|number| number.is_finite() && *number > 0.0)
        .ok_or_else(|| format!("{text:?} is not a finite number above 0"))
}

/// `--budget` as the clap commands take it; a value that starts with `-` is refused by name too.
pub(crate) fn budget_arg() -> clap::Arg {
    clap::Arg::new("budget")
        .long("budget")
        .value_parser(budget)
        .allow_hyphen_values(true)
}

/// A budget read from a plugin setting in the environment: a bad value is `default`, because a hook has nobody to
/// show a refusal to.
pub(crate) fn setting_budget(text: Option<&str>, default: f64) -> f64 {
    text.and_then(|text| budget(text).ok()).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::{budget, claude_of, setting_budget};
    use mem_core::config::Env;

    #[test]
    fn a_budget_is_a_finite_number_above_zero() {
        for text in ["0", "-1", "nan", "inf", "", "abc"] {
            assert!(budget(text).is_err(), "{text:?}");
            assert!((setting_budget(Some(text), 0.5) - 0.5).abs() < f64::EPSILON);
        }
        assert_eq!(budget(" 0.6 "), Ok(0.6));
        assert_eq!(budget("1e3"), Ok(1000.0));
        assert!((setting_budget(None, 0.5) - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn the_claude_binary_is_the_first_one_that_is_set() {
        let env = Env::from_pairs([("MEM_CLAUDE", "/m"), ("CLAUDE_CODE_EXECPATH", "/c")]);
        assert_eq!(claude_of(Some("/f"), &env).as_deref(), Some("/f"));
        assert_eq!(claude_of(None, &env).as_deref(), Some("/m"));
        let env = Env::from_pairs([("MEM_CLAUDE", ""), ("CLAUDE_CODE_EXECPATH", "/c")]);
        assert_eq!(claude_of(None, &env).as_deref(), Some("/c"));
        let env = Env::from_pairs([("CLAUDE_CODE_EXECPATH", ""), ("PATH", "")]);
        assert_eq!(claude_of(None, &env), None);
        assert_eq!(claude_of(Some(""), &env), None);
    }
}
