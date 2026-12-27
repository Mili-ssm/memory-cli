//! Keeps the crate's top-level modules, and the submodules of `memories` and `notes`, a DAG, and the OS bindings
//! inside `platform`.
//!
//! Reads `src/` with `std` only. A module may use only modules of a lower rank, so a cycle cannot form. Test code
//! is outside the submodule order: a test drives the commands above the module it sits in.

use std::fs;
use std::path::{Path, PathBuf};

/// Lowest rank first; a module may name only modules of a lower rank (the same rank is no edge either).
const RANKS: &[&[&str]] = &[
    &["py", "net", "parallel"],
    &["yaml"],
    &["frontmatter"],
    &["files"],
    &["config"],
    &["platform", "usage"],
    &["headless"],
    &["runner"],
    &["store_history"],
    &["memories"],
    &["notes"],
    &[
        "session",
        "synthesize",
        "corroborate",
        "capture",
        "integrate",
        "split_auto",
    ],
    &["research"],
];

/// The same order inside the two large modules, whose submodules are ranked like the top-level ones.
const INNER_RANKS: &[(&str, &[&[&str]])] = &[
    (
        "memories",
        &[
            &["model", "scan", "scrub", "unsupported"],
            &["lifetimes", "locations", "matching", "outcome", "sightings"],
            &["folders", "parse", "rules"],
            &["edges", "load", "merge3"],
            &["project_registry", "search", "write"],
            &[
                "command",
                "curation",
                "lifetimes_report",
                "project_children",
                "show",
            ],
            &[
                "background",
                "confirm",
                "edit",
                "mark",
                "move_memory",
                "pair",
                "project_link",
                "promote",
                "terms",
                "triage",
            ],
            &[
                "distinct",
                "listing",
                "merge",
                "remember",
                "restore",
                "supersede",
            ],
            &["curate"],
        ],
    ),
    (
        "notes",
        &[
            &["answer", "discover", "meta", "problem", "recover"],
            &["fetch_sources", "passages", "resolve", "topics"],
            &["due", "stop"],
            &["index", "synthesis"],
            &["integrate", "project_synthesis", "show"],
            &["find", "split"],
            &["search", "topic_tree"],
            &["check", "related", "search_eval"],
            &["curate", "import", "new", "rename", "stats"],
            &["note_edit", "part", "restore", "unify"],
            &["distinct", "edit_note", "mark"],
        ],
    ),
];

/// Crates that bind to the operating system; only `platform` may name them.
const OS_CRATES: &[&str] = &["rustix", "libc", "windows_sys", "std::os"];

/// Files that still name `std::os` outside `platform` (moving them there is pending); the list only shrinks.
const STD_OS_PENDING: &[&str] = &[
    "config/tests.rs",
    "files.rs",
    "notes/split/apply.rs",
    "store_history/git_run.rs",
    "store_history/git_run/tests.rs",
    "usage.rs",
    "usage/hook_log.rs",
];

fn rank(module: &str) -> Option<usize> {
    RANKS.iter().position(|group| group.contains(&module))
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a readable source folder") {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn sources() -> Vec<(PathBuf, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("a UTF-8 source file");
            let rel = path.strip_prefix(&src).expect("under src").to_owned();
            (rel, text)
        })
        .collect()
}

/// The top-level module a source file belongs to: `memories/scan/x.rs` and `py.rs` give `memories` and `py`.
fn owner(rel: &Path) -> String {
    let first = rel.components().next().expect("a path");
    let name = first.as_os_str().to_string_lossy();
    name.strip_suffix(".rs").unwrap_or(&name).to_owned()
}

/// The module path of a source file: `memories/locations/register.rs` gives `memories::locations::register`,
/// `memories.rs` gives `memories`.
fn module_path(rel: &Path) -> Vec<String> {
    let mut parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(last) = parts.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last).to_owned();
    }
    parts
}

/// The text without `//` comments (to the end of the line) and `/* */` comments.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['/']) {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        if after.starts_with("//") {
            rest = after.find('\n').map_or("", |end| &after[end..]);
        } else if after.starts_with("/*") {
            rest = after.find("*/").map_or("", |end| &after[end + 2..]);
            out.push(' ');
        } else {
            out.push('/');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

fn ident(text: &str) -> String {
    text.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

/// The leaf paths of the path or `use` group that starts `text`: `a::{b, c::d}` gives `a::b` and `a::c::d`. Also
/// gives how many bytes the path took.
fn leaves(text: &str) -> (Vec<Vec<String>>, usize) {
    let start = text.len() - text.trim_start().len();
    let Some(group) = text[start..].strip_prefix('{') else {
        let name = ident(&text[start..]);
        let end = start + name.len();
        let Some(rest) = text[end..].strip_prefix("::") else {
            return (vec![vec![name]], end);
        };
        let (tails, used) = leaves(rest);
        let paths = tails
            .into_iter()
            .map(|tail| [vec![name.clone()], tail].concat())
            .collect();
        return (paths, end + 2 + used);
    };
    let mut paths = Vec::new();
    let mut at = text.len() - group.len();
    loop {
        at += text[at..].len() - text[at..].trim_start_matches([',', ' ', '\n']).len();
        if text[at..].starts_with('}') {
            return (paths, at + 1);
        }
        let (mut found, used) = leaves(&text[at..]);
        if used == 0 {
            return (paths, at);
        }
        paths.append(&mut found);
        at += used;
        // an `as name` after the path
        at += text[at..].find([',', '}']).unwrap_or(0);
    }
}

/// The `crate::` and `super::` paths in `text`, the source of the file `module` (its module path), each from the
/// crate root, and whether it was written from there. Comments must be stripped first. A `super` path that does
/// not reach the crate root keeps the modules it starts in.
fn crate_paths(module: &[String], text: &str) -> Vec<(Vec<String>, bool)> {
    let mut paths = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let starts_path = (rest.starts_with("crate::") || rest.starts_with("super::"))
            && !text[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !starts_path {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let (mut tail, mut supers) = (rest, 0);
        let from_crate = tail.starts_with("crate::");
        if from_crate {
            tail = &tail["crate::".len()..];
        }
        while let Some(next) = tail.strip_prefix("super::") {
            tail = next;
            supers += 1;
        }
        at += rest.len() - tail.len();
        let base = if from_crate {
            &module[..0]
        } else {
            &module[..module.len().saturating_sub(supers)]
        };
        for leaf in leaves(tail).0 {
            paths.push(([base, &leaf].concat(), from_crate));
        }
    }
    paths
}

/// Top-level modules named by the `crate::` and `super::` paths in `text`: `crate::a::b` gives `a`,
/// `crate::{a, b::c}` gives `a`, `b`, and `super::x` in `x.rs` (module `x`, whose parent is the crate root) gives
/// `x`. Comments must be stripped first. `is_module` tells the names that are modules.
fn crate_edges(module: &[String], text: &str, is_module: impl Fn(&str) -> bool) -> Vec<String> {
    let mut edges: Vec<String> = crate_paths(module, text)
        .into_iter()
        // `super` climbs one module per step: a path that stays inside the file's top-level module starts with it.
        // An inline `mod tests { use super::item; }` makes `super` the file's own module, which this scan cannot
        // see: a `super` head that is no module is such an item (a new module still fails the file-owner rank check).
        .filter(|(path, from_crate)| *from_crate || is_module(&path[0]))
        .filter(|(path, from_crate)| *from_crate || path[0] != module[0] || module.len() == 1)
        .map(|(mut path, _)| path.swap_remove(0))
        .collect();
    edges.retain(|name| !name.is_empty() && name != "self");
    edges.dedup();
    edges
}

/// The text before the first inline test module.
fn without_tests(text: &str) -> &str {
    let mut at = 0;
    while let Some(found) = text[at..].find("#[cfg(") {
        let start = at + found;
        let (attribute, item) = text[start..]
            .split_once('\n')
            .unwrap_or((&text[start..], ""));
        let item = item.lines().next().unwrap_or("");
        if attribute.contains("test") && item.starts_with("mod ") && item.ends_with('{') {
            return &text[..start];
        }
        at = start + 1;
    }
    text
}

fn is_test_file(rel: &Path) -> bool {
    rel.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some("tests" | "tests.rs" | "test_support.rs")
        )
    })
}

/// The names `root`, the root file of a large module, takes from its submodules, with the submodule of each.
fn reexports(root: &str, is_sub: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (at, _) in root.match_indices("use ") {
        let path = root[at + 4..].trim_start_matches("self::");
        for leaf in leaves(path).0 {
            if let (Some(sub), Some(name)) = (leaf.first(), leaf.last())
                && is_sub(sub)
            {
                found.push((name.clone(), sub.clone()));
            }
        }
    }
    found
}

#[test]
fn top_level_modules_form_a_dag() {
    let mut broken = Vec::new();
    for (rel, text) in sources() {
        let from = owner(&rel);
        if from == "lib" {
            continue;
        }
        let Some(from_rank) = rank(&from) else {
            broken.push(format!(
                "{}: module `{from}` has no rank in RANKS (tests/layout.rs)",
                rel.display()
            ));
            continue;
        };
        for to in crate_edges(&module_path(&rel), &strip_comments(&text), |m| {
            rank(m).is_some()
        }) {
            {
                if to == from {
                    continue;
                }
                match rank(&to) {
                    Some(to_rank) if to_rank < from_rank => {}
                    Some(_) => broken.push(format!(
                        "{}: `{from}` uses `{to}`, which is not below it",
                        rel.display()
                    )),
                    None => broken.push(format!(
                        "{}: `{from}` uses `crate::{to}`, which has no rank in RANKS (tests/layout.rs)",
                        rel.display()
                    )),
                }
            }
        }
    }
    assert!(
        broken.is_empty(),
        "module edges against the order {RANKS:?}:\n{}",
        broken.join("\n")
    );
}

#[test]
fn every_top_level_module_has_a_rank() {
    let declared = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"))
        .expect("lib.rs");
    for line in declared.lines() {
        let Some(name) = line
            .strip_prefix("pub mod ")
            .or_else(|| line.strip_prefix("mod "))
            .and_then(|rest| rest.strip_suffix(';'))
        else {
            continue;
        };
        assert!(
            rank(name).is_some(),
            "src/lib.rs declares module `{name}`, which has no rank in RANKS (tests/layout.rs)"
        );
    }
}

#[test]
fn the_submodules_of_the_large_modules_form_a_dag() {
    let sources = sources();
    let mut broken = Vec::new();
    for &(top, ranks) in INNER_RANKS {
        let rank = |name: &str| ranks.iter().position(|group| group.contains(&name));
        let root = sources
            .iter()
            .find(|(rel, _)| *rel == Path::new(top).with_extension("rs"))
            .map(|(_, text)| strip_comments(text))
            .expect("the root file");
        let taken = reexports(&root, |sub| rank(sub).is_some());
        for (rel, text) in &sources {
            let module = module_path(rel);
            if module.len() < 2 || module[0] != top || is_test_file(rel) {
                continue;
            }
            let Some(from) = rank(&module[1]) else {
                broken.push(format!("{}: no rank in INNER_RANKS", rel.display()));
                continue;
            };
            for (path, _) in crate_paths(&module, without_tests(&strip_comments(text))) {
                let [first, name, ..] = path.as_slice() else {
                    continue;
                };
                let re_exported = || taken.iter().find(|(taken, _)| taken == name);
                let to = match rank(name) {
                    Some(_) => name,
                    None => match re_exported() {
                        Some((_, sub)) => sub,
                        None => continue,
                    },
                };
                if first == top && *to != module[1] && rank(to) >= Some(from) {
                    broken.push(format!(
                        "{}: `{}` uses `{to}`, which is not below it",
                        rel.display(),
                        module[1]
                    ));
                }
            }
        }
    }
    broken.sort();
    broken.dedup();
    assert!(
        broken.is_empty(),
        "submodule edges against INNER_RANKS:\n{}",
        broken.join("\n")
    );
}

#[test]
fn os_bindings_stay_in_platform() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        if owner(&rel) == "platform" {
            continue;
        }
        for line in strip_comments(&text).lines() {
            for krate in OS_CRATES {
                let pending =
                    *krate == "std::os" && STD_OS_PENDING.iter().any(|name| rel.ends_with(name));
                if line.contains(krate) && !pending {
                    found.push(format!(
                        "{}: names `{krate}` outside src/platform/ ({})",
                        rel.display(),
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "OS bindings outside platform:\n{}",
        found.join("\n")
    );
}

#[cfg(test)]
mod edge_parser {
    use super::{crate_edges, module_path, strip_comments};
    use std::path::Path;

    fn edges(file: &str, source: &str) -> Vec<String> {
        crate_edges(
            &module_path(Path::new(file)),
            &strip_comments(source),
            |m| m != "float",
        )
    }

    #[test]
    fn module_paths_drop_the_extension() {
        assert_eq!(module_path(Path::new("py.rs")), ["py"]);
        assert_eq!(module_path(Path::new("a/b/c.rs")), ["a", "b", "c"]);
    }

    #[test]
    fn super_from_a_top_level_file_is_the_crate_root() {
        assert_eq!(edges("py.rs", "use super::session::X;"), ["session"]);
    }

    #[test]
    fn super_inside_a_module_stays_in_the_module() {
        assert_eq!(
            edges("memories/scan.rs", "use super::session::X;"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn two_supers_from_depth_two_reach_the_root() {
        let source = "use super::super::session::X;";
        assert_eq!(edges("memories/locations.rs", source), ["session"]);
        assert_eq!(
            edges("memories/locations/register.rs", source),
            Vec::<String>::new()
        );
        assert_eq!(
            edges(
                "memories/locations/register.rs",
                "use super::super::super::notes;"
            ),
            ["notes"]
        );
    }

    #[test]
    fn a_group_wrapped_over_lines_gives_every_item() {
        let source = "use crate::{\n    a::X,\n    b::Y,\n};";
        assert_eq!(edges("py.rs", source), ["a", "b"]);
    }

    #[test]
    fn a_nested_group_gives_its_top_level_heads_only() {
        let source = "use crate::{a::{b, c}, d, e::{f::{g}}};";
        assert_eq!(edges("py.rs", source), ["a", "d", "e"]);
    }

    #[test]
    fn paths_in_expressions_and_macros_count() {
        let source = "let n = format!(\"{}\", crate::x::y()); println!(\"{}\", super::z::w());";
        assert_eq!(edges("py.rs", source), ["x", "z"]);
    }

    #[test]
    fn comments_hide_nothing_and_add_nothing() {
        let source = "// use crate::a::X;\nuse crate::b::Y; /* crate::c::Z */\n/// crate::d";
        assert_eq!(edges("py.rs", &source.replace("\\\\n", "\\n")), ["b"]);
    }

    #[test]
    fn a_super_head_that_is_no_module_is_an_item_of_an_inline_module() {
        assert_eq!(edges("py.rs", "use super::float;"), Vec::<String>::new());
        assert_eq!(edges("py.rs", "use crate::float;"), ["float"]);
    }

    #[test]
    fn a_longer_identifier_ending_in_crate_is_no_path() {
        assert_eq!(
            edges("py.rs", "let x = mycrate::a::b;"),
            Vec::<String>::new()
        );
    }
}
