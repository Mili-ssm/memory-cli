//! A write command that names one memory by its handle and changes it by a plan decided beforehand
//! (`commands/memory/shared.py::_act`): the memory of the chosen scope, the refusals, the scan of the reason, the
//! effects in Python's order, the registry refresh of the project and the usage line.
//!
//! Everything the port cannot answer the way Python does is decided before the lock is taken and returns
//! [`Outcome::Defer`], so no lock file or state folder exists; the decision is made again under the lock, as the
//! record may have changed meanwhile, and a refusal is answered there, as Python does.

use super::scope::{self, Naming, Scopes};
use super::screen::{Screened, screen_refusing};
use super::{
    Outcome, decided_then_locked, defer_unported, done, in_read_only_store, log_usage_line,
    read_only_refusal, refresh_registry,
};
use crate::config::Env;
use crate::files::{io_error, oserror_text};
use crate::memories::locations::register;
use crate::memories::move_memory::target::Scrub;
use crate::memories::write::{CURATION_LOG, publish_copy};
use crate::memories::{Memory, Scope, UpdateError, log_before, update, writable};
use crate::platform::safe_io;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// What a handle-based command is asked.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    /// The store folder (`--root`, `MEM_STORE`, ...) when it is one.
    pub store: Option<&'a Path>,
    /// The handle as typed, with or without `m:`.
    pub handle: &'a str,
    pub is_global: bool,
    /// `--because`: the reason, scanned before it is written.
    pub because: Option<&'a str>,
    /// `--owner-approved`.
    pub approved: bool,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    /// `MEM_SANDBOX=1` (`platform::sandbox::active`): no links, parents, children or registry write.
    pub sandboxed: bool,
}

/// One write, in the order Python makes them.
pub(in crate::memories) enum Effect {
    /// `move.publish_copy`: the record copied to `target` (a path that does not exist yet), marked as coming from
    /// `came_from`.
    Copy { target: PathBuf, came_from: String },
    /// `log_before` with this action name.
    LogBefore(&'static str),
    /// `update` with these frontmatter keys (`None` removes the key).
    Update(Vec<(String, Option<Value>)>),
    /// `journal.restore`: the text put back and the log entry with this key marked as used.
    Restore { before: String, key: String },
    /// `log_before` and `update` of another record than the one the command names (`triage reject` unlinks the
    /// records of the projects), the error worded as `failure` words it.
    Other {
        record: Box<Memory>,
        action: &'static str,
        changes: Vec<(String, Option<Value>)>,
        failure: Failure,
    },
    /// `log_before` and `update` of the memory the command names, in one `try` of Python's: the error worded as
    /// `failure` words it.
    Worded {
        action: &'static str,
        changes: Vec<(String, Option<Value>)>,
        failure: Failure,
    },
}

/// How a command words an error of the writes it wraps: `<head> (<error>); <tail>`, or the error alone shown from
/// the project (`move.scrub`) for the undo of a move.
pub(in crate::memories) enum Failure {
    Wrapped { head: String, tail: String },
    Scrubbed(Scrub),
}

impl Failure {
    fn word(&self, error: &str) -> String {
        match self {
            Self::Wrapped { head, tail } => format!("{head} ({error}); {tail}"),
            Self::Scrubbed(scrub) => scrub.apply(error),
        }
    }
}

/// `log_before` then `update` of one record: the record as it is after, or the text of the error.
fn rewrite(
    record: &Memory,
    action: &str,
    changes: &[(String, Option<Value>)],
    (now, today): (&str, &str),
) -> Result<Memory, String> {
    log_before(record, action, now).map_err(|error| error.message)?;
    update(record, today, changes).map_err(update_error_text)
}

/// The text of an error of `update`, as Python words an `OSError` or a refusal of the record.
fn update_error_text(error: UpdateError) -> String {
    match error {
        UpdateError::Python(error) => error.message,
        UpdateError::Io(error) => oserror_text(&error),
        UpdateError::OnlyPython(why) => why,
    }
}

/// What the command does to the memory and prints.
pub(in crate::memories) struct Plan {
    pub(in crate::memories) effects: Vec<Effect>,
    /// What Python prints on stderr before the writes.
    pub(in crate::memories) stderr: String,
    /// What Python prints on stderr after the writes.
    pub(in crate::memories) notice: String,
    pub(in crate::memories) lines: Vec<String>,
}

/// How a command differs from the others in what `_act` checks.
pub(in crate::memories) struct Command {
    /// The name the usage line carries.
    pub(in crate::memories) name: &'static str,
    /// The `action` key the usage line carries after the name (`memory edit`).
    pub(in crate::memories) action: Option<&'static str>,
    /// A dead source of a move is refused (`restore` undoes the move, so it is not).
    pub(in crate::memories) refuses_moved: bool,
    /// `--owner-approved` is an option of the command: the usage line says so.
    pub(in crate::memories) takes_approval: bool,
    /// A write that fails puts the record and its curation log back as they were (`_undo_failed_edit`).
    pub(in crate::memories) undoes_failure: bool,
    /// How a handle not found in the chosen scope is worded.
    pub(in crate::memories) naming: Naming,
}

/// Everything decided, nothing written.
struct Decision {
    memory: Memory,
    screened: Screened,
    /// `Err` is the refusal the plan gives: answered after the list of terms is made, as Python's scan comes first.
    plan: Result<Plan, Outcome>,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

/// `_reason_allowed`: no secret in the texts and, for a global memory, no forbidden term.
fn scanned(call: &Call, memory: &Memory, texts: &[&str]) -> Result<Screened, Outcome> {
    screen_refusing(
        call.env,
        (texts, texts),
        memory.kind,
        memory.scope == Scope::Global && !texts.is_empty(),
        call.approved,
    )
}

/// What a command checks before the scan of its texts, and plans after it.
struct Steps<'a, C, P> {
    texts: &'a [&'a str],
    /// The command refreshes the registry of the project (`_act` does; a read through `_memory_of` does not).
    registers: bool,
    checks: C,
    plan: P,
}

fn prepare<C, P>(
    call: &Call,
    command: &Command,
    scopes: &Scopes,
    steps: &Steps<C, P>,
) -> Result<Decision, Outcome>
where
    C: Fn(&Memory) -> Result<(), Outcome>,
    P: Fn(&Memory) -> Result<Plan, Outcome>,
{
    let memory = scopes.chosen(call.handle, call.is_global, command.naming)?;
    scopes.refuse_unreadable(call.env, memory)?;
    let path = memory.path.as_deref().unwrap_or(Path::new(""));
    if in_read_only_store(call.store, &[path]) {
        return Err(read_only_refusal(memory.scope));
    }
    if command.refuses_moved
        && let Some(refused) = scope::moved(memory)
    {
        return Err(refused);
    }
    (steps.checks)(memory)?;
    let screened = scanned(call, memory, steps.texts)?;
    let plan = match (steps.plan)(memory) {
        Err(outcome @ Outcome::Defer(_)) => return Err(outcome),
        other => other,
    };
    let root = scopes.root.clone();
    let mut registry = None;
    if let (Ok(plan), true) = (&plan, steps.registers) {
        let rewrites_yaml = plan
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Update(_) | Effect::Worded { .. }));
        if rewrites_yaml && writable(memory).is_err() {
            return defer_unported("a record whose YAML this port does not write back");
        }
        registry = scope::registry(
            call.env,
            root.as_deref(),
            memory.scope,
            call.today,
            call.sandboxed,
        )?;
    }
    Ok(Decision {
        memory: memory.clone(),
        screened,
        plan,
        registry,
        root,
    })
}

/// The writes of one call, after every decision.
fn apply(call: &Call, command: &Command, decision: Decision) -> Outcome {
    if let Err(outcome) = decision.screened.make_list() {
        return outcome;
    }
    let Decision {
        memory,
        plan,
        registry,
        root,
        ..
    } = decision;
    let plan = match plan {
        Ok(plan) => plan,
        Err(refusal) => return refusal,
    };
    let failed = |message: &str| refusal(&plan.stderr, message);
    let now = usage::utc_stamp(call.env);
    let mut after = memory.clone();
    let mut undo = if command.undoes_failure {
        match Undo::capture(&memory) {
            Ok(undo) => Some(undo),
            Err(message) => return failed(&message),
        }
    } else {
        None
    };
    for effect in &plan.effects {
        let result = match effect {
            Effect::Copy { target, came_from } => {
                publish_copy(&after, target, came_from, call.today)
            }
            Effect::LogBefore(action) => log_before(&after, action, &now)
                .map_err(|error| error.message)
                .and_then(|()| undo.as_ref().map_or(Ok(()), Undo::unchanged)),
            Effect::Update(changes) => {
                if let Some(undo) = undo.as_mut() {
                    undo.updating = true;
                }
                match update(&after, call.today, changes) {
                    Ok(updated) => {
                        after = updated;
                        Ok(())
                    }
                    Err(error) => Err(update_error_text(error)),
                }
            }
            Effect::Restore { before, key } => {
                // Python stamps the undo marker with the real clock, whatever `MEM_TEST_CLOCK` pins
                let path = after.path.as_deref().unwrap_or(Path::new(""));
                crate::memories::write::restore(
                    path,
                    &after.handle,
                    (before, key),
                    &usage::utc_now(),
                )
                .map_err(|error| error.message)
            }
            Effect::Other {
                record,
                action,
                changes,
                failure,
            } => rewrite(record, action, changes, (&now, call.today))
                .map(drop)
                .map_err(|error| failure.word(&error)),
            Effect::Worded {
                action,
                changes,
                failure,
            } => rewrite(&after, action, changes, (&now, call.today))
                .map(|updated| after = updated)
                .map_err(|error| failure.word(&error)),
        };
        if let Err(message) = result {
            let message = match undo {
                Some(undo) => undo.put_back().err().unwrap_or(message),
                None => message,
            };
            return failed(&message);
        }
    }
    if let (Some(root), true) = (&root, registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let mut entry = vec![("cmd", Json::Str(command.name.to_owned()))];
    if let Some(action) = command.action {
        entry.push(("action", Json::Str(action.to_owned())));
    }
    entry.push(("scope", Json::Str(memory.scope.name().to_owned())));
    if command.takes_approval && call.approved {
        entry.push(("owner_approved", Json::Bool(true)));
    }
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(
        format!("{}\n", plan.lines.join("\n")),
        plan.stderr + &plan.notice,
        0,
    )
}

/// The state `_undo_failed_edit` puts back: the record as it was read and the curation log beside it.
struct Undo {
    path: PathBuf,
    original: Vec<u8>,
    log: PathBuf,
    log_before: Option<Vec<u8>>,
    /// The record is being rewritten: a changed file is put back.
    updating: bool,
}

impl Undo {
    fn capture(memory: &Memory) -> Result<Self, String> {
        let path = memory.path.clone().unwrap_or_default();
        let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
        let read = |file: &Path| std::fs::read(file).map_err(|e| io_error(file, &e).message);
        Ok(Self {
            original: read(&path)?,
            log_before: if log.exists() {
                Some(read(&log)?)
            } else {
                None
            },
            path,
            log,
            updating: false,
        })
    }

    /// `_memory_edit_commit`'s check: the file is the one that was read.
    fn unchanged(&self) -> Result<(), String> {
        let now = std::fs::read(&self.path).map_err(|e| io_error(&self.path, &e).message)?;
        if now == self.original {
            return Ok(());
        }
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        Err(format!(
            "{name} changed since it was read, so nothing was written: run the command again"
        ))
    }

    /// `_undo_failed_edit`: the file when it was rewritten, and the log either way. `Err` is why that failed.
    fn put_back(self) -> Result<(), String> {
        let fail = |file: &Path, e: std::io::Error| io_error(file, &e).message;
        if self.updating
            && std::fs::read(&self.path).map_err(|e| fail(&self.path, e))? != self.original
        {
            safe_io::replace_file(&self.path, &self.original, None)
                .map_err(|e| fail(&self.path, e))?;
        }
        match &self.log_before {
            None => match std::fs::remove_file(&self.log) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(fail(&self.log, e)),
                _ => Ok(()),
            },
            Some(bytes) => {
                safe_io::replace_file(&self.log, bytes, None).map_err(|e| fail(&self.log, e))
            }
        }
    }
}

/// The answer of a plan that refuses: what was printed before, then `mem: <message>` and exit 2.
pub(in crate::memories) fn refusal(stderr: &str, message: &str) -> Outcome {
    done(String::new(), format!("{stderr}mem: {message}\n"), 2)
}

/// Runs the command. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
pub(in crate::memories) fn run(
    call: &Call,
    command: &Command,
    plan: impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Outcome {
    let reason: Vec<&str> = call
        .because
        .filter(|text| !text.is_empty())
        .into_iter()
        .collect();
    run_with(call, command, &reason, |_| Ok(()), plan)
}

/// [`run`] for a command that scans `texts` and refuses (or defers) in `checks` before Python scans them: a refusal
/// there is answered without the list of terms being made.
pub(in crate::memories) fn run_with(
    call: &Call,
    command: &Command,
    texts: &[&str],
    checks: impl Fn(&Memory) -> Result<(), Outcome>,
    plan: impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Outcome {
    run_steps(
        call,
        command,
        &Steps {
            texts,
            registers: true,
            checks,
            plan,
        },
    )
}

/// [`run_with`] for a command that finds its memory as `_memory_of` does but never refreshes the registry of the
/// project (`memory edit --reword-failed`).
pub(in crate::memories) fn run_without_registry(
    call: &Call,
    command: &Command,
    checks: impl Fn(&Memory) -> Result<(), Outcome>,
    plan: impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Outcome {
    run_steps(
        call,
        command,
        &Steps {
            texts: &[],
            registers: false,
            checks,
            plan,
        },
    )
}

fn run_steps<C, P>(call: &Call, command: &Command, steps: &Steps<C, P>) -> Outcome
where
    C: Fn(&Memory) -> Result<(), Outcome>,
    P: Fn(&Memory) -> Result<Plan, Outcome>,
{
    let decide = || -> Result<Decision, Outcome> {
        prepare(
            call,
            command,
            &scope::load(call.env, call.cwd, call.store, call.sandboxed)?,
            steps,
        )
    };
    decided_then_locked(call.env, decide, |decision| apply(call, command, decision))
}

/// What a command that names several handles decided: the memories it writes in order, and the refusal that
/// stops the rest (Python handles the handles one by one, so a refusal comes after the writes before it).
type Decided = (Vec<Decision>, Option<Outcome>);

/// `prepare` for each handle in order, nothing written. A deferral anywhere defers the call; a refusal ends the list.
fn decide_each<C, P>(
    call: &Call,
    command: &Command,
    handles: &[&str],
    (first, steps): (&dyn Fn() -> Result<(), Outcome>, &Steps<C, P>),
) -> Result<Decided, Outcome>
where
    C: Fn(&Memory) -> Result<(), Outcome>,
    P: Fn(&Memory) -> Result<Plan, Outcome>,
{
    first()?;
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    let mut decisions = Vec::new();
    for handle in handles {
        let one = Call { handle, ..*call };
        match prepare(&one, command, &scopes, steps) {
            Ok(decision) => decisions.push(decision),
            Err(outcome @ Outcome::Defer(_)) => return Err(outcome),
            Err(refusal) => return Ok((decisions, Some(refusal))),
        }
    }
    Ok((decisions, None))
}

/// The writes of a call that named several handles, one handle after the other as `_act` does; the first that
/// fails stops the rest.
fn apply_each(call: &Call, command: &Command, (decisions, stopped): Decided) -> Outcome {
    let (mut stdout, mut stderr) = (String::new(), String::new());
    for decision in decisions {
        match apply(call, command, decision) {
            Outcome::Done {
                stdout: out,
                stderr: err,
                code,
            } => {
                stdout += &out;
                stderr += &err;
                if code != 0 {
                    return done(stdout, stderr, code);
                }
            }
            // unreachable: every deferral is decided before the first write (`apply` defers only for a terms list
            // to make, which a command with no text to scan never has)
            deferred @ Outcome::Defer(_) => return deferred,
        }
    }
    match stopped {
        Some(Outcome::Done {
            stdout: out,
            stderr: err,
            code,
        }) => done(stdout + &out, stderr + &err, code),
        // a refusal is an answer: `decide_each` returns a deferral as an error
        _ => done(stdout, stderr, 0),
    }
}

/// [`run`] for a command that names several handles (`call.handle` is not read): `first` checks what Python checks
/// before it looks at a handle, then each memory is decided before the lock, and again under it, then written in
/// order.
pub(in crate::memories) fn run_each(
    call: &Call,
    command: &Command,
    handles: &[&str],
    first: &dyn Fn() -> Result<(), Outcome>,
    plan: impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Outcome {
    let steps = Steps {
        texts: &[],
        registers: true,
        checks: |_: &Memory| Ok(()),
        plan,
    };
    decided_then_locked(
        call.env,
        || decide_each(call, command, handles, (first, &steps)),
        |decided| apply_each(call, command, decided),
    )
}

/// [`run_each`] for a command that writes nothing (and logs no usage): `finish` answers from the memories named,
/// all found, once the lock is held; `first` and a refusal are answered as `run_each` does.
pub(in crate::memories) fn read_each(
    call: &Call,
    command: &Command,
    handles: &[&str],
    first: &dyn Fn() -> Result<(), Outcome>,
    finish: impl FnOnce(Vec<Memory>) -> Outcome,
) -> Outcome {
    let steps = Steps {
        texts: &[],
        registers: false,
        checks: |_: &Memory| Ok(()),
        plan: |_: &Memory| {
            Ok(Plan {
                effects: Vec::new(),
                stderr: String::new(),
                notice: String::new(),
                lines: Vec::new(),
            })
        },
    };
    decided_then_locked(
        call.env,
        || decide_each(call, command, handles, (first, &steps)),
        |(decisions, stopped)| {
            stopped.unwrap_or_else(|| finish(decisions.into_iter().map(|d| d.memory).collect()))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{CURATION_LOG, Undo};

    /// A folder holding a record and a log, and the `Undo` captured from them.
    fn captured(log: Option<&str>) -> (tempfile::TempDir, Undo) {
        let folder = tempfile::tempdir().expect("tempdir");
        let path = folder.path().join("m.md");
        std::fs::write(&path, "original").expect("record");
        if let Some(text) = log {
            std::fs::write(folder.path().join(CURATION_LOG), text).expect("log");
        }
        let undo = Undo {
            original: b"original".to_vec(),
            log: folder.path().join(CURATION_LOG),
            log_before: log.map(|text| text.as_bytes().to_vec()),
            path,
            updating: false,
        };
        (folder, undo)
    }

    #[test]
    fn a_rewritten_record_and_the_log_are_put_back() {
        let (folder, mut undo) = captured(Some("old log\n"));
        undo.updating = true;
        std::fs::write(&undo.path, "rewritten").expect("rewrite");
        std::fs::write(&undo.log, "old log\nnew line\n").expect("append");
        undo.put_back().expect("put back");
        assert_eq!(
            std::fs::read(folder.path().join("m.md")).expect("read"),
            b"original"
        );
        assert_eq!(
            std::fs::read(folder.path().join(CURATION_LOG)).expect("read"),
            b"old log\n"
        );
    }

    #[test]
    fn a_record_not_being_updated_is_left_alone_and_a_new_log_is_removed() {
        let (folder, undo) = captured(None);
        std::fs::write(&undo.path, "changed by someone else").expect("change");
        std::fs::write(&undo.log, "new line\n").expect("log");
        undo.put_back().expect("put back");
        assert_eq!(
            std::fs::read(folder.path().join("m.md")).expect("read"),
            b"changed by someone else"
        );
        assert!(!folder.path().join(CURATION_LOG).exists());
    }
}
