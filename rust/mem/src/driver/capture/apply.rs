//! Applying the kept candidates (`apply_all`): one `mem` child per candidate, so every check `mem` makes at writing
//! applies. What is skipped, the command lines and how an answer reads are `mem_core::capture::apply`.

use crate::driver::{env, mem_child};
use mem_core::capture::Kept;
use mem_core::capture::apply::{
    Applied, COULD_NOT_RUN, confirm_cmd, global_confirm_cmd, global_sighting_result, mem_result,
    not_applied, remember_cmd, skip_reason,
};
use mem_core::capture::context::{Places, under_temp};
use mem_core::config::{Env, local_time};
use mem_core::py::json::value::PyValue;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

const MEM_TIMEOUT: Duration = Duration::from_secs(60);
/// Python cannot pass a NUL in an argument: the candidate whose command holds one raises.
const COULD_NOT_APPLY: &str = "could not be applied";

/// One row of `written`.
pub(super) struct Row {
    claim: String,
    pub applied: Applied,
}

impl Row {
    pub(super) fn value(&self) -> PyValue {
        let text =
            |value: Option<&str>| value.map_or(PyValue::Null, |t| PyValue::Str(t.to_owned()));
        PyValue::Dict(vec![
            ("claim".to_owned(), PyValue::Str(self.claim.clone())),
            ("outcome".to_owned(), text(Some(self.applied.outcome))),
            ("handle".to_owned(), text(self.applied.handle.as_deref())),
            ("reason".to_owned(), text(self.applied.reason.as_deref())),
        ])
    }
}

/// The day the session ended (its file's last change, local time), not the day of a late sweep; never past `today`,
/// which `mem` refuses (clock skew, a synced file, a run that crosses midnight).
fn day_of(transcript: &Path, today: &str) -> Option<String> {
    let modified = std::fs::metadata(transcript)
        .and_then(|m| m.modified())
        .ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    let ended = local_time(since.as_secs_f64(), "%Y-%m-%d")?;
    Some(ended.min(today.to_owned()))
}

pub(super) struct Applier<'a> {
    places: &'a Places,
    project: &'a Path,
    /// The caller's environment with `MEM_PROJECT`.
    named: Env,
    child: HashMap<String, String>,
    /// `mem` beside this binary; empty without one.
    mem: Vec<String>,
    session: String,
    day: Option<String>,
}

impl<'a> Applier<'a> {
    pub(super) fn new(
        mem: Option<&Path>,
        transcript: &Path,
        project: &'a Path,
        places: &'a Places,
        mut vars: HashMap<String, String>,
        today: &str,
    ) -> Self {
        vars.insert(
            "MEM_PROJECT".to_owned(),
            project.to_string_lossy().into_owned(),
        );
        let named = Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let package = env::package_of(&named).unwrap_or(env::Package::Absent);
        let mem = mem
            .map(|exe| exe.to_string_lossy().into_owned())
            .into_iter()
            .collect();
        let stem = transcript
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            places,
            project,
            named,
            child: env::child_env(vars, package.parent()),
            mem,
            session: format!("session {stem}"),
            day: day_of(transcript, today),
        }
    }

    pub(super) fn apply(&self, item: &Kept) -> Row {
        Row {
            claim: item.claim.chars().take(80).collect(),
            applied: self.applied(item),
        }
    }

    /// The `mem` call `cmd` read into an outcome by `read`.
    fn run(
        &self,
        cmd: &[String],
        input: Option<&str>,
        read: impl Fn(mem_child::Done) -> Applied,
    ) -> Applied {
        if cmd.iter().any(|arg| arg.contains('\0')) {
            return not_applied(COULD_NOT_APPLY);
        }
        let child = mem_child::Child {
            cmd,
            cwd: Path::new("."),
            env: &self.child,
            input,
        };
        let limits = mem_child::Limits::within(MEM_TIMEOUT);
        let done = (!self.mem.is_empty())
            .then(|| mem_child::run(&child, &limits, &|_| {}, std::thread::sleep).ok())
            .flatten();
        done.map_or_else(|| not_applied(COULD_NOT_RUN), read)
    }

    fn applied(&self, item: &Kept) -> Applied {
        let skip = skip_reason(
            item,
            || under_temp(&self.named, self.project),
            || self.places.global_memories(),
            || self.places.project_memories(),
        );
        if let Some(reason) = skip {
            return not_applied(reason);
        }
        let day = self.day.as_deref();
        let linked = item.same_as.as_deref().filter(|s| !s.is_empty());
        if let Some(handle) = linked.and_then(|s| s.strip_prefix("g:")) {
            // counted with the project's key, and without the evidence
            let source = format!("{} project {}", self.session, self.places.project_key);
            let cmd = global_confirm_cmd(&self.mem, item, &source, day);
            return self.run(&cmd, None, |done| global_sighting_result(handle, done.code));
        }
        let (cmd, input) = if linked.is_some() {
            (confirm_cmd(&self.mem, item, &self.session, day), None)
        } else {
            let (cmd, body) = remember_cmd(&self.mem, item, &self.session, day);
            (cmd, Some(body))
        };
        self.run(&cmd, input.as_deref(), |done| {
            mem_result(item, done.code, &done.stdout)
        })
    }
}
