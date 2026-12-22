//! The page check (`check_rows`): the web session's rows against the pages they name. A row is kept only when its
//! item is known, its URL is one of the first few distinct ones, the page could be fetched and shares terms with the
//! item; every other row is dropped with its reason. The pages come from a [`PageFetcher`] and the whole check has a
//! deadline: once it is over, a page not yet fetched is `not checked` and nothing more is fetched.

use super::gate::WebInput;
use super::items::{Item, item_ids};
use super::page::{PageError, PageFetcher};
use super::text::{PAGE_CHARS, select_passages};
use super::url::port_problem;
use crate::py::json::value::PyValue;
use crate::py::{self, repr::repr_str};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// Why a page was not fetched after the deadline.
const OUT_OF_TIME: &str = "not checked: the page check ran out of time";

/// The passages of one item, over all its pages.
pub const ITEM_CHARS: usize = 12000;
/// `check_rows` considers at most this many rows per allowed URL.
pub const ROWS_PER_URL: usize = 4;

/// What a row says about its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stance {
    Supports,
    Contradicts,
}

/// Where the source comes from; only an official source or a paper can contradict a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Official,
    Paper,
    Other,
}

/// A row that passed: its item key, URL, stance, source kind and the passages of its page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub item: String,
    pub url: String,
    pub stance: Stance,
    pub source_kind: SourceKind,
    pub passages: Vec<String>,
}

/// A row that did not pass, as the web session gave it (or the note `N more rows`), and why.
#[derive(Debug, Clone, PartialEq)]
pub struct DroppedRow {
    pub row: PyValue,
    pub reason: String,
}

/// `Checked`: the entries, the pages fetched (URL and text, in the order fetched; only those that were usable) and
/// the dropped rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub(super) entries: Vec<Entry>,
    pub(super) pages: Vec<(String, String)>,
    pub(super) dropped: Vec<DroppedRow>,
}

impl Checked {
    /// The rows that passed.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The pages fetched and usable, in the order fetched.
    #[must_use]
    pub fn pages(&self) -> &[(String, String)] {
        &self.pages
    }

    /// The rows that did not pass, with their reasons.
    #[must_use]
    pub fn dropped(&self) -> &[DroppedRow] {
        &self.dropped
    }
}

/// A row that is well shaped: its fields as text and its stance and source kind known.
struct Shaped<'a> {
    item: &'a str,
    url: &'a str,
    stance: Stance,
    source_kind: SourceKind,
}

/// `_shape_problem`: the row as its parts, or why it has no shape.
fn shape(row: &PyValue) -> Result<Shaped<'_>, String> {
    if !matches!(row, PyValue::Dict(_)) {
        return Err("bad shape: not an object".to_owned());
    }
    let field = |key: &str| {
        row.get(key)
            .and_then(PyValue::as_text)
            .filter(|text| !py::strip(text).is_empty())
            .ok_or_else(|| format!("bad shape: {key} missing or not text"))
    };
    let (item, url) = (field("item")?, field("url")?);
    let (stance, source_kind) = (field("stance")?, field("source_kind")?);
    let quoted = |text: &str| {
        let mut out = String::new();
        repr_str(&mut out, text);
        out
    };
    let stance = match stance {
        "supports" => Stance::Supports,
        "contradicts" => Stance::Contradicts,
        other => return Err(format!("bad shape: unknown stance {}", quoted(other))),
    };
    let source_kind = match source_kind {
        "official" => SourceKind::Official,
        "paper" => SourceKind::Paper,
        "other" => SourceKind::Other,
        other => return Err(format!("bad shape: unknown source_kind {}", quoted(other))),
    };
    Ok(Shaped {
        item,
        url,
        stance,
        source_kind,
    })
}

type Items<'a> = &'a [(String, Item)];

fn known<'a>(items: Items<'a>, id: &str) -> Option<&'a Item> {
    items
        .iter()
        .find(|(known, _)| known == id)
        .map(|(_, item)| item)
}

/// `_allowed_urls`: the first `max_urls` distinct URLs of the rows that are well shaped and name a known item.
fn allowed_urls<'a>(rows: &'a [PyValue], items: Items<'_>, max_urls: usize) -> Vec<&'a str> {
    let mut allowed: Vec<&str> = Vec::new();
    for row in rows {
        if let Ok(shaped) = shape(row)
            && known(items, shaped.item).is_some()
            && !allowed.contains(&shaped.url)
            && allowed.len() < max_urls
        {
            allowed.push(shaped.url);
        }
    }
    allowed
}

/// `_RowCheck`: the state of one `check_rows` run.
struct RowCheck<'a, 'f> {
    items: Items<'a>,
    fetch: &'f mut dyn FnMut(&str, Instant) -> Result<String, PageError>,
    now: &'f dyn Fn() -> Instant,
    /// A URL whose port is not limited: the first hop of a host the owner named.
    any_port: &'f dyn Fn(&str) -> bool,
    until: Instant,
    allowed: Vec<&'a str>,
    entries: Vec<Entry>,
    dropped: Vec<DroppedRow>,
    /// URL to its page, or to why it is not usable (fetched once).
    fetched: HashMap<String, Result<String, String>>,
    fetch_order: Vec<String>,
    spent: HashMap<String, usize>,
    seen: HashSet<(String, String, u8)>,
}

impl RowCheck<'_, '_> {
    fn drop_row(&mut self, row: &PyValue, reason: impl Into<String>) {
        self.dropped.push(DroppedRow {
            row: row.clone(),
            reason: reason.into(),
        });
    }

    fn page(&mut self, url: &str) -> &Result<String, String> {
        if !self.fetched.contains_key(url) {
            let got = if (self.now)() >= self.until {
                Err(OUT_OF_TIME.to_owned())
            } else if let Some(why) = port_problem(url).filter(|_| !(self.any_port)(url)) {
                Err(PageError::Refused(why.to_owned()).reason())
            } else {
                (self.fetch)(url, self.until).map_err(|error| error.reason())
            };
            self.fetch_order.push(url.to_owned());
            self.fetched.insert(url.to_owned(), got);
        }
        &self.fetched[url]
    }

    fn keep(&mut self, row: &PyValue, shaped: &Shaped<'_>, item: &Item, page: &str) {
        let key = item.key().to_owned();
        let room = ITEM_CHARS.saturating_sub(self.spent.get(&key).copied().unwrap_or(0));
        let passages = select_passages(page, item.text(), PAGE_CHARS.min(room));
        if passages.is_empty() {
            self.drop_row(
                row,
                "no passage of the page shares terms with the item (or the item's budget is spent)",
            );
            return;
        }
        *self.spent.entry(key.clone()).or_insert(0) +=
            passages.iter().map(|p| p.chars().count()).sum::<usize>();
        self.entries.push(Entry {
            item: key,
            url: shaped.url.to_owned(),
            stance: shaped.stance,
            source_kind: shaped.source_kind,
            passages,
        });
    }

    fn add(&mut self, row: &PyValue) {
        let shaped = match shape(row) {
            Ok(shaped) => shaped,
            Err(reason) => return self.drop_row(row, reason),
        };
        let Some(item) = known(self.items, shaped.item) else {
            return self.drop_row(row, "unknown item id");
        };
        if !self.allowed.contains(&shaped.url) {
            return self.drop_row(row, "over the page limit");
        }
        let mark = (
            item.key().to_owned(),
            shaped.url.to_owned(),
            u8::from(shaped.stance == Stance::Contradicts),
        );
        if !self.seen.insert(mark) {
            return;
        }
        match self.page(shaped.url).clone() {
            Err(reason) => self.drop_row(row, reason),
            Ok(page) => self.keep(row, &shaped, item, &page),
        }
    }

    fn result(self) -> Checked {
        let mut fetched = self.fetched;
        let pages = self
            .fetch_order
            .into_iter()
            .filter_map(|url| match fetched.remove(&url) {
                Some(Ok(text)) => Some((url, text)),
                _ => None,
            })
            .collect();
        Checked {
            entries: self.entries,
            pages,
            dropped: self.dropped,
        }
    }
}

/// `check_rows`: the web session's rows (`item` is an id of the items `web` sent, see `item_ids`) to entries with the passages of
/// their page. Only the first `4 * max_urls` rows are considered and only the first `max_urls` distinct URLs among
/// them are fetched, each once, after all rows are checked for shape: a row of any other URL is dropped before any
/// fetch. A row whose page could not be fetched, or whose page shares no term with its item, is dropped with its
/// reason. A URL with a port other than 80 or 443 is refused. When `until` has passed, a page not yet fetched is
/// `not checked`, so its rows are dropped and nothing more is fetched.
#[must_use]
pub fn check_rows(
    rows: &[PyValue],
    web: &WebInput,
    fetcher: &PageFetcher<'_>,
    until: Instant,
    max_urls: usize,
) -> Checked {
    let mut fetch = |url: &str, until: Instant| fetcher.fetch(url, until);
    let any_port = |url: &str| fetcher.names_host(url);
    let items = item_ids(&web.items);
    check_waiving(
        rows,
        &items,
        &mut fetch,
        &Instant::now,
        &any_port,
        until,
        max_urls,
    )
}

/// `check_rows` over any fetch function and clock, no port waived: what the unit tests call.
#[cfg(test)]
fn check_with(
    rows: &[PyValue],
    items: Items<'_>,
    fetch: &mut dyn FnMut(&str, Instant) -> Result<String, PageError>,
    now: &dyn Fn() -> Instant,
    until: Instant,
    max_urls: usize,
) -> Checked {
    check_waiving(rows, items, fetch, now, &|_| false, until, max_urls)
}

fn check_waiving(
    rows: &[PyValue],
    items: Items<'_>,
    fetch: &mut dyn FnMut(&str, Instant) -> Result<String, PageError>,
    now: &dyn Fn() -> Instant,
    any_port: &dyn Fn(&str) -> bool,
    until: Instant,
    max_urls: usize,
) -> Checked {
    let mut dropped = Vec::new();
    let limit = ROWS_PER_URL.saturating_mul(max_urls);
    let rows = if rows.len() > limit {
        dropped.push(DroppedRow {
            row: PyValue::Str(format!("{} more rows", rows.len() - limit)),
            reason: "over the row limit".to_owned(),
        });
        &rows[..limit]
    } else {
        rows
    };
    let mut check = RowCheck {
        items,
        fetch,
        now,
        any_port,
        until,
        allowed: allowed_urls(rows, items, max_urls),
        entries: Vec::new(),
        dropped,
        fetched: HashMap::new(),
        fetch_order: Vec::new(),
        spent: HashMap::new(),
        seen: HashSet::new(),
    };
    for row in rows {
        check.add(row);
    }
    check.result()
}

#[cfg(test)]
mod tests;
