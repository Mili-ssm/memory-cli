//! The texts of a `remember` call, in the order each scan reads them (`remember._remember_check_text`); the scans
//! themselves are `command::screen`.

use super::super::command::Outcome;
use super::super::command::screen::{Screened, screen_refusing as scan};
use crate::config::Env;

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

/// The scans of a call: the secret scan for both scopes, the terms of the list for a global one.
pub(super) fn screen(
    env: &Env,
    texts: &Texts,
    kind: &str,
    global: bool,
    approved: bool,
) -> Result<Screened, Outcome> {
    scan(
        env,
        (&texts.secret_texts(), &texts.term_texts()),
        kind,
        global,
        approved,
    )
}
