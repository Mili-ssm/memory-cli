//! `Run.ask`: one tool-free session over data inlined in its prompt, and the rule for what it spent.

use super::run::Run;
use crate::driver::env::Package;
use crate::driver::session::{EPSILON, MAX_INPUT_BYTES, answer_line, python_bool, session_spec};
use crate::driver::{Step, os};
use mem_core::headless::{self, NO_COST, Parsed, Session};
use mem_core::platform::interrupt;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use std::time::Instant;

/// The briefs of `memory_cli/split/briefs`, embedded for an install with no Python package beside this binary.
const EDITOR_BRIEF: &str = include_str!("../../../../../memory_cli/split/briefs/editor-brief.md");
const CHECKER_BRIEF: &str = include_str!("../../../../../memory_cli/split/briefs/checker-brief.md");

/// Who is asked: the brief's name, the model and its effort.
#[derive(Clone, Copy)]
pub(super) struct Role {
    pub name: &'static str,
    model: &'static str,
    effort: Option<&'static str>,
}

pub(super) const EDITOR: Role = Role {
    name: "editor",
    model: "sonnet",
    effort: None,
};
pub(super) const CHECKER: Role = Role {
    name: "checker",
    model: "haiku",
    effort: Some("high"),
};

fn brief(package: &Package, role: Role) -> Step<String> {
    let embedded = if role.name == EDITOR.name {
        EDITOR_BRIEF
    } else {
        CHECKER_BRIEF
    };
    let text = match package {
        Package::At(folder) => {
            let path = folder
                .join("memory_cli/split/briefs")
                .join(format!("{}-brief.md", role.name));
            std::fs::read_to_string(&path).map_err(os(&path))?
        }
        Package::Absent => embedded.to_owned(),
    };
    Ok(py::universal_newlines(&text))
}

/// No tool exists and every one that could act is refused.
fn spec_of(run: &Run, role: Role, prompt: &str) -> Session {
    let base = session_spec(
        run.claude,
        &run.root,
        prompt,
        &run.settings,
        run.budget - run.result.cost,
    );
    Session {
        model: role.model.to_owned(),
        effort: role.effort.map(str::to_owned),
        tools: Some(Vec::new()),
        allowed: Vec::new(),
        disallowed: ["Read", "Bash", "WebSearch", "WebFetch"]
            .map(str::to_owned)
            .to_vec(),
        ..base
    }
}

impl Run<'_> {
    /// The session's answer, or `None` with a failure recorded.
    pub(super) fn ask(&mut self, role: Role, data: &PyValue) -> Step<Option<String>> {
        let name = role.name;
        let remaining = self.budget - self.result.cost;
        if remaining <= EPSILON {
            self.halted = true;
            self.fail("budget spent")?;
            return Ok(None);
        }
        let serialized = dumps_with(data, Mode::Utf8, Layout::indented(1));
        if serialized.len() > MAX_INPUT_BYTES {
            self.fail(&format!(
                "{name} input refused: {} bytes exceeds {MAX_INPUT_BYTES} bytes",
                serialized.len()
            ))?;
            return Ok(None);
        }
        let prompt = format!(
            "{}\n\n## Input (data)\n\n{serialized}\n",
            brief(self.package, role)?
        );
        let cmd = headless::command(&spec_of(self, role, &prompt));
        let started = Instant::now();
        let log = self.root.join(format!("{name}.jsonl"));
        let done = (self.session)(&cmd, &self.root, &log)?;
        interrupt::check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))?;
        self.result.cost += done.cost;
        self.log(&format!(
            "{name}: has_result={} error={} cost={:.3} wall={:.1}s answer={}",
            python_bool(done.has_result),
            python_bool(done.error),
            done.cost,
            started.elapsed().as_secs_f64(),
            answer_line(&done.answer)?
        ))?;
        if !self.accept_spend(name, &done, remaining)? {
            return Ok(None);
        }
        if !done.has_result || done.error {
            let why = if done.has_result { "failed" } else { NO_COST };
            self.fail(&format!("{name} session {why}"))?;
            return Ok(None);
        }
        Ok(Some(done.answer.as_str().unwrap_or_default().to_owned()))
    }

    /// The integration runner's rule: unknown spend, or spend above what was left, stops the run.
    fn accept_spend(&mut self, name: &str, done: &Parsed, remaining: f64) -> Step<bool> {
        if !done.cost_known {
            self.result.cost_known = false;
            self.halted = true;
            self.fail(&format!("{name} session {NO_COST}"))?;
            return Ok(false);
        }
        if done.cost > remaining + EPSILON {
            self.halted = true;
            self.fail("budget spent")?;
            return Ok(false);
        }
        Ok(true)
    }
}
