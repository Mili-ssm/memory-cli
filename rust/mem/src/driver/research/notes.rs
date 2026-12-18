//! The knowledge notes a run contrasts with the web (`knowledge_notes`, `_frontmatter_field`, `contrast_notes`,
//! `without_experience`): which handles are real notes, what each claims, and where it comes from. A note is read
//! from its file only; the claim, scope and origin that decide what goes to the web are the ones the file holds.

use mem_core::frontmatter;
use mem_core::research::{Chosen, Note, Origin, Scope};
use mem_core::yaml::{self, Profile, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The most notes contrasted in one run.
pub(super) const MAX_NOTES: usize = 8;

/// `knowledge_notes`: the stem of each `knowledge/<folder>/<name>.md` (not `README.md`) to its path; a later path of
/// the sorted list wins a repeated stem.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "Python's `endswith('.md')`: `X.MD` is no note"
)]
pub(super) fn knowledge_notes(store: &Path) -> HashMap<String, PathBuf> {
    let mut found: Vec<(String, String, PathBuf)> = Vec::new();
    let folders = fs::read_dir(store.join("knowledge")).into_iter().flatten();
    for folder in folders.flatten() {
        let Ok(inside) = fs::read_dir(folder.path()) else {
            continue;
        };
        for file in inside.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.ends_with(".md") && name != "README.md" {
                found.push((
                    folder.file_name().to_string_lossy().into_owned(),
                    name,
                    file.path(),
                ));
            }
        }
    }
    found.sort();
    found
        .into_iter()
        .map(|(_, name, path)| (stem(&name), path))
        .collect()
}

/// `Path.stem` for a name that ends in `.md`.
fn stem(name: &str) -> String {
    if name.len() > 3 {
        name.strip_suffix(".md").unwrap_or(name).to_owned()
    } else {
        name.to_owned()
    }
}

/// `Path(raw.strip()).name.removesuffix(".md")`.
fn handle_of(raw: &str) -> String {
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let name = mem_core::py::strip(raw)
        .split(separators)
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or_default();
    name.strip_suffix(".md").unwrap_or(name).to_owned()
}

/// What a note file says in its frontmatter: the fields a run reads, as the loader gave them.
struct Front(Vec<(Value, Value)>);

impl Front {
    /// `_frontmatter_field`'s source: `None` when the file is unreadable or its frontmatter is not a mapping.
    fn read(path: &Path) -> Option<Self> {
        let text = fs::read(path)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())?;
        let text = text.replace("\r\n", "\n");
        let head = frontmatter::split(&text)?.head();
        match yaml::load(&head, Profile::Hub).ok()? {
            Value::Map(pairs) => Some(Self(pairs)),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find_map(|(name, value)| {
            matches!(name, Value::Str(text) if text == key).then_some(value)
        })
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Str(text)) => Some(text),
            _ => None,
        }
    }

    /// A note that names no scope is global (the store keeps knowledge there); any other value is not.
    fn scope(&self) -> Scope {
        match self.get("scope") {
            None => Scope::Global,
            Some(Value::Str(text)) => Scope::parse(text),
            Some(_) => Scope::NotGlobal,
        }
    }

    fn origin(&self) -> Origin {
        Origin::parse(self.text("origin").unwrap_or_default())
    }
}

/// `without_experience`: (handles kept, handles dropped): the memory step's choice never sends a note of origin
/// `experience`. A handle that is not a readable knowledge note stays, for [`contrast_notes`] to drop with its reason.
pub(super) fn without_experience(store: &Path, handles: &[String]) -> (Vec<String>, Vec<String>) {
    let known = knowledge_notes(store);
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for raw in handles {
        let front = known
            .get(&handle_of(raw))
            .and_then(|path| Front::read(path));
        if front.is_some_and(|front| front.origin() == Origin::Experience) {
            dropped.push(raw.clone());
        } else {
            kept.push(raw.clone());
        }
    }
    (kept, dropped)
}

/// `contrast_notes`: the knowledge notes among `handles` (with the scope and origin their files hold, and who chose
/// them), and the handles dropped with their reason.
pub(super) fn contrast_notes(
    store: &Path,
    handles: &[String],
    chosen: Chosen,
) -> (Vec<Note>, Vec<(String, String)>) {
    let known = knowledge_notes(store);
    let (mut notes, mut dropped): (Vec<Note>, Vec<(String, String)>) = (Vec::new(), Vec::new());
    for raw in handles {
        let handle = handle_of(raw);
        if notes.iter().any(|note| note.handle == handle) {
            continue;
        }
        let Some(path) = known.get(&handle) else {
            dropped.push((raw.clone(), "not a knowledge note of the store".to_owned()));
            continue;
        };
        let front = Front::read(path);
        let claim = front
            .as_ref()
            .and_then(|front| front.text("claim"))
            .filter(|claim| !mem_core::py::strip(claim).is_empty());
        let (Some(front), Some(claim)) = (front.as_ref(), claim) else {
            dropped.push((handle, "no claim".to_owned()));
            continue;
        };
        if notes.len() >= MAX_NOTES {
            dropped.push((handle, format!("over the {MAX_NOTES}-note limit")));
        } else {
            notes.push(Note {
                handle,
                claim: claim.to_owned(),
                scope: front.scope(),
                origin: front.origin(),
                chosen,
            });
        }
    }
    (notes, dropped)
}

#[cfg(test)]
mod tests {
    use super::{contrast_notes, handle_of, knowledge_notes, without_experience};
    use mem_core::research::{Chosen, Origin, Scope};

    fn note(origin: &str, scope: &str, claim: &str) -> String {
        format!("---\nclaim: {claim}\norigin: {origin}\n{scope}---\n\nbody\n")
    }

    #[test]
    fn a_handle_is_the_last_name_of_what_was_written_without_its_extension() {
        for (raw, handle) in [
            (" a.md ", "a"),
            ("knowledge/x/b.md", "b"),
            ("c/", "c"),
            ("", ""),
            ("a.b.md.md", "a.b.md"),
        ] {
            assert_eq!(handle_of(raw), handle, "{raw:?}");
        }
    }

    #[test]
    fn the_notes_come_with_the_scope_and_origin_their_files_hold() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("knowledge/topic");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text) in [
            ("plain.md", note("literature", "", "A claim")),
            ("mine.md", note("experience", "", "Mine")),
            (
                "project.md",
                note("literature", "scope: project\n", "Local"),
            ),
            ("blank.md", note("literature", "", "' '")),
            ("README.md", note("literature", "", "Readme")),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
        }
        assert_eq!(knowledge_notes(dir.path()).len(), 4);
        let handles: Vec<String> = ["plain", "mine", "project", "blank", "ghost", "plain.md"]
            .map(str::to_owned)
            .to_vec();
        let (notes, dropped) = contrast_notes(dir.path(), &handles, Chosen::ByOwner);
        let got: Vec<_> = notes
            .iter()
            .map(|n| (n.handle.as_str(), n.scope, n.origin))
            .collect();
        assert_eq!(
            got,
            [
                ("plain", Scope::Global, Origin::Other),
                ("mine", Scope::Global, Origin::Experience),
                ("project", Scope::NotGlobal, Origin::Other),
            ]
        );
        assert_eq!(
            dropped,
            [
                ("blank".to_owned(), "no claim".to_owned()),
                (
                    "ghost".to_owned(),
                    "not a knowledge note of the store".to_owned()
                ),
            ]
        );
        let (kept, own) = without_experience(dir.path(), &handles);
        assert_eq!(own, ["mine"]);
        assert_eq!(kept.len(), 5);
    }
}
