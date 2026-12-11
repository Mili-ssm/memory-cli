//! What a text must clear before a write (`remember._remember_check_text`, `marks._reason_allowed`, `common._refuse_secret`,
//! `common._check_terms`): no secret in any text, no forbidden term in the list of the owner's configuration.
//!
//! A text that is clean is the only answer [`screen`] gives: a hit, an unreadable list or a text the scans cannot
//! vouch for goes to Python, which prints the refusal. [`screen_refusing`] words a hit as Python does, for a command
//! that has ported its refusals. The one thing Python does on the way is to make the list
//! when there is none; [`Screened::make_list`] says so and the command does it after its last decision to defer.

use super::{Outcome, defer, done};
use crate::config::{self, Env};
use crate::memories::scan::{ListError, read_terms, secret_in, term_hits};
use std::path::PathBuf;

const FORBIDDEN_TERMS: &str = "forbidden-terms";
const TERMS_HEADER: &str = "# Terms that must not reach the global scope, one per line; matching ignores case and accents.\n\
# A plain line is a hard term: the write is refused. \"soft: <term>\" or \"soft[<kind>]: <term>\" is a soft term: the owner must approve the write.\n\
# Manage the list with: mem terms list | add | remove.\n";

/// Makes the list at `path` with its header, and its folders (`terms.ensure_terms_file` once it knows the list is not
/// there); `create_new` keeps a list another process made in between.
///
/// # Errors
/// The I/O error of the folder or the file.
pub fn make_terms_list(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, TERMS_HEADER.as_bytes()))
}

/// A clean call, and the list to make before the write when the global scope had none.
pub struct Screened {
    list_to_make: Option<PathBuf>,
}

impl Screened {
    /// Makes the list with its header, as `ensure_terms_file` does before it reads it. `Err` when it cannot be
    /// made: nothing has been written then, and Python tells the owner why.
    ///
    /// # Errors
    /// [`Outcome::Defer`] when the list cannot be made.
    pub fn make_list(&self) -> Result<(), Outcome> {
        let Some(path) = &self.list_to_make else {
            return Ok(());
        };
        let made = make_terms_list(path).is_ok();
        if made {
            Ok(())
        } else {
            defer("a forbidden-terms list that cannot be made")
        }
    }
}

/// Why a call is not clean: Python's refusal worded (the message on standard error and the exit code), or a case
/// this port cannot judge.
enum Stop {
    Refused { message: String, code: i32 },
    Unjudged(&'static str),
}

fn scans(
    env: &Env,
    (secret_texts, term_texts): (&[&str], &[&str]),
    kind: &str,
    global: bool,
    approved: bool,
) -> Result<Screened, Stop> {
    if let Some(name) = secret_in(secret_texts) {
        return Err(Stop::Refused {
            message: format!(
                "mem: the text looks like it contains a secret ({name}); nothing was written.\n"
            ),
            code: 4,
        });
    }
    if !global {
        return Ok(Screened { list_to_make: None });
    }
    let Some(path) = config::config_dir(env).map(|base| base.join(FORBIDDEN_TERMS)) else {
        return Err(Stop::Unjudged("no place for the forbidden-terms list"));
    };
    let terms = match read_terms(&path) {
        Ok(terms) => terms,
        Err(ListError::Unreadable) => {
            return Err(Stop::Unjudged("a forbidden-terms list that cannot be read"));
        }
        Err(ListError::Uncertain(why)) => return Err(Stop::Unjudged(why.0)),
    };
    let Ok(hits) = term_hits(term_texts, &terms, Some(kind)) else {
        return Err(Stop::Unjudged(
            "a text whose Unicode tables may differ for the forbidden terms",
        ));
    };
    if let Some(hard) = hits.iter().find(|term| !term.soft) {
        return Err(Stop::Refused {
            message: format!(
                "mem: the text contains a forbidden term (line {} of the forbidden-terms list); nothing was written.\n",
                hard.line
            ),
            code: 4,
        });
    }
    if let (Some(soft), false) = (hits.first(), approved) {
        return Err(Stop::Refused {
            message: format!(
                "mem: the text mentions \"{}\" (a soft term): ask the owner whether this may be written to the global scope; if they agree, repeat with --owner-approved.\n",
                soft.text
            ),
            code: 5,
        });
    }
    // `read_terms` answers an empty list for a list that is not there (or whose folder is a file)
    let missing = std::fs::metadata(&path).is_err();
    Ok(Screened {
        list_to_make: missing.then_some(path),
    })
}

/// The scans of a call: the secret scan of `secret_texts` for both scopes, the terms of the list over
/// `term_texts` for a global one. A soft term passes when the owner approved the write.
///
/// # Errors
/// [`Outcome::Defer`] for a text the scans refuse or cannot vouch for, or a list that cannot be read.
pub fn screen(
    env: &Env,
    texts: (&[&str], &[&str]),
    kind: &str,
    global: bool,
    approved: bool,
) -> Result<Screened, Outcome> {
    scans(env, texts, kind, global, approved).map_err(|stop| match stop {
        Stop::Refused { .. } => Outcome::Defer("a text the scans refuse".to_owned()),
        Stop::Unjudged(why) => Outcome::Defer(why.to_owned()),
    })
}

/// [`screen`], with a refusal answered as Python words it (`common._refuse_secret`, `common._check_terms`): the
/// message and the exit code 4 (a secret, a hard term) or 5 (a soft term the owner has not approved). What the
/// scans cannot judge is still a `Defer`.
///
/// # Errors
/// The refusal as [`Outcome::Done`], or [`Outcome::Defer`] for what this port cannot judge.
pub fn screen_refusing(
    env: &Env,
    texts: (&[&str], &[&str]),
    kind: &str,
    global: bool,
    approved: bool,
) -> Result<Screened, Outcome> {
    scans(env, texts, kind, global, approved).map_err(|stop| match stop {
        Stop::Refused { message, code } => done(String::new(), message, code),
        Stop::Unjudged(why) => Outcome::Defer(why.to_owned()),
    })
}
