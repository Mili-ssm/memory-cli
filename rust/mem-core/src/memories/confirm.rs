//! `mem confirm` and `mem observe` (`commands/memory/marks.py::cmd_confirm` through `_confirm_apply`,
//! `commands/memory/shared.py::_act`, `memories/write.py::observe`): count one more observation of a memory, renew
//! its end date by the lifetime of its kind and say so; with `--by-owner` the owner vouches for a transcript
//! lesson; with `--until` or `--for` a date chosen by hand; with `--source` and `--note` a source and a line added.
//!
//! The command runs in Python's order: the write lock, the memories of the project and of the global scope, the
//! refusals, the scan of the note, the option checks, the log line, the writes, the registry refresh of the
//! project, the usage line. Every refusal comes before the first write; one made before the lock leaves no lock
//! file or state folder. The decision is made again under the lock: what another writer changed meanwhile is read.

mod options;
mod plan;

use super::command::lifetimes::{Lifetimes, load_for};
use super::command::scope::{self, Naming, Scopes};
use super::command::screen::{Screened, screen_refusing};
use super::command::{
    Outcome, done, in_read_only_store, log_usage_line, read_only_refusal, refresh_registry, refuse,
    run_locked,
};
use super::search::Folders;
use super::sightings::{Place, edge_entries};
use super::{Memory, Scope, UpdateError, log_before, update, writable};
use crate::config::Env;
use crate::memories::command::unwritable;
use crate::memories::locations::register;
use crate::usage::{self, Json};
use plan::{Plan, Report, manual_end_note, plan};
use std::path::{Path, PathBuf};

pub(in crate::memories) use plan::sighting_write;

pub use options::Options;

/// What the command is asked.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    /// The store folder (`--root`, `MEM_STORE`, ...) when it is one.
    pub store: Option<&'a Path>,
    /// `confirm` or `observe`: the word the usage line names.
    pub command: &'a str,
    /// The handle as typed, with or without `m:`.
    pub handle: &'a str,
    pub is_global: bool,
    pub options: Options<'a>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    /// `MEM_SANDBOX=1` (`platform::sandbox::active`): no links, parents, children or registry write.
    pub sandboxed: bool,
}

/// `_reason_allowed` for `--note`: no secret in it and, for a global memory, no forbidden term. A text that is
/// clean is the only answer; the list is made by [`Screened::make_list`] when the command goes on.
fn scanned(call: &Call, memory: &Memory) -> Result<Screened, Outcome> {
    let note: Vec<&str> = call
        .options
        .note
        .filter(|n| !n.is_empty())
        .into_iter()
        .collect();
    screen_refusing(
        call.env,
        (&note, &note),
        memory.kind,
        memory.scope == Scope::Global && !note.is_empty(),
        false,
    )
}

/// Everything decided, nothing written.
struct Decision {
    memory: Memory,
    screened: Screened,
    /// The plan, or the refusal Python gives once the note is clean.
    verdict: Result<Plan, Outcome>,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
    /// The settings Python loads after the scan: what it prints about them comes before the rest of its stderr.
    lifetimes: Lifetimes,
}

fn prepare(call: &Call, scopes: &Scopes) -> Result<Decision, Outcome> {
    let root = scopes.root.clone();
    let memory = scopes.chosen(call.handle, call.is_global, Naming::GlobalFlag)?;
    scopes.refuse_unreadable(call.env, memory)?;
    let path = memory.path.as_deref().unwrap_or(Path::new(""));
    if in_read_only_store(call.store, &[path]) {
        return Err(read_only_refusal(memory.scope));
    }
    if let Some(refused) = scope::moved(memory) {
        return Err(refused);
    }
    let screened = scanned(call, memory)?;
    let kind_scope = memory.scope;
    writable(memory).map_err(|why| unwritable(memory, &why))?;
    let folder = match &root {
        Some(root) => scopes.folders.memory_folder(root).ok(),
        None => None,
    };
    let Some(lifetimes) = load_for(call.env, call.store, folder.as_deref(), kind_scope) else {
        return Err(refuse("the lifetimes settings cannot be read"));
    };
    let edges = |sources: &[String]| {
        let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
            return Err(refuse("cannot resolve the project location"));
        };
        let place = Place {
            env: call.env,
            sandboxed: call.sandboxed,
            cwd: call.cwd,
        };
        edge_entries(&place, &folders, sources)
    };
    let verdict = plan(memory, &call.options, &lifetimes, &edges, call.today);
    let registry = if verdict.is_ok() {
        scope::registry(
            call.env,
            root.as_deref(),
            kind_scope,
            call.today,
            call.sandboxed,
        )?
    } else {
        None
    };
    Ok(Decision {
        memory: memory.clone(),
        screened,
        verdict,
        registry,
        root,
        lifetimes,
    })
}

/// The lines Python prints after a successful observation.
fn observed_lines(before: &Memory, after: &Memory, today: &str, end_chosen: bool) -> String {
    let renewed = after.valid_until.as_deref();
    let revived = before.valid_until.as_deref().is_some_and(|end| end < today)
        && renewed.is_some_and(|end| end >= today);
    let tail = match renewed {
        Some(end) if revived => format!("; valid until {end}"),
        _ => String::new(),
    };
    let mut text = format!("m:{}\tobserved {}{tail}", after.handle, after.observed);
    if let Some(note) = manual_end_note(before, today, end_chosen) {
        text.push('\n');
        text.push_str(&note);
    }
    text.push('\n');
    text
}

/// The writes of one call, after every decision.
fn apply(call: &Call, decision: Decision) -> Outcome {
    if let Err(outcome) = decision.screened.make_list() {
        return outcome;
    }
    let lifetimes = &decision.lifetimes;
    match decision.verdict {
        Ok(ref plan) => lifetimes.announced(write(call, &decision, plan)),
        Err(refusal) => lifetimes.announced(refusal),
    }
}

fn write(call: &Call, decision: &Decision, plan: &Plan) -> Outcome {
    let memory = &decision.memory;
    let failed = |message: &str| refuse(message);
    if plan.log
        && let Err(error) = log_before(memory, "confirm", &usage::utc_stamp(call.env))
    {
        return failed(&error.message);
    }
    let mut after = memory.clone();
    for changes in &plan.writes {
        after = match update(&after, call.today, changes) {
            Ok(after) => after,
            Err(UpdateError::Python(error)) => return failed(&error.message),
            Err(error) => return failed(&error.to_string()),
        };
    }
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str(call.command.to_owned())),
        ("scope", Json::Str(memory.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    let stdout = match &plan.report {
        Report::Observed { end_chosen } => observed_lines(memory, &after, call.today, *end_chosen),
        Report::Lines(lines) => format!("{}\n", lines.join("\n")),
    };
    done(stdout, String::new(), if plan.repeated { 3 } else { 0 })
}

/// Runs the command.
#[must_use]
pub fn run(call: &Call) -> Outcome {
    // no answer of a confirm is a hand-over, so nothing is loaded before the lock
    run_locked(call.env, || {
        decide(call).map(|decision| apply(call, decision))
    })
}

fn decide(call: &Call) -> Result<Decision, Outcome> {
    call.options.parsed()?;
    prepare(
        call,
        &scope::load(call.env, call.cwd, call.store, call.sandboxed)?,
    )
}

#[cfg(test)]
mod tests {
    use super::{Call, Options, run};
    use crate::config::Env;
    use crate::files;
    use crate::memories::Outcome;

    #[test]
    fn a_confirm_parses_each_record_once() {
        let dir = tempfile::tempdir().expect("a folder");
        let project = dir.path().join("proj");
        std::fs::create_dir_all(project.join(".memory")).expect("a project");
        for name in ["a", "b", "c"] {
            let text = format!(
                "---\nkind: lesson\nclaim: Claim {name}.\ncreated: 2026-12-01\nobserved: 1\nstatus: active\n---\n"
            );
            std::fs::write(project.join(format!(".memory/{name}.md")), text).expect("a record");
        }
        let at = |name: &str| dir.path().join(name).to_str().expect("UTF-8").to_owned();
        let (root, data, config) = (at("proj"), at("data"), at("config"));
        let env = Env::from_pairs([
            ("MEM_PROJECT", root.as_str()),
            ("MEM_DATA", data.as_str()),
            ("XDG_CONFIG_HOME", config.as_str()),
            ("MEM_USAGE_LOG", "0"),
        ]);
        let answer = run(&Call {
            env: &env,
            cwd: &project,
            store: None,
            command: "confirm",
            handle: "m:a",
            is_global: false,
            options: Options::default(),
            today: "2026-12-06",
            sandboxed: false,
        });

        assert!(
            matches!(answer, Outcome::Done { code: 0, .. }),
            "{answer:?}"
        );
        // each record once, and the confirmed one again as its write reads it back
        assert_eq!(files::parsed::below(&project), 4);
    }
}
