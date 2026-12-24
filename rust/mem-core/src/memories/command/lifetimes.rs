//! The lifetimes in force for a write (`memories/lifetimes.py::load`, `commands/common.py::lifetimes_for`): the
//! built-in table, overridden per key by the store, the user and the project settings.
//!
//! Python prints a line on stderr for every problem it finds (`mem: <problem>`, once each) and goes on with what is
//! valid; this port reads the same files, words the problems the same way and hands them to the command, which
//! prints them before its own stderr from the point where Python loads the lifetimes ([`Lifetimes::announced`]).
//! A problem only Python can word (a YAML error this port cannot name, a lone carriage return) answers `None`, so
//! that the command goes to Python before it has written anything.

use super::refuse;
use super::{Outcome, done, plus_days};
use crate::config::Env;
use crate::memories::Scope;
use crate::memories::lifetimes::{layers, merged, problems};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

/// The days of each key; `None` is for ever.
pub(in crate::memories) struct Lifetimes {
    days: HashMap<&'static str, Option<i64>>,
    problems: Vec<String>,
}

impl Lifetimes {
    /// Whether Python prints nothing about these settings.
    pub(in crate::memories) fn is_clean(&self) -> bool {
        self.problems.is_empty()
    }

    /// The answer with what Python printed when it loaded these settings put before its standard error (a
    /// deferral is Python's to print).
    pub(in crate::memories) fn announced(&self, outcome: Outcome) -> Outcome {
        match outcome {
            Outcome::Done {
                stdout,
                stderr,
                code,
            } if !self.problems.is_empty() => {
                let mut lines = String::new();
                for problem in &self.problems {
                    let _ = writeln!(lines, "mem: {problem}");
                }
                done(stdout, lines + &stderr, code)
            }
            other => other,
        }
    }

    /// `Lifetimes.of(kind)`.
    pub(in crate::memories) fn of(&self, key: &str) -> Option<i64> {
        self.days.get(key).copied().flatten()
    }

    /// `Lifetimes.end(key, today)`: the date `days` after `today` (an ISO date), `None` for ever; the answer is a
    /// deferral past the year 9999, where Python raises.
    pub(in crate::memories) fn end(
        &self,
        key: &str,
        today: &str,
    ) -> Result<Option<String>, Outcome> {
        let Some(days) = self.of(key) else {
            return Ok(None);
        };
        match plus_days(today, days) {
            Some(end) => Ok(Some(end)),
            None => Err(refuse("the end date would be past the year 9999")),
        }
    }
}

/// The effective lifetimes of a memory of `scope` with the problems Python prints about them, or `None` when a
/// problem is one only Python can word.
/// `folder` is the memory folder of the current project (read only for a project memory).
#[expect(clippy::unnecessary_wraps, reason = "`merge` reads the option")]
pub(in crate::memories) fn load_for(
    env: &Env,
    store: Option<&Path>,
    folder: Option<&Path>,
    scope: Scope,
) -> Option<Lifetimes> {
    let layers: Vec<_> = layers(env, store, folder, scope).collect();
    let rows = merged(&layers);
    let mut problems = problems(&layers, &rows);
    problems.extend(
        layers
            .iter()
            .filter(|layer| layer.unworded)
            .map(|layer| format!("{}: these settings cannot be read", layer.name)),
    );
    Some(Lifetimes {
        days: rows.iter().map(|row| (row.key, row.days)).collect(),
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::{Outcome, done, load_for};
    use crate::config::Env;
    use crate::memories::Scope;

    #[test]
    fn layers_override_the_table_and_a_forget_below_lapsed_is_a_problem() {
        let folder = tempfile::tempdir().expect("tempdir");
        let store = tempfile::tempdir().expect("tempdir");
        let env = Env::from_pairs([("XDG_CONFIG_HOME", folder.path().to_str().expect("utf-8"))]);
        let base = load_for(&env, None, None, Scope::Global).expect("built-in");
        assert_eq!((base.of("finding"), base.of("lesson")), (Some(90), None));
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\n  finding: 10\n",
        )
        .expect("written");
        let set = load_for(&env, Some(store.path()), None, Scope::Global).expect("valid");
        assert_eq!(set.of("finding"), Some(10));
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\n  forget_after: 5\n",
        )
        .expect("written");
        let lapsed = load_for(&env, Some(store.path()), None, Scope::Global).expect("worded");
        assert!(!lapsed.is_clean());
        let announced = lapsed.announced(done(String::new(), "mem: x\n".to_owned(), 2));
        let Outcome::Done { stderr, .. } = announced else {
            panic!("a deferral")
        };
        assert!(
            stderr.starts_with("mem: ") && stderr.ends_with("\nmem: x\n"),
            "{stderr}"
        );
        assert!(
            stderr.contains("forget_after (5) is below lapsed (60)"),
            "{stderr}"
        );
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\n  bogus: 1\n",
        )
        .expect("written");
        assert!(
            !load_for(&env, Some(store.path()), None, Scope::Global)
                .expect("worded")
                .is_clean()
        );
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\r  state: 1\r",
        )
        .expect("written");
        assert!(
            load_for(&env, Some(store.path()), None, Scope::Global)
                .is_some_and(|found| found.is_clean())
        );
    }

    #[test]
    fn a_crlf_settings_file_is_read_as_on_lf() {
        let store = tempfile::tempdir().expect("tempdir");
        let config = tempfile::tempdir().expect("tempdir");
        let env = Env::from_pairs([("XDG_CONFIG_HOME", config.path().to_str().expect("utf-8"))]);
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\r\n  finding: 10\r\n",
        )
        .expect("written");
        let set = load_for(&env, Some(store.path()), None, Scope::Global).expect("valid");
        assert_eq!(set.of("finding"), Some(10));
    }
}
