//! The model sessions of the pass, the pure part: what one is asked to run (`session_spec`, `session_cmd`) and what a
//! run has spent.

use crate::headless::{Session, permission_path};
use crate::runner::{Env, Runner, over_cap};
use std::path::Path;

/// `CODEX_IO_ADDENDUM`: appended to the brief of a Codex session.
pub const CODEX_IO_ADDENDUM: &str = "Codex: read the input file and write the output file named above in the current folder with your shell; run no other command, and use no tool beyond that. Then end with the one-word final message `done`.";

/// The model name and the maximum budget in USD of one session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionLimits<'a> {
    pub model: &'a str,
    pub max_budget: f64,
}

/// `session_spec`: only Read and Write exist and the rules allow them inside `work` only; no Bash, no web, hooks
/// disabled by `settings`.
#[must_use]
pub fn session_spec(
    claude: &str,
    work: &Path,
    brief: &str,
    settings: &Path,
    limits: SessionLimits<'_>,
) -> Session {
    let root = permission_path(work);
    Session {
        claude: claude.to_owned(),
        prompt: brief.to_owned(),
        model: limits.model.to_owned(),
        settings: settings.to_owned(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: Some(["Read", "Write"].map(str::to_owned).to_vec()),
        allowed: ["Read", "Write", "Edit"]
            .map(|tool| format!("{tool}({root}/**)"))
            .to_vec(),
        disallowed: ["Bash", "WebSearch", "WebFetch"]
            .map(str::to_owned)
            .to_vec(),
        max_budget: Some(limits.max_budget),
        agent: None,
    }
}

/// The one ledger of a run: its runner, the tokens of its Codex sessions, the money of its Claude ones, and whether
/// a session's spend is unknown, which stops the run.
#[derive(Debug, Clone)]
pub struct Spend {
    pub runner: Runner,
    pub tokens: i64,
    pub cost: f64,
    pub unknown: bool,
}

impl Spend {
    #[must_use]
    pub fn new(runner: Runner) -> Self {
        Self {
            runner,
            tokens: 0,
            cost: 0.0,
            unknown: false,
        }
    }

    /// A Claude session ended: a cost it did not report is unknown.
    pub fn claude(&mut self, cost: f64, cost_known: bool) {
        self.cost += cost;
        self.unknown |= !cost_known;
    }

    /// A Codex session ended: one with no result did not report its tokens.
    pub fn codex(&mut self, tokens: i64, has_result: bool) {
        self.tokens = self.tokens.saturating_add(tokens);
        self.unknown |= !has_result;
    }

    /// No further session may start.
    #[must_use]
    pub fn spent_up(&self, env: &Env) -> bool {
        self.unknown || (self.runner == Runner::Codex && over_cap(self.tokens, env))
    }
}

#[cfg(test)]
mod tests {
    use super::{Env, Runner, Spend};

    fn env(cap: &str) -> Env {
        [("MEM_CODEX_TOKENS".to_owned(), cap.to_owned())].into()
    }

    #[test]
    fn codex_stops_at_the_token_cap_and_claude_has_no_token_cap() {
        let mut codex = Spend::new(Runner::Codex);
        codex.codex(99, true);
        assert!(!codex.spent_up(&env("100")));
        codex.codex(1, true);
        assert!(codex.spent_up(&env("100")));
        assert!(!codex.spent_up(&env("junk")), "a bad cap is the default");
        let mut claude = Spend::new(Runner::Claude);
        claude.tokens = 1_000_000;
        claude.claude(0.25, true);
        claude.claude(0.25, true);
        assert!(!claude.spent_up(&env("100")));
        assert!((claude.cost - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_spend_nobody_reported_stops_the_run_for_good() {
        let mut claude = Spend::new(Runner::Claude);
        claude.claude(0.0, false);
        claude.claude(0.1, true);
        assert!(claude.spent_up(&env("")));
        let mut codex = Spend::new(Runner::Codex);
        codex.codex(0, false);
        assert!(codex.spent_up(&env("")));
    }
}
