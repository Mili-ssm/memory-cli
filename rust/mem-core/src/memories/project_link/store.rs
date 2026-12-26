//! The links a store holds and the names a new link takes (`project_links.py`: `read_links`, `slug_from`,
//! `find_by_remote`, `link_text`; `commands/projects.py`: `_new_slug`, `_joined`).

use crate::memories::locations::{normalize_remote, slug_from};
use crate::memories::project_link::PROJECT_FILE;
use crate::platform::safe_io::read_bounded;
use crate::yaml::{Layout, Profile, Value, dump, load};
use std::path::{Path, PathBuf};

const PROJECTS_DIR: &str = "projects";
/// `project_file.MAX_BYTES`.
const MAX_BYTES: u64 = 4 * 1024;

/// One link of the store as its `mem-project.yaml` holds it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Link {
    pub slug: String,
    pub folder: PathBuf,
    pub remotes: Vec<String>,
    pub aliases: Vec<String>,
    pub name: Option<String>,
    /// The other keys of the file, in order, and the place `link` takes among them (past the end for a file to come).
    pub others: Vec<(Value, Value)>,
    pub place: usize,
    /// The link carries an `unlinked` date: the project left it and the folder is kept.
    pub unlinked: bool,
}

fn get<'a>(map: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    map.iter()
        .find_map(|(k, v)| matches!(k, Value::Str(s) if s == key).then_some(v))
}

fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Str(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `_read_folder` for a folder whose file exists. `None` for anything Python reports as a problem (which refuses
/// the command) or this port does not read.
/// What a folder's file holds: a link or none; `Err` for a file Python reports a problem about or this port
/// does not read.
fn read_folder(slug: &str, folder: &Path) -> Result<Option<Link>, Unreadable> {
    let bytes =
        read_bounded(&folder.join(PROJECT_FILE), MAX_BYTES, false).map_err(|_| Unreadable)?;
    let text = String::from_utf8(bytes).map_err(|_| Unreadable)?;
    let doc = match load(&text, Profile::Safe).map_err(|_| Unreadable)? {
        Value::Null => return Ok(None),
        Value::Map(doc) => doc,
        _ => return Err(Unreadable),
    };
    let mapping = match get(&doc, "link") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Map(mapping)) => mapping,
        Some(_) => return Err(Unreadable),
    };
    match get(mapping, "unlinked") {
        None | Some(Value::Null | Value::Date(_) | Value::DateTime { .. }) => {}
        Some(_) => return Err(Unreadable),
    }
    let (remotes, aliases) = (
        strings(get(mapping, "remotes")),
        strings(get(mapping, "aliases")),
    );
    let name = match get(mapping, "name") {
        Some(Value::Str(name)) => Some(name.clone()),
        _ => None,
    };
    let unlinked = !matches!(get(mapping, "unlinked"), None | Some(Value::Null));
    let is_link = |key: &Value| matches!(key, Value::Str(s) if s == "link");
    let place = doc
        .iter()
        .position(|(k, _)| is_link(k))
        .unwrap_or(doc.len());
    Ok(Some(Link {
        slug: slug.to_owned(),
        folder: folder.to_owned(),
        remotes,
        aliases,
        name,
        place,
        others: doc.into_iter().filter(|(k, _)| !is_link(k)).collect(),
        unlinked,
    }))
}

/// A project file this port leaves to Python.
struct Unreadable;

/// `read_links` of a store: every folder under `projects/` with a `link:` mapping, by slug. `None` when Python
/// would report a problem about any file (it then refuses the command) or this port cannot read it.
pub(super) fn read_links(store: &Path) -> Option<Vec<Link>> {
    scan_links(store, false)
}

/// [`read_links`]; with `skip_unreadable` a project file that cannot be read leaves only its own link out.
fn scan_links(store: &Path, skip_unreadable: bool) -> Option<Vec<Link>> {
    let root = store.join(PROJECTS_DIR);
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut folders = Vec::new();
    for entry in entries {
        let path = entry.ok()?.path();
        if path.is_dir() {
            folders.push((path.file_name()?.to_str()?.to_owned(), path));
        }
    }
    folders.sort();
    let mut links = Vec::new();
    for (slug, folder) in folders {
        match std::fs::symlink_metadata(folder.join(PROJECT_FILE)) {
            Ok(_) => match read_folder(&slug, &folder) {
                Ok(found) => links.extend(found),
                Err(Unreadable) if skip_unreadable => {}
                Err(Unreadable) => return None,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(links)
}

/// `find_by_name`: the link whose slug is `text`, else the first (by slug) whose alias is, ignoring case. `None`
/// for no such link.
fn find_by_name<'a>(links: &'a [Link], text: &str) -> Option<&'a Link> {
    let wanted = crate::py::strip(text).to_lowercase();
    let mut ordered: Vec<&Link> = links.iter().collect();
    ordered.sort_by(|a, b| a.slug.cmp(&b.slug));
    ordered
        .iter()
        .find(|link| link.slug.to_lowercase() == wanted)
        .or_else(|| {
            ordered
                .iter()
                .find(|link| link.aliases.iter().any(|a| a.to_lowercase() == wanted))
        })
        .copied()
}

/// `_stored_link`: the memory folder of the live link of `store` named `name` by its slug or alias. `Err` when
/// the links cannot be read; `Ok(None)` for no such link.
pub(in crate::memories) fn stored_folder(store: &Path, name: &str) -> Result<Option<PathBuf>, ()> {
    // a project asked for by name is found whatever another project's file holds
    let links = scan_links(store, true).ok_or(())?;
    let live: Vec<Link> = links.into_iter().filter(|link| !link.unlinked).collect();
    Ok(find_by_name(&live, name).map(|link| link.folder.clone()))
}

/// `find_by_remote`: the first link by slug that lists `remote`.
fn find_by_remote<'a>(links: &'a [Link], remote: &str) -> Option<&'a Link> {
    links
        .iter()
        .filter(|link| link.remotes.iter().any(|r| r == remote))
        .min_by(|a, b| a.slug.cmp(&b.slug))
}

/// `_link_named_by_remotes`: the first link one of `remotes` names, trying them in order.
pub(super) fn named_by_remotes<'a>(links: &'a [Link], remotes: &[String]) -> Option<&'a Link> {
    remotes.iter().find_map(|r| find_by_remote(links, r))
}

/// `re.sub(r"[\s_]+", "-", name.strip())` for a name of printable ASCII.
fn dashed(name: &str) -> String {
    let mut out = String::new();
    let mut run = false;
    for c in name.trim().chars() {
        if c.is_whitespace() || c == '_' {
            if !run {
                out.push('-');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    out
}

/// `_new_slug`: the base from the name, else the first remote, else the folder name; `-2`, `-3` ... while a
/// project file is in the folder (`taken`).
pub(super) fn new_slug(
    name: Option<&str>,
    folder_name: &str,
    remotes: &[String],
    taken: &dyn Fn(&str) -> bool,
) -> String {
    let base = match name {
        Some(name) => slug_from(None, &dashed(name)),
        None => slug_from(remotes.first().map(String::as_str), folder_name),
    };
    let mut slug = base.clone();
    let mut n = 2;
    while taken(&slug) {
        slug = format!("{base}-{n}");
        n += 1;
    }
    slug
}

/// `_joined`: the old items then the new ones, each kept once (the first spelling); `fold` compares ignoring case.
pub(super) fn joined(old: &[String], new: &[String], fold: bool) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for item in old.iter().chain(new) {
        let key = if fold {
            item.to_lowercase()
        } else {
            item.clone()
        };
        if !seen.contains(&key) {
            seen.push(key);
            out.push(item.clone());
        }
    }
    out
}

/// `normalize_remote` of every `--add-remote` value; `None` when one is not a git remote URL.
pub(super) fn normalized(urls: &[&str]) -> Option<Vec<String>> {
    urls.iter().map(|url| normalize_remote(url)).collect()
}

/// The keys of a `mem-project.yaml` besides `link:`, and the place `link:` takes among them (the file's own, else last).
#[derive(Debug, Clone, Default)]
pub(super) struct Settings {
    pub entries: Vec<(Value, Value)>,
    pub place: usize,
}

impl Settings {
    /// The settings a link's file holds now.
    pub(super) fn of(link: &Link) -> Self {
        Settings {
            entries: link.others.clone(),
            place: link.place,
        }
    }
}

/// `link_text(settings, link)`: the `mem-project.yaml` of a link with the other keys of `settings`; `unlinked` is the
/// date of a link the project leaves.
pub(super) fn link_text(
    link: &Link,
    unlinked: Option<&str>,
    settings: &Settings,
) -> Option<String> {
    let list = |items: &[String]| Value::List(items.iter().cloned().map(Value::Str).collect());
    let mut mapping = vec![
        (Value::Str("remotes".to_owned()), list(&link.remotes)),
        (Value::Str("aliases".to_owned()), list(&link.aliases)),
    ];
    if let Some(name) = &link.name {
        mapping.push((Value::Str("name".to_owned()), Value::Str(name.clone())));
    }
    if let Some(day) = unlinked {
        mapping.push((
            Value::Str("unlinked".to_owned()),
            Value::Date(day.to_owned()),
        ));
    }
    let link_pair = (Value::Str("link".to_owned()), Value::Map(mapping));
    let mut pairs = settings.entries.clone();
    pairs.insert(settings.place.min(pairs.len()), link_pair);
    let doc = Value::Map(pairs);
    dump(&doc, Layout::Block).ok()
}

#[cfg(test)]
mod tests {
    use super::{Link, Settings, find_by_name, joined, link_text, new_slug, slug_from};
    use std::path::PathBuf;

    fn link(remotes: &[&str], aliases: &[&str], name: Option<&str>) -> Link {
        Link {
            slug: "s".into(),
            folder: PathBuf::new(),
            remotes: remotes.iter().map(|s| (*s).to_owned()).collect(),
            aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
            name: name.map(str::to_owned),
            others: Vec::new(),
            place: 0,
            unlinked: false,
        }
    }

    #[test]
    fn a_name_is_a_slug_first_then_the_first_alias_by_slug_ignoring_case() {
        let named = |slug: &str, aliases: &[&str]| Link {
            slug: slug.into(),
            ..link(&[], aliases, None)
        };
        let links = [
            named("zeta", &["Hub"]),
            named("beta", &["hub"]),
            named("hub", &[]),
        ];
        let found = |text: &str| find_by_name(&links, text).map(|l| l.slug.as_str());
        assert_eq!(found(" HUB "), Some("hub"));
        assert_eq!(found("beta"), Some("beta"));
        assert_eq!(found("nothing"), None);
        assert_eq!(
            find_by_name(&links[..2], "hub").map(|l| l.slug.as_str()),
            Some("beta")
        );
        assert_eq!(found("hüb"), None);
    }

    #[test]
    fn a_slug_is_the_last_two_segments_of_the_remote_else_the_folder() {
        assert_eq!(slug_from(Some("github.com/acme/app"), "x"), "acme-app");
        assert_eq!(slug_from(Some("host/Only"), "x"), "host-only");
        assert_eq!(slug_from(None, "My App_1"), "myapp1");
        assert_eq!(slug_from(None, "___"), "project");
        assert_eq!(slug_from(None, &"a".repeat(80)).len(), 60);
        assert_eq!(slug_from(Some("h.io/-a-/-"), "fallback"), "a");
    }

    #[test]
    fn a_taken_slug_gets_the_next_number_and_a_name_is_dashed() {
        let taken = |slug: &str| slug == "acme-app" || slug == "acme-app-2";
        let remotes = ["github.com/acme/app".to_owned()];
        assert_eq!(new_slug(None, "f", &remotes, &taken), "acme-app-3");
        assert_eq!(
            new_slug(Some(" My  big_app "), "f", &remotes, &|_| false),
            "my-big-app"
        );
    }

    #[test]
    fn items_are_kept_once_with_the_first_spelling() {
        let list = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            joined(&list(&["A", "b"]), &list(&["a", "c", "C"]), true),
            ["A", "b", "c"]
        );
        assert_eq!(joined(&list(&["A"]), &list(&["a"]), false), ["A", "a"]);
    }

    #[test]
    fn the_link_text_lists_remotes_aliases_and_name() {
        let text = link_text(
            &link(&["h.io/a/b"], &[], Some("n")),
            None,
            &Settings::default(),
        )
        .unwrap();
        assert_eq!(
            text,
            "link:\n  remotes:\n  - h.io/a/b\n  aliases: []\n  name: n\n"
        );
        let left = link_text(
            &link(&["h.io/a/b"], &[], None),
            Some("2026-12-06"),
            &Settings::default(),
        )
        .unwrap();
        assert_eq!(
            left,
            "link:\n  remotes:\n  - h.io/a/b\n  aliases: []\n  unlinked: 2026-12-06\n"
        );
    }
}
