//! What the `mem-*` commands read alike before a run: `--budget`.

use mem_core::py;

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
    use super::{budget, setting_budget};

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
}
