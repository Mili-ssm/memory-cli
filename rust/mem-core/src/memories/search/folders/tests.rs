use super::{Folders, parent_labels};
use crate::config::Env;
use crate::files::resolve;
use std::fs;
use std::path::PathBuf;

fn labels(paths: &[&str]) -> Vec<String> {
    parent_labels(&paths.iter().map(PathBuf::from).collect::<Vec<_>>())
}

#[test]
fn a_shared_folder_name_takes_the_shortest_tail_that_tells_them_apart() {
    assert_eq!(labels(&["/h/a", "/h/b"]), ["parent: a", "parent: b"]);
    assert_eq!(
        labels(&["/h/ws/mid/ws", "/h/ws"]),
        ["parent: mid/ws", "parent: h/ws"]
    );
    assert_eq!(
        labels(&["/x/ws", "/y/ws", "/z/other"]),
        ["parent: x/ws", "parent: y/ws", "parent: other"]
    );
}

#[test]
fn identical_tails_all_the_way_up_keep_the_whole_path() {
    // The root is a path part of its own, joined with `/` like Python's `"/".join(parts)`: `//ws`, and on Windows
    // (`PureWindowsPath("/ws").parts == ("\\", "ws")`) `\/ws`.
    let root = if cfg!(windows) { "\\" } else { "/" };
    let want = format!("parent: {root}/ws");
    assert_eq!(labels(&["/ws", "/ws"]), [want.clone(), want]);
}

/// A home with a parent project (`ws`), the project (`ws/app`) and a registered child (`ws/app/kid`), each with a
/// memory folder, and the environment that finds them.
struct World {
    _root: tempfile::TempDir,
    base: PathBuf,
    env: Env,
    parent: PathBuf,
    project: PathBuf,
    child: PathBuf,
}

fn env_of(base: &std::path::Path, extra: &[(&str, &str)]) -> Env {
    let at = |rest: &str| base.join(rest).to_str().unwrap().to_owned();
    let (home, data, project, store) = (at("home"), at("data"), at("home/ws/app"), at("store"));
    let mut pairs = vec![
        ("HOME", home.as_str()),
        ("MEM_DATA", data.as_str()),
        ("MEM_PROJECT", project.as_str()),
        ("MEM_STORE", store.as_str()),
    ];
    pairs.extend_from_slice(extra);
    Env::from_pairs(pairs)
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let base = resolve(root.path());
    let (home, data) = (base.join("home"), base.join("data"));
    let parent = home.join("ws");
    let project = parent.join("app");
    let child = project.join("kid");
    for folder in [&data, &parent, &project, &child] {
        fs::create_dir_all(folder.join(".memory")).unwrap();
    }
    let path = serde_json::to_string(&child.display().to_string()).unwrap();
    let registry = format!(r#"{{"kid": {{"path": {path}, "seen": "2026-12-01"}}}}"#);
    fs::write(data.join("projects.json"), registry).unwrap();
    let env = env_of(&base, &[]);
    World {
        _root: root,
        base,
        env,
        parent,
        project,
        child,
    }
}

#[test]
fn a_session_finds_the_parents_and_children_of_its_project() {
    let w = world();
    let folders = Folders::new(&w.env, false).unwrap();
    assert_eq!(
        folders.parents(&w.project).unwrap(),
        std::slice::from_ref(&w.parent)
    );
    let children = folders.children(&w.project).unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].path, w.child);
}

/// Python takes `Path.home()` then: the account's home, not a hand-over. On Windows the home is a variable, which this
/// session does not have either (Python raises).
#[cfg(unix)]
#[test]
fn a_session_without_home_still_looks_for_parents() {
    let w = world();
    let env = Env::from_pairs([("MEM_PROJECT", w.project.to_str().unwrap())]);
    let folders = Folders::new(&env, false).unwrap();
    assert!(folders.parents(&w.project).is_ok());
}

#[test]
fn a_sandboxed_session_has_no_parents_and_no_children() {
    let w = world();
    let folders = Folders::new(&w.env, true).unwrap();
    assert_eq!(folders.parents(&w.project).unwrap(), Vec::<PathBuf>::new());
    assert!(folders.children(&w.project).unwrap().is_empty());
}

#[test]
fn the_flag_decides_not_the_environment() {
    let w = world();
    let env = env_of(&w.base, &[("MEM_SANDBOX", "1")]);
    let folders = Folders::new(&env, false).unwrap();
    assert_eq!(
        folders.parents(&w.project).unwrap(),
        std::slice::from_ref(&w.parent)
    );
}
