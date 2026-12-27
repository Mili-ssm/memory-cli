//! `syntheses/project.py` `load_each`: the parts of the project syntheses that load, and the message of each file
//! that does not. Reads files only, never git.

use super::plan;
use super::{FOLDER, NAMES, file_text};
use crate::files;
use crate::frontmatter;
use crate::notes::synthesis::{handle_of, headings};
use crate::py;
use crate::yaml::{self, Profile, Value};
use std::path::Path;

/// A part that loaded.
pub(super) struct Part {
    pub handle: String,
    pub heading: String,
    /// 1-based line of the heading.
    pub line: usize,
    pub paths: Vec<String>,
    pub commit: Option<String>,
    /// The text between the heading and the stamp, without the blank lines around it.
    pub body: String,
    /// The stamp line as written.
    pub stamp: String,
}

/// The files that load (name, parts, in `NAMES` order) and those that do not (path under the memory folder, message).
#[derive(Default)]
pub(super) struct Loaded {
    pub found: Vec<(&'static str, Vec<Part>)>,
    pub broken: Vec<(String, String)>,
}

impl Loaded {
    pub(super) fn parts(&self, name: &str) -> Option<&[Part]> {
        self.found
            .iter()
            .find(|(found, _)| *found == name)
            .map(|(_, parts)| parts.as_slice())
    }
}

/// `load_each`.
pub(super) fn load_each(memory: &Path) -> Loaded {
    let mut loaded = Loaded::default();
    let folder = memory.join(FOLDER);
    if files::is_link(&folder) {
        return loaded;
    }
    for name in NAMES {
        let file = format!("{name}.md");
        let path = folder.join(&file);
        if !files::stat_raises(&path) && (!files::is_file(&path) || files::is_link(&path)) {
            continue;
        }
        match file_text(&path).and_then(|text| parse(&file, &text)) {
            Ok(parts) => loaded.found.push((name, parts)),
            Err(message) => loaded.broken.push((format!("{FOLDER}/{file}"), message)),
        }
    }
    loaded
}

/// `_check_frontmatter` and `_parse`: the parts, or why the file does not load.
fn parse(file: &str, text: &str) -> Result<Vec<Part>, String> {
    let Some(split) = frontmatter::split(text) else {
        return Err(format!("{file}: no valid frontmatter with a title"));
    };
    let meta = yaml::load(&split.head(), Profile::Safe)
        .map_err(|error| format!("{file}: its frontmatter cannot be read: {error}"))?;
    let titled = matches!(&meta, Value::Map(pairs)
        if pairs.iter().any(|(k, v)| matches!((k, v), (Value::Str(k), Value::Str(_)) if k == "title")));
    if !titled {
        return Err(format!("{file}: no valid frontmatter with a title"));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let first = text[..split.end()].matches('\n').count();
    let found = headings(&lines, first);
    let mut parts: Vec<Part> = Vec::new();
    for (n, (at, heading)) in found.iter().enumerate() {
        let end = found.get(n + 1).map_or(lines.len(), |(next, _)| *next);
        // `_parse_part`: each line without its trailing carriage returns
        let span: Vec<&str> = lines[at + 1..end]
            .iter()
            .map(|line| line.trim_end_matches('\r'))
            .collect();
        let at_last = span.iter().rposition(|line| !py::strip(line).is_empty());
        let last = at_last.map(|i| span[i]);
        let Some(stamp) = last.and_then(plan::parse_stamp) else {
            return Err(format!(
                "{file}: the part `{heading}` (line {}) does not end with a stamp",
                at + 1
            ));
        };
        let handle = handle_of(heading);
        if handle.is_empty() || parts.iter().any(|part| part.handle == handle) {
            return Err(format!(
                "{file}: the heading `{heading}` (line {}) has an empty or repeated handle",
                at + 1
            ));
        }
        parts.push(Part {
            handle,
            heading: (*heading).to_owned(),
            line: at + 1,
            paths: stamp.paths,
            commit: stamp.commit,
            body: span[..at_last.unwrap_or_default()]
                .join("\n")
                .trim_matches('\n')
                .to_owned(),
            stamp: last.unwrap_or_default().to_owned(),
        });
    }
    Ok(parts)
}
