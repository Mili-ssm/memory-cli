//! What the three automatic passes (fill, reword, digest) do alike: the guard before anything is paid, the attempts
//! file, and the writer session, code check and checker session. What a pass asks, checks and does with the answers,
//! and what it counts as a failure, is its own.

use super::ask::{CHECK_MODEL, PROPOSE_MODEL};
use super::ask_file::{AskJob, Asked, ask};
use crate::driver::Stop;
use crate::driver::jobs::{self, RunLock};
use crate::driver::run as kit;
use crate::driver::{Step, os, uninterrupted};
use mem_core::corroborate::{SessionLimits, Spend};
use mem_core::platform::safe_io;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::py::json::value::{Beyond, PyValue};
use std::collections::HashMap;
use std::path::Path;

/// One session of the run: its folder's name, its limits and what it is asked.
pub struct Call<'a> {
    pub scratch: &'a Path,
    pub name: &'a str,
    pub limits: SessionLimits<'a>,
    pub job: AskJob<'a>,
}

/// How a session is run.
pub type Sessions<'a> = dyn FnMut(Call<'_>, &mut Spend) -> Step<Asked> + 'a;

/// The sessions of the binary `claude` (or of Codex, as the spend says); `process` is this process's environment.
pub(super) fn claude_sessions<'a>(
    claude: &'a str,
    process: &'a HashMap<String, String>,
) -> impl FnMut(Call<'_>, &mut Spend) -> Step<Asked> + 'a {
    move |call: Call<'_>, spend: &mut Spend| {
        ask(
            claude,
            call.scratch,
            call.name,
            call.limits,
            call.job,
            spend,
            process,
        )
    }
}

/// The lock of the pass, or why it may not start: a run is going, or the status file cannot be used, so what a run
/// spent could not be recorded.
pub(super) fn start(cdir: &Path) -> Step<Result<RunLock, String>> {
    let Some(lock) = jobs::take_lock(cdir)? else {
        return Ok(Err("a run is going".to_owned()));
    };
    Ok(kit::read_status(cdir).map(|_| lock))
}

/// The value of an attempts file, `None` when there is none; why the pass may not run on it: it is there and cannot
/// be used, so nothing may replace it.
pub(super) fn read_state(
    path: &Path,
    parse: fn(&str) -> Result<Option<PyValue>, Beyond>,
) -> Result<Option<PyValue>, String> {
    match state_file::read(path, parse) {
        StateFile::Missing => Ok(None),
        StateFile::Value(value) => Ok(Some(value)),
        StateFile::Unusable(why) => Err(state_file::refusal(path.display(), &why)),
    }
}

/// An attempts file put in place whole, readable by the owner only.
pub(super) fn save_state(path: &Path, text: &str) -> Step<()> {
    safe_io::replace_file(path, text.as_bytes(), Some(0o600))
        .map_err(os(path))
        .map_err(Stop::from)
}

/// What a pass pays its sessions with.
pub(super) struct Paid<'p, 's> {
    pub sessions: &'p mut Sessions<'s>,
    pub spend: &'p mut Spend,
    /// Takes the USD of every session that ended.
    pub cost: &'p mut f64,
    /// USD per session.
    pub budget: f64,
}

impl Paid<'_, '_> {
    /// The writer session and the code check, then the checker session on what passed it, in a private scratch folder
    /// named after `prefix` whose settings turn the hooks off.
    ///
    /// `screen` reads the writer's answer: what passed, and the lines for the checker, none when nothing is left to
    /// check. `checker` is its brief and the file it writes; `read` reads its answer. `None` from either is a session
    /// with no usable answer.
    ///
    /// # Errors
    /// [`Stop::Refused`] for a session with no usable answer; an interrupt; a scratch folder that cannot be written.
    pub(super) fn write_and_check<P, V>(
        &mut self,
        prefix: &str,
        writer: AskJob<'_>,
        screen: impl FnOnce(&PyValue) -> Option<(P, Option<String>)>,
        checker: (&str, &str),
        read: impl FnOnce(&P, &PyValue) -> Option<V>,
    ) -> Step<(P, Option<V>)> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(prefix).rand_bytes(8);
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let temp = builder.tempdir().map_err(os(Path::new(prefix)))?;
        let scratch = temp.path();
        let settings = scratch.join("settings.json");
        kit::write_settings(&settings, Vec::new()).map_err(os(&settings))?;
        let asked = self.session(scratch, "write", PROPOSE_MODEL, writer)?;
        let answer = asked.payload.filter(|_| asked.ok);
        let Some((passed, lines)) = answer.as_ref().and_then(screen) else {
            return Err(unusable("writer", &asked.why));
        };
        let Some(text) = lines else {
            return Ok((passed, None));
        };
        let (template, out_name) = checker;
        let job = AskJob {
            template,
            text: &text,
            text_key: "pairs",
            out_name,
        };
        let asked = self.session(scratch, "check", CHECK_MODEL, job)?;
        let answer = asked.payload.filter(|_| asked.ok);
        let Some(verdicts) = answer.as_ref().and_then(|answer| read(&passed, answer)) else {
            return Err(unusable("checker", &asked.why));
        };
        Ok((passed, Some(verdicts)))
    }

    fn session(&mut self, scratch: &Path, name: &str, model: &str, job: AskJob<'_>) -> Step<Asked> {
        let limits = SessionLimits {
            model,
            max_budget: self.budget,
        };
        let call = Call {
            scratch,
            name,
            limits,
            job,
        };
        let asked = (self.sessions)(call, self.spend)?;
        uninterrupted()?;
        *self.cost += asked.cost;
        Ok(asked)
    }
}

fn unusable(who: &str, why: &str) -> Stop {
    Stop::Refused(format!("the {who} session gave no usable answer{why}"))
}

#[cfg(test)]
mod tests {
    use super::{AskJob, Asked, Call, Paid, Spend};
    use crate::driver::Stop;
    use mem_core::py::json::value::PyValue;
    use mem_core::runner::Runner;

    #[test]
    fn every_session_has_the_budget_and_the_settings_and_its_cost_is_kept() {
        let mut names = Vec::new();
        let mut sessions = |call: Call<'_>, _: &mut Spend| {
            let settings = std::fs::read_to_string(call.scratch.join("settings.json")).unwrap();
            assert!(settings.contains("\"disableAllHooks\": true"), "{settings}");
            assert!((call.limits.max_budget - 0.25).abs() < f64::EPSILON);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::metadata(call.scratch)
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o700);
            }
            names.push(call.name.to_owned());
            // the checker fails after it was paid for
            let ok = call.name == "write";
            Ok(Asked {
                payload: ok.then_some(PyValue::Null),
                cost: 0.5,
                ok,
                why: String::new(),
            })
        };
        let (mut spend, mut cost) = (Spend::new(Runner::Claude), 0.0);
        let mut paid = Paid {
            sessions: &mut sessions,
            spend: &mut spend,
            cost: &mut cost,
            budget: 0.25,
        };
        let job = AskJob {
            template: "",
            text: "",
            text_key: "",
            out_name: "",
        };
        let screen = |_: &PyValue| Some(((), Some(String::new())));
        let done = paid.write_and_check("mem-pass-test-", job, screen, ("", ""), |(), _| Some(()));
        assert!(matches!(done, Err(Stop::Refused(why)) if why.starts_with("the checker")));
        assert!((cost - 1.0).abs() < f64::EPSILON);
        assert_eq!(names, ["write", "check"]);
    }
}
