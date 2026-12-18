//! The children of one container, for the writers that walk a value with an explicit stack of [`Frame`]s instead of
//! recursion: the depth a value may have then costs heap, never stack, whatever the size of a frame in a build.

use super::super::value::PyValue;

/// The children of one non-empty list or dict, in the order a writer visits them.
pub(in crate::py::json) struct Frame<'a> {
    items: Items<'a>,
    started: bool,
    close: char,
}

enum Items<'a> {
    List(std::slice::Iter<'a, PyValue>),
    Pairs(std::slice::Iter<'a, (String, PyValue)>),
    Sorted(std::vec::IntoIter<&'a (String, PyValue)>),
}

/// One child: its key when the container is a dict, and whether it is the first.
pub(in crate::py::json) struct Step<'a> {
    pub(in crate::py::json) first: bool,
    pub(in crate::py::json) key: Option<&'a str>,
    pub(in crate::py::json) value: &'a PyValue,
}

impl<'a> Frame<'a> {
    pub(in crate::py::json) fn list(items: &'a [PyValue]) -> Self {
        Self::of(Items::List(items.iter()), ']')
    }

    pub(in crate::py::json) fn pairs(pairs: &'a [(String, PyValue)]) -> Self {
        Self::of(Items::Pairs(pairs.iter()), '}')
    }

    /// A dict whose pairs the caller has ordered.
    pub(in crate::py::json) fn sorted_pairs(pairs: Vec<&'a (String, PyValue)>) -> Self {
        Self::of(Items::Sorted(pairs.into_iter()), '}')
    }

    fn of(items: Items<'a>, close: char) -> Self {
        Self {
            items,
            started: false,
            close,
        }
    }

    /// The closing mark of the container.
    pub(in crate::py::json) fn close(&self) -> char {
        self.close
    }

    pub(in crate::py::json) fn next_step(&mut self) -> Option<Step<'a>> {
        let (key, value) = match &mut self.items {
            Items::List(items) => (None, items.next()?),
            Items::Pairs(pairs) => {
                let (key, value) = pairs.next()?;
                (Some(key.as_str()), value)
            }
            Items::Sorted(pairs) => {
                let (key, value) = pairs.next()?;
                (Some(key.as_str()), value)
            }
        };
        let first = !std::mem::replace(&mut self.started, true);
        Some(Step { first, key, value })
    }
}
