//! The stacks of open elements of `_Text`, with the counts that let an end tag or a start tag skip a scan that cannot
//! find anything: Python walks the stack for every tag (quadratic on `"<span>" * n + "</b>" * n`), this port asks a
//! count first, and a walk that does happen only covers elements it then closes, so the total work stays linear.

use std::collections::HashMap;

/// Names of elements whose optional end tag a later start tag can imply (`_CLOSES_ON`), with the tags that do.
const IMPLIABLE: &[&str] = &[
    "p", "li", "dt", "dd", "tr", "td", "th", "option", "optgroup", "thead", "tbody", "tfoot",
];

/// Elements whose line breaks and spaces are kept.
const PREFORMATTED: &[&str] = &["pre", "textarea"];
/// An element that opens a new scope: an optional-end element outside it is not closed by what opens inside.
const SCOPE: &[&str] = &[
    "ul",
    "ol",
    "dl",
    "table",
    "select",
    "div",
    "body",
    "section",
    "article",
    "blockquote",
    "button",
];

/// A stack of names that finds the nearest one of a name, with a count per name to answer "is it open" at once.
#[derive(Default)]
pub(super) struct NameStack {
    names: Vec<String>,
    counts: HashMap<String, usize>,
}

impl NameStack {
    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub(super) fn push(&mut self, name: &str) {
        self.names.push(name.to_owned());
        *self.counts.entry(name.to_owned()).or_default() += 1;
    }

    /// Drop the nearest open `name` and everything above it.
    pub(super) fn close(&mut self, name: &str) {
        if self.counts.get(name).is_none_or(|count| *count == 0) {
            return;
        }
        while let Some(top) = self.names.pop() {
            if let Some(count) = self.counts.get_mut(&top) {
                *count -= 1;
            }
            if top == name {
                return;
            }
        }
    }
}

/// An open non-void element: its name and whether it hides its content.
struct Open {
    name: String,
    hides: bool,
}

/// The open non-void elements (`self.open`, `self.hidden`).
pub(super) struct OpenElements {
    stack: Vec<Open>,
    counts: HashMap<String, usize>,
    /// Open elements that hide their content.
    hidden: usize,
    /// Open `pre` and `textarea` elements.
    preformatted: usize,
    /// Per scope (the document, then each open `_SCOPE` element): how many elements of each `IMPLIABLE` name are open
    /// above the scope element, which is as far as an implied end looks.
    scopes: Vec<[usize; IMPLIABLE.len()]>,
}

impl Default for OpenElements {
    fn default() -> Self {
        Self {
            stack: Vec::new(),
            counts: HashMap::new(),
            hidden: 0,
            preformatted: 0,
            scopes: vec![[0; IMPLIABLE.len()]],
        }
    }
}

impl OpenElements {
    pub(super) fn hides(&self) -> bool {
        self.hidden > 0
    }

    pub(super) fn in_preformatted(&self) -> bool {
        self.preformatted > 0
    }

    pub(super) fn push(&mut self, name: &str, hides: bool) {
        *self.counts.entry(name.to_owned()).or_default() += 1;
        self.hidden += usize::from(hides);
        self.preformatted += usize::from(PREFORMATTED.contains(&name));
        if SCOPE.contains(&name) {
            self.scopes.push([0; IMPLIABLE.len()]);
        } else if let Some(at) = IMPLIABLE.iter().position(|n| *n == name) {
            self.top_scope()[at] += 1;
        }
        self.stack.push(Open {
            name: name.to_owned(),
            hides,
        });
    }

    fn top_scope(&mut self) -> &mut [usize; IMPLIABLE.len()] {
        self.scopes.last_mut().expect("the document scope stays")
    }

    /// Close the nearest open `name` and what it holds (hidden elements stop hiding).
    pub(super) fn close(&mut self, name: &str) {
        if self.counts.get(name).is_none_or(|count| *count == 0) {
            return;
        }
        while let Some(top) = self.stack.last() {
            let found = top.name == name;
            self.pop();
            if found {
                return;
            }
        }
    }

    /// Close the open elements whose optional end tag the start tag `tag` implies.
    pub(super) fn close_implied(&mut self, tag: &str, implies: impl Fn(&str, &str) -> bool) {
        while self.implied(tag, &implies) {
            let at = self
                .stack
                .iter()
                .rposition(|open| implies(&open.name, tag))
                .expect("an implied element is open in the scope");
            while self.stack.len() > at {
                self.pop();
            }
        }
    }

    /// Whether an open element in the current scope has its end implied by `tag`.
    fn implied(&self, tag: &str, implies: &impl Fn(&str, &str) -> bool) -> bool {
        let scope = self.scopes.last().expect("the document scope stays");
        IMPLIABLE
            .iter()
            .zip(scope)
            .any(|(name, count)| *count > 0 && implies(name, tag))
    }

    fn pop(&mut self) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        if let Some(count) = self.counts.get_mut(&open.name) {
            *count -= 1;
        }
        self.hidden -= usize::from(open.hides);
        self.preformatted -= usize::from(PREFORMATTED.contains(&open.name.as_str()));
        if SCOPE.contains(&open.name.as_str()) {
            self.scopes.pop();
        } else if let Some(at) = IMPLIABLE.iter().position(|n| *n == open.name) {
            self.top_scope()[at] -= 1;
        }
    }
}
