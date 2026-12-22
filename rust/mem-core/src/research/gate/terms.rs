//! The forbidden-terms list as the web gate needs it: three states, one loader, no other way to make one.
//!
//! `memories::scan::read_terms` answers `Ok([])` for a missing file and for a dangling symlink alike, which is right
//! for `mem remember` (a missing list is made on first use) but not for what leaves the machine: a list that exists
//! and cannot be read must never read as "no terms".

use crate::config::{self, Env};
use crate::memories::scan::{ListError, Term, read_terms};
use std::io::ErrorKind;
use std::path::Path;

const FORBIDDEN_TERMS: &str = "forbidden-terms";

/// What the loader found; see [`Terms::state`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    Readable(Vec<Term>),
    /// Nothing at the path (or no folder to look in): no terms were ever set.
    NoList,
    /// Something is there and cannot be used: a dangling link, a folder, no permission, bad encoding.
    Unreadable,
}

/// The state of the list, for the driver to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ListState {
    Readable,
    /// The gate lets text through unchecked against terms: the driver must say so.
    NoList,
    /// The gate refuses everything.
    Unreadable,
}

/// The forbidden terms, made only by [`load_terms`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms(Held);

impl Terms {
    pub fn state(&self) -> ListState {
        match self.0 {
            Held::Readable(_) => ListState::Readable,
            Held::NoList => ListState::NoList,
            Held::Unreadable => ListState::Unreadable,
        }
    }

    /// The terms; `None` when the list cannot be read.
    pub(super) fn list(&self) -> Option<&[Term]> {
        match &self.0 {
            Held::Readable(terms) => Some(terms),
            Held::NoList => Some(&[]),
            Held::Unreadable => None,
        }
    }
}

/// The list of the config folder of `env`, read once per run.
#[must_use]
pub fn load_terms(env: &Env) -> Terms {
    // `Env::get` reads a variable that is not UTF-8 as unset, which would send the lookup to another folder (or to
    // none): where the list lives is then unknown, so nothing may go out
    if ["HOME", "XDG_CONFIG_HOME", "LOCALAPPDATA"]
        .iter()
        .any(|name| env.is_unreadable(name))
    {
        return Terms(Held::Unreadable);
    }
    let held = match config::config_dir(env) {
        Some(base) => load_in(&base),
        None => Held::NoList,
    };
    Terms(held)
}

/// The list in the config folder `base`: a folder that is a link to nowhere is not a missing list.
fn load_in(base: &Path) -> Held {
    if std::fs::symlink_metadata(base).is_ok() && base.metadata().is_err() {
        return Held::Unreadable;
    }
    load_at(&base.join(FORBIDDEN_TERMS))
}

fn load_at(path: &Path) -> Held {
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Held::NoList;
        }
        Err(_) => return Held::Unreadable,
    }
    // a link that points nowhere: `read_terms` would call it a missing file
    if path.metadata().is_err() {
        return Held::Unreadable;
    }
    match read_terms(path) {
        Ok(terms) => Held::Readable(terms),
        Err(ListError::Unreadable | ListError::Uncertain(_)) => Held::Unreadable,
    }
}
