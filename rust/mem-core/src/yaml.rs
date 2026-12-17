//! YAML frontmatter loading with PyYAML's results: the Rust twin of `memory_cli/core/yaml_load.py` (the `Safe`
//! profile, `CSafeLoader`) and of `notes.note.HubLoader` (the `Hub` profile).
//!
//! Parser choice: `saphyr-parser` 0.4 (YAML 1.2 syntax, the parser under `saphyr` and `serde-saphyr`). It hands out
//! raw scalar text with its style (plain or quoted) and the explicit tag, which is what YAML 1.1 resolution needs.
//! `serde-saphyr` and `saphyr` resolve scalars by the 1.2 core schema (`yes` is a string, `010` is 10) before the
//! caller sees them, so the 1.1 types PyYAML gives could not be rebuilt on top. This module is a tree builder over
//! the parser's events plus PyYAML's resolver table and constructors (`scalar`); it
//! parses no YAML itself. Beyond that, a few pre-checks reproduce libyaml reader and scanner rules the 1.2 parser
//! lacks (`check_readable`, `check_tab_indentation`); the tab check rebuilds scanner state from event spans.
//!
//! Known divergences from PyYAML (`tests/parity/test_yaml_load.py` pins what is shared):
//! - the syntax is YAML 1.2, so rare 1.1-only or 1.2-only constructs can differ (the differential tests list them);
//! - explicit tags other than `!!str`, `!!int`, `!!float`, `!!bool`, `!!null`, `!!timestamp`, `!!seq` and `!!map` are
//!   errors (PyYAML also builds sets, ordered maps and bytes from `!!set`, `!!omap`, `!!pairs` and `!!binary`);
//! - libyaml's reader rules are applied by hand before parsing: control characters and U+FFFE/U+FFFF are errors, NEL
//!   becomes LF as in libyaml, and U+2028 and U+2029 are errors (libyaml breaks the line at them outside quotes only);
//!   a tab that starts a block line is an error as in libyaml, except inside flow collections and quoted or block
//!   scalars (decided from the parser's spans, so a few odd layouts may still differ);
//! - degenerate texts found by the noise test, where the 1.2 parser accepts or refuses what libyaml does not: an empty
//!   key written as a bare `:` (`: a`, `[:]`, `{:}`); a tab after `-` or `:`; a `#` glued to a closing quote or
//!   bracket (`[]#`); `-` or `?` alone inside a flow collection; `...` alone; anchor names with punctuation or a
//!   bare `!` tag; a block scalar header followed by an unindented line; a quoted scalar continued on an
//!   unindented line (libyaml accepts it, the 1.2 parser refuses). No record the engine writes has these;
//! - merge keys follow PyYAML 6.0.3, including its deduplication by the identity of the key string, which in `CPython`
//!   joins every one-character key; a recursive alias is an error.

mod canonical;
mod emit;
mod libyaml_error;
pub mod python;
mod scalar;

use crate::py::dates::epoch_day;
use saphyr_parser::{Event, Parser, ScalarStyle, Span, Tag};
use scalar::Kind;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

pub use canonical::to_json;
pub use emit::{Layout, dump};
pub use libyaml_error::{pyyaml_error, pyyaml_load_error, pyyaml_problem};

/// Which PyYAML loader to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// `yaml_load.safe_load`: every YAML 1.1 implicit type, dates included; the last of duplicate keys wins.
    Safe,
    /// `notes.note.load_yaml`: no timestamps or bools (`yes` and `2026-11-17` stay strings), duplicate keys are errors.
    Hub,
}

/// A loaded value, shaped like the Python object PyYAML builds.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// Decimal digits with an optional `-`: Python integers have no bound.
    Int(String),
    Float(f64),
    Str(String),
    /// `YYYY-MM-DD`.
    Date(String),
    /// `YYYY-MM-DDTHH:MM:SS.ffffff` and the UTC offset in seconds (`None` for a naive time).
    DateTime {
        text: String,
        offset: Option<i64>,
    },
    List(Vec<Value>),
    /// Pairs in insertion order, keys unique by Python's equality.
    Map(Vec<(Value, Value)>),
}

/// A parse or construction failure; the text is for people, the tests compare only that one happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String, Option<usize>, bool);

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Error(message.into(), None, false)
    }

    fn at(line: usize, message: impl Into<String>) -> Self {
        Error(message.into(), Some(line), false)
    }

    /// The 0-based line of the text where the problem was found, as PyYAML's `problem_mark.line`; `None` when the
    /// failure has no position (PyYAML's reader errors and most construction errors have none either).
    #[must_use]
    pub fn line(&self) -> Option<usize> {
        self.1
    }

    /// Whether the text failed on an explicit tag PyYAML builds a value from (`!!binary`, `!!set`, `!!omap`,
    /// `!!pairs`) and this loader does not: PyYAML loads that text, so the error is not what Python would say.
    #[must_use]
    pub fn is_tag_pyyaml_builds(&self) -> bool {
        self.2
    }

    /// A tag that is not an error in PyYAML but is here: [`Error::is_tag_pyyaml_builds`].
    fn unbuilt_tag(message: String, kind: &str) -> Self {
        Error(
            message,
            None,
            matches!(kind, "binary" | "set" | "omap" | "pairs"),
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A node before construction: PyYAML builds nodes first, resolves and constructs afterwards.
enum Node {
    Scalar {
        text: String,
        plain: bool,
        tag: Option<Tag>,
        /// 0-based line where the scalar starts.
        line: usize,
    },
    Seq {
        items: Vec<Rc<Node>>,
        tag: Option<Tag>,
    },
    Map {
        pairs: Vec<Pair>,
        tag: Option<Tag>,
    },
}

type Pair = (Rc<Node>, Rc<Node>);

/// A collection being read: its anchor, tag and, for a map, the key waiting for its value.
enum Frame {
    Seq {
        anchor: usize,
        tag: Option<Tag>,
        items: Vec<Rc<Node>>,
    },
    Map {
        anchor: usize,
        tag: Option<Tag>,
        pairs: Vec<Pair>,
        key: Option<Rc<Node>>,
    },
}

struct Builder {
    /// 1-based lines where a leading tab is content, not indentation (flow collections and quoted scalars).
    tab_lines: HashSet<usize>,
    /// Block scalar lines: a tab after at least one space of indentation is content, one at column 0 is not.
    block_scalar_lines: HashSet<usize>,
    /// For each open collection, the line a flow collection started on (`None` for a block collection).
    flow_starts: Vec<Option<usize>>,
    stack: Vec<Frame>,
    anchors: HashMap<usize, Rc<Node>>,
    /// Anchor names seen so far: the parser reuses a name silently, PyYAML refuses it.
    anchor_names: HashSet<String>,
    documents: Vec<Rc<Node>>,
}

impl Builder {
    /// PyYAML's composer refuses a second node with the same anchor name. The parser hands out numbered anchors
    /// only, so the name is read from the text at the node's start (an anchor after a tag on its own line is missed).
    fn register_anchor(&mut self, anchor: usize, span: Span, lines: &[&str]) -> Result<(), Error> {
        if anchor == 0 {
            return Ok(());
        }
        let name = lines
            .get(span.start.line().saturating_sub(1))
            .map(|line| line.chars().skip(span.start.col()).collect::<String>())
            .and_then(|rest| anchor_name(&rest));
        match name {
            Some(name) if !self.anchor_names.insert(name.clone()) => Err(Error::at(
                span.start.line().saturating_sub(1),
                format!("found duplicate anchor {name:?}"),
            )),
            _ => Ok(()),
        }
    }

    fn finish(&mut self, anchor: usize, node: Node) {
        let node = Rc::new(node);
        if anchor != 0 {
            self.anchors.insert(anchor, Rc::clone(&node));
        }
        self.add(node);
    }

    fn add(&mut self, node: Rc<Node>) {
        match self.stack.last_mut() {
            None => self.documents.push(node),
            Some(Frame::Seq { items, .. }) => items.push(node),
            Some(Frame::Map { pairs, key, .. }) => match key.take() {
                Some(k) => pairs.push((k, node)),
                None => *key = Some(node),
            },
        }
    }

    fn event(&mut self, event: Event<'_>, span: Span, lines: &[&str]) -> Result<(), Error> {
        match event {
            Event::Scalar(text, style, anchor, tag) => {
                self.register_anchor(anchor, span, lines)?;
                let continuation = span.start.line() + 1..=span.end.line();
                match style {
                    ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
                        self.tab_lines.extend(continuation);
                    }
                    ScalarStyle::Literal | ScalarStyle::Folded => {
                        self.block_scalar_lines.extend(continuation);
                    }
                    ScalarStyle::Plain => {}
                }
                let node = Node::Scalar {
                    text: text.into_owned(),
                    plain: style == ScalarStyle::Plain,
                    tag: tag.map(std::borrow::Cow::into_owned),
                    line: span.start.line().saturating_sub(1),
                };
                self.finish(anchor, node);
            }
            Event::Alias(id) => {
                let node = self.anchors.get(&id).ok_or_else(|| {
                    Error::new("an alias to an anchor that is not complete (recursive)")
                })?;
                let node = Rc::clone(node);
                self.add(node);
            }
            Event::SequenceStart(anchor, tag) => {
                self.register_anchor(anchor, span, lines)?;
                self.flow_starts
                    .push(starts_flow(lines, span).then(|| span.start.line()));
                self.stack.push(Frame::Seq {
                    anchor,
                    tag: tag.map(std::borrow::Cow::into_owned),
                    items: Vec::new(),
                });
            }
            Event::MappingStart(anchor, tag) => {
                self.register_anchor(anchor, span, lines)?;
                self.flow_starts
                    .push(starts_flow(lines, span).then(|| span.start.line()));
                self.stack.push(Frame::Map {
                    anchor,
                    tag: tag.map(std::borrow::Cow::into_owned),
                    pairs: Vec::new(),
                    key: None,
                });
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some(Some(start)) = self.flow_starts.pop() {
                    self.tab_lines.extend(start + 1..=span.start.line());
                }
                match self.stack.pop() {
                    Some(Frame::Seq { anchor, tag, items }) => {
                        self.finish(anchor, Node::Seq { items, tag });
                    }
                    Some(Frame::Map {
                        anchor, tag, pairs, ..
                    }) => self.finish(anchor, Node::Map { pairs, tag }),
                    None => return Err(Error::new("unbalanced collection end")),
                }
            }
            Event::Nothing
            | Event::StreamStart
            | Event::StreamEnd
            | Event::DocumentStart(_)
            | Event::DocumentEnd => {}
        }
        Ok(())
    }
}

/// The anchor name in `rest`, the text from a node's start: `&name`, perhaps after a tag.
fn anchor_name(rest: &str) -> Option<String> {
    let token = rest.split_whitespace().find(|t| !t.starts_with('!'))?;
    let name = token.strip_prefix('&')?;
    Some(
        name.chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .collect(),
    )
}

/// Whether the collection event at `span` opens with `[` or `{` (a flow collection).
fn starts_flow(lines: &[&str], span: Span) -> bool {
    // `Marker::col` counts characters, not bytes (pinned by `flow_after_multibyte_characters_may_hold_tabs`).
    lines
        .get(span.start.line().saturating_sub(1))
        .and_then(|line| line.chars().nth(span.start.col()))
        .is_some_and(|c| c == '[' || c == '{')
}

/// A parser failure with the line libyaml would report. A quoted scalar continued on an unindented line is the one
/// case where the parsers disagree on where the problem is: libyaml reads on and fails at the end of the text. The
/// same holds for a tab that begins a continuation line.
fn scan_error(error: &saphyr_parser::ScanError, text: &str) -> Error {
    let marker = error.marker().line().saturating_sub(1);
    let line = if error.info().contains("in quoted scalar") {
        text.matches('\n').count()
    } else if error.info().contains("found a tab") {
        // The parser reports where the scalar started; libyaml reports the line that begins with the tab.
        text.lines()
            .enumerate()
            .skip(marker + 1)
            .find(|(_, line)| line.trim_start_matches(' ').starts_with('\t'))
            .map_or(marker, |(index, _)| index)
    } else {
        marker
    };
    Error::at(line, error.to_string())
}

/// libyaml's reader: what it refuses, or reads as a line break where the 1.2 parser would not.
fn check_readable(text: &str) -> Result<(), Error> {
    let refused = |c: char| {
        matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
            || matches!(c, '\u{fffe}' | '\u{ffff}' | '\u{2028}' | '\u{2029}')
    };
    match text.chars().find(|&c| refused(c)) {
        Some(c) => Err(Error::new(format!("unacceptable character {c:?}"))),
        None => Ok(()),
    }
}

/// libyaml refuses a tab where block indentation is expected; the 1.2 parser accepts it.
fn check_tab_indentation(lines: &[&str], builder: &Builder) -> Result<(), Error> {
    for (index, line) in lines.iter().enumerate() {
        let line_number = index + 1;
        let indent = line.len() - line.trim_start_matches(' ').len();
        if !line[indent..].starts_with('\t') || builder.tab_lines.contains(&line_number) {
            continue;
        }
        if indent > 0 && builder.block_scalar_lines.contains(&line_number) {
            continue;
        }
        return Err(Error::at(
            index,
            format!("found a tab that cannot start any token at line {line_number}"),
        ));
    }
    Ok(())
}

/// The nodes of `text`: none for an empty stream, otherwise exactly one document.
fn compose(text: &str) -> Result<Option<Rc<Node>>, Error> {
    // libyaml reads NEL as a line break and normalizes it to LF; the 1.2 parser would keep it as a character.
    let text = text.replace('\u{85}', "\n");
    let text = text.as_str();
    check_readable(text)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut builder = Builder {
        tab_lines: HashSet::new(),
        block_scalar_lines: HashSet::new(),
        flow_starts: Vec::new(),
        stack: Vec::new(),
        anchors: HashMap::new(),
        anchor_names: HashSet::new(),
        documents: Vec::new(),
    };
    for item in Parser::new_from_str(text) {
        let (event, span) = item.map_err(|e| scan_error(&e, text))?;
        builder.event(event, span, &lines)?;
    }
    check_tab_indentation(&lines, &builder)?;
    if builder.documents.len() > 1 {
        return Err(Error::new("expected a single document in the stream"));
    }
    Ok(builder.documents.pop())
}

const CORE_TAG: &str = "tag:yaml.org,2002:";

/// The type an explicit tag asks for; the non-specific `!` and no tag mean "resolve it".
fn explicit_kind(tag: Option<&Tag>) -> Result<Option<&str>, Error> {
    match tag {
        None => Ok(None),
        Some(t) if t.handle == "!" && t.suffix.is_empty() => Ok(None),
        Some(t) if t.handle == CORE_TAG => Ok(Some(t.suffix.as_str())),
        Some(t) => Err(Error::new(format!(
            "could not determine a constructor for the tag {t}"
        ))),
    }
}

/// Whether `key` is a `<<` merge key: a plain scalar the resolver typed as merge.
fn is_merge_key(key: &Node) -> bool {
    matches!(key, Node::Scalar { text, plain: true, tag, .. } if text == "<<" && explicit_kind(tag.as_ref()).is_ok_and(|k| k.is_none()))
}

/// What PyYAML compares to decide a merged pair is already there: the identity of the key's string, which
/// `CPython` shares between every one-character (Latin-1) string.
#[derive(PartialEq, Eq)]
enum KeyIdentity {
    Interned(String),
    Node(*const Node),
}

fn key_identity(key: &Rc<Node>) -> KeyIdentity {
    if let Node::Scalar { text, .. } = &**key {
        let mut chars = text.chars();
        let first = chars.next();
        if chars.next().is_none() && first.is_none_or(|c| u32::from(c) < 256) {
            return KeyIdentity::Interned(text.clone());
        }
    }
    KeyIdentity::Node(Rc::as_ptr(key))
}

/// `SafeConstructor.flatten_mapping`: the pairs of a mapping node with its `<<` merges in front.
fn flatten(pairs: &[Pair]) -> Result<Vec<Pair>, Error> {
    let mut merged: Vec<Pair> = Vec::new();
    let mut seen: Vec<KeyIdentity> = Vec::new();
    let mut own: Vec<Pair> = Vec::new();
    for (key, value) in pairs {
        if !is_merge_key(key) {
            own.push((Rc::clone(key), Rc::clone(value)));
            continue;
        }
        let sources: Vec<&Rc<Node>> = match &**value {
            Node::Map { .. } => vec![value],
            Node::Seq { items, .. } => items.iter().collect(),
            Node::Scalar { .. } => {
                return Err(Error::new(
                    "expected a mapping or list of mappings for merging",
                ));
            }
        };
        for source in sources {
            let Node::Map { pairs: inner, .. } = &**source else {
                return Err(Error::new("expected a mapping for merging"));
            };
            for pair in flatten(inner)? {
                let id = key_identity(&pair.0);
                if !seen.contains(&id) {
                    seen.push(id);
                    merged.push(pair);
                }
            }
        }
    }
    merged.extend(own);
    Ok(merged)
}

/// Python's `==` between two hashable values, which is what makes dict keys collide: `1`, `1.0` and `True` are one
/// key, and PyYAML's single NaN object is one key too.
#[allow(clippy::float_cmp, reason = "Python compares floats exactly")]
pub(crate) fn same_key(a: &Value, b: &Value) -> bool {
    fn integer(v: &Value) -> Option<String> {
        match v {
            Value::Bool(b) => Some(u8::from(*b).to_string()),
            Value::Int(s) => Some(s.clone()),
            Value::Float(f) if f.is_finite() && f.fract() == 0.0 => {
                let text = format!("{f:.0}");
                Some(if text == "-0" { "0".to_owned() } else { text })
            }
            _ => None,
        }
    }
    match (a, b) {
        (
            Value::DateTime {
                text: tx,
                offset: ox,
            },
            Value::DateTime {
                text: ty,
                offset: oy,
            },
        ) => match (ox, oy) {
            (None, None) => tx == ty,
            (Some(ox), Some(oy)) => instant(tx, *ox) == instant(ty, *oy),
            _ => false,
        },
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Float(f), _) | (_, Value::Float(f)) if !f.is_finite() || f.fract() != 0.0 => false,
        _ => match (integer(a), integer(b)) {
            (Some(x), Some(y)) => x == y,
            (None, None) => a == b,
            _ => false,
        },
    }
}

/// The UTC instant of a canonical datetime text, as (days since 1970-01-01, microseconds in the day): Python compares
/// aware datetimes by instant, so keys with one instant collide.
fn instant(text: &str, offset: i64) -> (i64, i64) {
    let field = |from: usize, to: usize| {
        text[from..to]
            .parse::<i64>()
            .expect("a canonical datetime text")
    };
    let (year, month, day) = (field(0, 4), field(5, 7), field(8, 10));
    let days = epoch_day(year, month, day).expect("a canonical datetime text");
    let seconds = field(11, 13) * 3600 + field(14, 16) * 60 + field(17, 19) - offset;
    let micros = seconds * 1_000_000 + field(20, 26);
    (
        days + micros.div_euclid(86_400_000_000),
        micros.rem_euclid(86_400_000_000),
    )
}

struct Constructor {
    profile: Profile,
}

impl Constructor {
    fn value(&self, node: &Node) -> Result<Value, Error> {
        match node {
            Node::Scalar {
                text, plain, tag, ..
            } => self.scalar(text, *plain, tag.as_ref()),
            Node::Seq { items, tag } => {
                Self::expect_collection(tag.as_ref(), "seq")?;
                items
                    .iter()
                    .map(|item| self.value(item))
                    .collect::<Result<_, _>>()
                    .map(Value::List)
            }
            Node::Map { pairs, tag } => {
                Self::expect_collection(tag.as_ref(), "map")?;
                self.mapping(pairs)
            }
        }
    }

    fn expect_collection(tag: Option<&Tag>, wanted: &str) -> Result<(), Error> {
        match explicit_kind(tag)? {
            None => Ok(()),
            Some(kind) if kind == wanted => Ok(()),
            Some(kind) => Err(Error::unbuilt_tag(
                format!("a {wanted} cannot take the tag !!{kind}"),
                kind,
            )),
        }
    }

    fn scalar(&self, text: &str, plain: bool, tag: Option<&Tag>) -> Result<Value, Error> {
        let kind = match explicit_kind(tag)? {
            Some("str") => Kind::Str,
            Some("int") => Kind::Int,
            Some("float") => Kind::Float,
            Some("bool") => Kind::Bool,
            Some("null") => Kind::Null,
            Some("timestamp") => Kind::Timestamp,
            Some(other) => {
                return Err(Error::unbuilt_tag(
                    format!("unsupported tag !!{other} on a scalar"),
                    other,
                ));
            }
            None if plain && tag.is_none() => scalar::resolve(text, self.profile),
            None => Kind::Str,
        };
        scalar::construct(kind, text)
    }

    /// A mapping key: PyYAML turns the `=` key into the string `=` while flattening, any other scalar is built as usual.
    fn key(&self, node: &Node) -> Result<Value, Error> {
        if let Node::Scalar {
            text,
            plain: true,
            tag: None,
            ..
        } = node
            && scalar::resolve(text, self.profile) == Kind::Value
        {
            return Ok(Value::Str(text.clone()));
        }
        self.value(node)
    }

    fn mapping(&self, pairs: &[Pair]) -> Result<Value, Error> {
        let mut out: Vec<(Value, Value)> = Vec::new();
        for (key_node, value_node) in flatten(pairs)? {
            let key = self.key(&key_node)?;
            let key_line = match &*key_node {
                Node::Scalar { line, .. } => Some(*line),
                _ => None,
            };
            if matches!(key, Value::List(_) | Value::Map(_)) {
                return Err(Error::new("found unhashable key"));
            }
            let value = self.value(&value_node)?;
            match out
                .iter_mut()
                .find(|(existing, _)| same_key(existing, &key))
            {
                Some(_) if self.profile == Profile::Hub => {
                    let message = format!("found duplicate key {}", python::repr(&key));
                    return Err(
                        key_line.map_or_else(|| Error::new(&message), |l| Error::at(l, &message))
                    );
                }
                Some(slot) => slot.1 = value,
                None => out.push((key, value)),
            }
        }
        Ok(Value::Map(out))
    }
}

/// Loads the YAML text of a frontmatter block (`Parts::head`): `Null` for an empty or comment-only text.
///
/// # Errors
/// When the text is not valid YAML, holds several documents, or PyYAML would refuse to construct it.
pub fn load(text: &str, profile: Profile) -> Result<Value, Error> {
    match compose(text)? {
        None => Ok(Value::Null),
        Some(root) => Constructor { profile }.value(&root),
    }
}

#[cfg(test)]
mod tests {
    use super::{Profile, Value, load};

    fn s(text: &str) -> Value {
        Value::Str(text.to_owned())
    }

    fn map(pairs: Vec<(&str, Value)>) -> Value {
        Value::Map(pairs.into_iter().map(|(k, v)| (s(k), v)).collect())
    }

    #[test]
    fn safe_resolves_yaml_1_1_types() {
        let loaded = load(
            "a: yes\nb: 010\nc: 2026-11-17\nd: ~\ne: 1e3\nf: '1'\n",
            Profile::Safe,
        )
        .expect("loads");
        assert_eq!(
            loaded,
            map(vec![
                ("a", Value::Bool(true)),
                ("b", Value::Int("8".into())),
                ("c", Value::Date("2026-11-17".into())),
                ("d", Value::Null),
                ("e", s("1e3")),
                ("f", s("1")),
            ])
        );
    }

    #[test]
    fn hub_keeps_bools_and_dates_as_strings_and_rejects_duplicate_keys() {
        let loaded = load("a: yes\nc: 2026-11-17\nn: 5\n", Profile::Hub).expect("loads");
        assert_eq!(
            loaded,
            map(vec![
                ("a", s("yes")),
                ("c", s("2026-11-17")),
                ("n", Value::Int("5".into()))
            ])
        );
        assert!(load("a: 1\na: 2\n", Profile::Hub).is_err());
        assert_eq!(
            load("a: 1\na: 2\n", Profile::Safe).expect("loads"),
            map(vec![("a", Value::Int("2".into()))])
        );
    }

    #[test]
    fn a_repeated_anchor_name_is_an_error_in_both_profiles() {
        for profile in [Profile::Safe, Profile::Hub] {
            assert!(load("a: &x 1\nb: &x 2\n", profile).is_err());
            assert!(load("a: &x [1]\nb: &x {c: 2}\n", profile).is_err());
            assert!(load("a: &x 1\nb: *x\nc: &y 2\n", profile).is_ok());
        }
    }

    #[test]
    fn an_impossible_date_is_an_error_in_safe_only() {
        assert!(load("d: 2026-02-30\n", Profile::Safe).is_err());
        assert!(load("d: 2026-02-03 25:00:00\n", Profile::Safe).is_err());
        assert!(load("d: 2026-02-30\n", Profile::Hub).is_ok());
    }

    #[test]
    fn empty_text_is_null_and_two_documents_are_an_error() {
        assert_eq!(load("", Profile::Safe), Ok(Value::Null));
        assert_eq!(load("# only a comment\n", Profile::Safe), Ok(Value::Null));
        assert!(load("---\na\n---\nb\n", Profile::Safe).is_err());
    }

    #[test]
    fn merge_keys_and_anchors() {
        let loaded =
            load("base: &b {x: 1}\nuse:\n  <<: *b\n  y: 2\n", Profile::Safe).expect("loads");
        let Value::Map(pairs) = loaded else {
            panic!("map")
        };
        assert_eq!(
            pairs[1].1,
            map(vec![
                ("x", Value::Int("1".into())),
                ("y", Value::Int("2".into()))
            ])
        );
        assert!(load("a: &a [*a]\n", Profile::Safe).is_err());
    }

    #[test]
    fn aware_datetimes_with_one_instant_are_one_key() {
        let same = load(
            "? 2026-01-01 01:00:00+01:00\n: a\n? 2026-01-01 00:00:00Z\n: b\n",
            Profile::Safe,
        );
        let Ok(Value::Map(pairs)) = same else {
            panic!("map")
        };
        assert_eq!(pairs.len(), 1);
        let naive = load(
            "? 2026-01-01 00:00:00Z\n: a\n? 2026-01-01 00:00:00\n: b\n",
            Profile::Safe,
        );
        let Ok(Value::Map(pairs)) = naive else {
            panic!("map")
        };
        assert_eq!(pairs.len(), 2);
    }

    #[test]
    fn flow_after_multibyte_characters_may_hold_tabs() {
        assert!(load("é\u{2713}: [1,\n\t2]\n", Profile::Safe).is_ok());
        assert!(load("\u{e9}: 1\n\u{e9}b:\n\tc: 1\n", Profile::Safe).is_err());
    }

    #[test]
    fn nel_is_a_line_break() {
        assert_eq!(
            load("a: \u{85}b: 2\n", Profile::Safe),
            load("a:\nb: 2\n", Profile::Safe)
        );
    }

    #[test]
    fn a_value_equal_to_one_collides_as_a_key() {
        let loaded = load("1: a\ntrue: b\n1.0: c\n", Profile::Safe).expect("loads");
        assert_eq!(loaded, Value::Map(vec![(Value::Int("1".into()), s("c"))]));
    }
}
