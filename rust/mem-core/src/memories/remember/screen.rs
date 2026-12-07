//! What a global write must clear before it is written (`remember._remember_check_text`, `common._refuse_secret`,
//! `common._check_terms`): no secret in any text, no forbidden term in the list of the owner's configuration.
//!
//! A text that is clean is the only answer this port gives: a hit, an unreadable list or a text the scans cannot
//! vouch for goes to Python, which prints the refusal. The one thing Python does on the way is to make the list
//! when there is none; [`Screened::make_list`] says so and the command does it after its last decision to defer.

use super::super::command::{Outcome, defer};
use super::super::scan::{ListError, read_terms, secret_in, term_hits};
use crate::config::{self, Env};
use std::path::PathBuf;

const FORBIDDEN_TERMS: &str = "forbidden-terms";
const TERMS_HEADER: &str = "# Terms that must not reach the global scope, one per line; matching ignores case and accents.\n\
# A plain line is a hard term: the write is refused. \"soft: <term>\" or \"soft[<kind>]: <term>\" is a soft term: the owner must approve the write.\n\
# Manage the list with: mem terms list | add | remove.\n";

/// The texts of a call, in the order each scan reads them.
pub(super) struct Texts<'a> {
    pub(super) claim: &'a str,
    pub(super) context: Option<&'a str>,
    pub(super) body: &'a str,
    pub(super) sources: &'a [&'a str],
    pub(super) slug: &'a str,
    pub(super) short: Option<&'a str>,
}

impl Texts<'_> {
    fn secret_texts(&self) -> Vec<&str> {
        let mut texts = vec![self.claim, self.context.unwrap_or(""), self.body];
        texts.extend(self.sources);
        texts.push(self.short.unwrap_or(""));
        texts
    }

    fn term_texts(&self) -> Vec<&str> {
        let mut texts = vec![self.claim, self.context.unwrap_or(""), self.body];
        texts.extend(self.sources);
        texts.extend([self.slug, self.short.unwrap_or("")]);
        texts
    }
}

/// A clean call, and the list to make before the write when the global scope had none.
pub(super) struct Screened {
    list_to_make: Option<PathBuf>,
}

impl Screened {
    /// Makes the list with its header, as `ensure_terms_file` does before it reads it. `Err` when it cannot be
    /// made: nothing has been written then, and Python tells the owner why.
    pub(super) fn make_list(&self) -> Result<(), Outcome> {
        let Some(path) = &self.list_to_make else {
            return Ok(());
        };
        let made = path
            .parent()
            .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
            && std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .and_then(|mut file| std::io::Write::write_all(&mut file, TERMS_HEADER.as_bytes()))
                .is_ok();
        if made {
            Ok(())
        } else {
            defer("a forbidden-terms list that cannot be made")
        }
    }
}

/// The scans of a call: the secret scan for both scopes, the terms of the list for a global one. A soft term
/// passes when the owner approved the write.
pub(super) fn screen(
    env: &Env,
    texts: &Texts,
    kind: &str,
    global: bool,
    approved: bool,
) -> Result<Screened, Outcome> {
    if secret_in(&texts.secret_texts()).is_some() {
        return defer("a text the secret scan refuses");
    }
    if !global {
        return Ok(Screened { list_to_make: None });
    }
    let Some(path) = config::config_dir(env).map(|base| base.join(FORBIDDEN_TERMS)) else {
        return defer("no place for the forbidden-terms list");
    };
    let terms = match read_terms(&path) {
        Ok(terms) => terms,
        Err(ListError::Unreadable) => return defer("a forbidden-terms list that cannot be read"),
        Err(ListError::Uncertain(why)) => return defer(why.0),
    };
    let Ok(hits) = term_hits(&texts.term_texts(), &terms, Some(kind)) else {
        return defer("a text whose Unicode tables may differ for the forbidden terms");
    };
    if hits.iter().any(|term| !term.soft) || (!hits.is_empty() && !approved) {
        return defer("a forbidden term the write is refused for");
    }
    // `read_terms` answers an empty list for a list that is not there (or whose folder is a file)
    let missing = std::fs::metadata(&path).is_err();
    Ok(Screened {
        list_to_make: missing.then_some(path),
    })
}
