//! What `merge`, `supersede` and `distinct` share: finding and checking the two records, the registry change and the
//! tail every pair command runs after its writes, and how a pair action of `settle apply` fails (the text Python
//! prints for the exception and whether Python would stop the command instead of turning it into a `failed` row,
//! `verdicts._is_fatal`).

use super::command::act::{Call, refusal};
use super::command::scope::{self, Naming};
use super::command::{
    Outcome, done, in_read_only_store, log_usage_line, read_only_refusal, refresh_registry, refuse,
};
use super::{Memory, UpdateError};
use crate::files::oserror_text;
use crate::memories::locations::register;
use crate::py::PyError;
use crate::usage::Json;
use std::path::{Path, PathBuf};

/// Why a pair action (`merge_pair`, `supersede_pair`, `distinct_pair`) stopped after the writes that came before it.
pub struct PairFailure {
    /// The text Python prints for the exception.
    pub message: String,
    /// Python raises an exception that is neither `OSError` nor `ValueError`, which `settle apply` does not turn
    /// into a failed row: it logs what changed and stops (`verdicts._is_fatal`), or this port writes less than
    /// Python does ([`UpdateError::OnlyPython`]). Both need a record that changed after it was read, under the
    /// lock: the reads that decide native or Python ([`pair_deferral`]) parse the same files.
    pub raised: bool,
}

/// The two records a pair command acts on, checked and not yet planned against the registry.
pub(super) struct Located {
    pub first: Memory,
    pub second: Memory,
    root: Option<PathBuf>,
}

/// The two records and the registry change that goes with them, decided and not written. `registry` is `None`
/// only when the first record's scope needs none.
pub(super) struct Pair {
    pub first: Memory,
    pub second: Memory,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

/// A handle without its `m:` prefix.
fn name(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

/// `_two`: both handles held in the scope the call names, distinct, readable, outside a read-only store and not
/// moved. `Err` is a deferral, or the refusal Python gives.
pub(super) fn locate(call: &Call, other: &str) -> Result<Located, Outcome> {
    locate_named(call, other, Naming::GlobalFlag)
}

/// [`locate`] for a caller whose command is outside `_GLOBAL_FLAG_COMMANDS` (`mem curate apply`), whose refusals do
/// not mention `--global`.
pub(super) fn locate_named(call: &Call, other: &str, naming: Naming) -> Result<Located, Outcome> {
    if name(call.handle) == name(other) {
        return Err(refuse(&format!(
            "m:{} is named twice: give two different memories.",
            name(other)
        )));
    }
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    let picked = scopes.pick(&[call.handle, other], call.is_global, naming)?;
    let [first, second] = picked[..] else {
        return Err(refuse("name two memories"));
    };
    let both = [first, second];
    writable_records_with(call.store, both, |memory| {
        scopes.refuse_unreadable(call.env, memory)
    })?;
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    Ok(Located {
        first: first.clone(),
        second: second.clone(),
        root: scopes.root.clone(),
    })
}

impl Located {
    /// The project the pair's scope belongs to, when it is a project one.
    pub(super) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// The pair with the registry change its first record's scope needs.
    pub(super) fn planned(self, call: &Call) -> Result<Pair, Outcome> {
        let registry = scope::registry(
            call.env,
            self.root.as_deref(),
            self.first.scope,
            call.today,
            call.sandboxed,
        )?;
        Ok(Pair {
            first: self.first,
            second: self.second,
            registry,
            root: self.root,
        })
    }
}

/// The refusal of a record the engine cannot write back.
pub(super) fn unwritable(memory: &Memory) -> Outcome {
    refuse(&format!(
        "{}: its frontmatter cannot be written back; edit it by hand",
        memory.path.clone().unwrap_or_default().display()
    ))
}

/// Both records are readable and outside a read-only store.
pub(super) fn writable_records(store: Option<&Path>, both: [&Memory; 2]) -> Result<(), Outcome> {
    writable_records_with(store, both, |memory| {
        if let Some(error) = &memory.error {
            let path = memory.path.clone().unwrap_or_default();
            return Err(refuse(&format!("{}: {error}", path.display())));
        }
        Ok(())
    })
}

/// `writable_records` with the answer to an unreadable record given by `unreadable` (`Ok` when it is readable).
/// Each record is checked whole, as Python does: unreadable first, then the read-only store.
pub(super) fn writable_records_with(
    store: Option<&Path>,
    both: [&Memory; 2],
    unreadable: impl Fn(&Memory) -> Result<(), Outcome>,
) -> Result<(), Outcome> {
    for memory in both {
        unreadable(memory)?;
        let path = memory.path.as_deref().unwrap_or(Path::new(""));
        if in_read_only_store(store, &[path]) {
            return Err(read_only_refusal(memory.scope));
        }
    }
    Ok(())
}

/// What every pair command does after its writes: the refusal of a failed write, else the registry refresh, the
/// usage line of `command` and the printed `line`.
pub(super) fn finish(
    call: &Call,
    command: &str,
    pair: &Pair,
    written: Result<String, PairFailure>,
) -> Outcome {
    let line = match written {
        Ok(line) => line,
        Err(failure) => return refusal("", &failure.message),
    };
    if let (Some(root), true) = (&pair.root, pair.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str(command.to_owned())),
        ("scope", Json::Str(pair.first.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(format!("{line}\n"), String::new(), 0)
}

/// Whether Python's exception of this class is an `OSError` or a `ValueError` (`UnicodeDecodeError` is one).
pub(super) fn is_row_failure(name: &str) -> bool {
    matches!(
        name,
        "ValueError" | "UnicodeDecodeError" | "OSError" | "FileNotFoundError" | "PermissionError"
    )
}

pub(super) fn of_py(error: &PyError) -> PairFailure {
    PairFailure {
        message: error.message.clone(),
        raised: !is_row_failure(error.name),
    }
}

pub(super) fn of_update(error: &UpdateError) -> PairFailure {
    PairFailure {
        message: match error {
            UpdateError::Io(error) => oserror_text(error),
            other => other.to_string(),
        },
        raised: match error {
            UpdateError::Python(error) => !is_row_failure(error.name),
            UpdateError::Io(_) => false,
            UpdateError::OnlyPython(_) => true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{is_row_failure, of_py, of_update};
    use crate::memories::UpdateError;
    use crate::py::PyError;

    #[test]
    fn only_oserror_and_valueerror_make_a_row_failure() {
        for name in [
            "ValueError",
            "UnicodeDecodeError",
            "OSError",
            "FileNotFoundError",
            "PermissionError",
        ] {
            assert!(is_row_failure(name), "{name}");
        }
        assert!(!is_row_failure("YAMLError"));
        assert!(of_py(&PyError::new("YAMLError", "x")).raised);
        assert!(!of_py(&PyError::value("x")).raised);
        let io = UpdateError::Io(std::io::Error::other("x"));
        assert!(!of_update(&io).raised);
        assert!(of_update(&UpdateError::Python(PyError::new("YAMLError", "x"))).raised);
        assert!(of_update(&UpdateError::OnlyPython("x".to_owned())).raised);
    }
}
