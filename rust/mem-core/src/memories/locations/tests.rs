use super::{Locations, Refusal};
use crate::config::Env;
use std::fs;
use std::path::{Path, PathBuf};

struct Machine {
    _root: tempfile::TempDir,
    store: PathBuf,
    data: PathBuf,
    project: PathBuf,
}

fn machine() -> Machine {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let (store, data, project) = (base.join("store"), base.join("data"), base.join("project"));
    for folder in [&store, &data, &project] {
        fs::create_dir_all(folder).unwrap();
    }
    Machine {
        _root: root,
        store,
        data,
        project,
    }
}

fn link(machine: &Machine, slug: &str, yaml: &str) {
    let folder = machine.store.join("projects").join(slug);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("mem-project.yaml"), format!("link:\n{yaml}")).unwrap();
}

fn register(machine: &Machine, extra: &str) {
    // As Python writes it: `json.dumps(str(project.resolve()))`, no verbatim prefix, backslashes escaped.
    let path =
        serde_json::to_string(&super::resolve(&machine.project).display().to_string()).unwrap();
    let text = format!(r#"{{"p": {{"path": {path}, "seen": "2026-12-01"{extra}}}}}"#);
    fs::write(machine.data.join("projects.json"), text).unwrap();
}

fn env(machine: &Machine, extra: &[(&str, &str)]) -> Env {
    let store = machine.store.to_str().unwrap();
    let data = machine.data.to_str().unwrap();
    let mut pairs = vec![("MEM_STORE", store), ("MEM_DATA", data)];
    pairs.extend_from_slice(extra);
    Env::from_pairs(pairs)
}

fn folder(
    machine: &Machine,
    extra: &[(&str, &str)],
    remotes: Option<&[&str]>,
) -> Result<PathBuf, Refusal> {
    folder_in(machine, extra, remotes, false)
}

fn folder_in(
    machine: &Machine,
    extra: &[(&str, &str)],
    remotes: Option<&[&str]>,
    sandboxed: bool,
) -> Result<PathBuf, Refusal> {
    let env = env(machine, extra);
    let locations = Locations::new(&env, sandboxed)?;
    let remotes = remotes.map(|r| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    locations
        .decide(&machine.project, &|| Ok(remotes.clone()))
        .map(|found| found.map_or_else(|| machine.project.join(".memory"), |l| l.folder))
}

fn slug_folder(machine: &Machine, slug: &str) -> PathBuf {
    machine.store.join("projects").join(slug)
}

/// Whether the registry still flags the project with a link.
fn flagged(machine: &Machine) -> bool {
    fs::read_to_string(machine.data.join("projects.json"))
        .unwrap()
        .contains("\"link\"")
}

/// Python records the link it found in the registry, and says which.
fn records(answer: &Result<PathBuf, Refusal>, slug: &str) -> bool {
    matches!(answer, Err(Refusal::Records(link)) if link.slug == slug)
}

#[test]
fn a_project_with_no_link_keeps_its_memory_folder() {
    let m = machine();
    fs::create_dir_all(m.store.join("projects").join("loose")).unwrap();
    assert_eq!(
        folder(&m, &[], Some(&["x.org/a"])),
        Ok(m.project.join(".memory"))
    );
}

#[test]
fn a_sandboxed_session_links_no_project() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    let remotes = Some(&["x.org/a"][..]);
    let own = m.project.join(".memory");
    let id = [("MEM_PROJECT_ID", "demo")];
    assert_eq!(
        folder_in(&m, &id, remotes, false),
        Ok(slug_folder(&m, "demo"))
    );
    // the parameter decides, not the environment: the variable alone changes nothing
    assert_eq!(
        folder_in(
            &m,
            &[("MEM_PROJECT_ID", "demo"), ("MEM_SANDBOX", "1")],
            remotes,
            false
        ),
        Ok(slug_folder(&m, "demo"))
    );
    assert_eq!(folder_in(&m, &id, remotes, true), Ok(own.clone()));
    // unreadable remotes of a linked project are no refusal either: nothing is read
    assert_eq!(folder_in(&m, &id, None, true), Ok(own));
}

#[test]
fn the_project_id_decides_when_the_repository_fits() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    let id = [("MEM_PROJECT_ID", "demo")];
    assert_eq!(
        folder(&m, &id, Some(&["x.org/a"])),
        Ok(slug_folder(&m, "demo"))
    );
    assert_eq!(
        folder(&m, &id, Some(&["y.org/b"])),
        Ok(m.project.join(".memory"))
    );
    assert_eq!(
        folder(&m, &[("MEM_PROJECT_ID", "ghost")], Some(&["z.org/z"])),
        Ok(m.project.join(".memory"))
    );
    assert_eq!(folder(&m, &id, Some(&[])), Ok(m.project.join(".memory"))); // the link has a remote, the repository none
    assert_eq!(
        folder(&m, &[("MEM_PROJECT_ID", "ghost")], Some(&[])),
        Err(Refusal::Unreachable(Some(
            "this project is linked to ghost (MEM_PROJECT_ID) but the store holds no folder for it"
                .to_owned()
        )))
    );
}

#[test]
fn a_link_with_no_remote_answers_a_repository_with_none() {
    let m = machine();
    link(&m, "demo", "  remotes: []\n");
    assert_eq!(
        folder(&m, &[("MEM_PROJECT_ID", "demo")], Some(&[])),
        Ok(slug_folder(&m, "demo"))
    );
}

#[test]
fn a_tombstoned_project_id_gives_the_local_folder() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n  unlinked: 2026-12-01\n");
    assert_eq!(
        folder(&m, &[("MEM_PROJECT_ID", "demo")], Some(&["x.org/a"])),
        Ok(m.project.join(".memory"))
    );
}

#[test]
fn the_registry_flag_decides_without_a_write() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    register(&m, r#", "link": "demo""#);
    assert_eq!(
        folder(&m, &[], Some(&["x.org/a"])),
        Ok(slug_folder(&m, "demo"))
    );
}

#[test]
fn a_flag_that_no_longer_fits_is_cleared() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    link(&m, "old", "  remotes: [x.org/o]\n  unlinked: 2026-12-01\n");
    register(&m, r#", "link": "demo""#);
    let own = Ok(m.project.join(".memory"));
    assert_eq!(folder(&m, &[], Some(&["y.org/b"])), own); // stale: the path holds another repository
    assert!(!flagged(&m));
    register(&m, r#", "link": "old""#);
    assert_eq!(folder(&m, &[], Some(&["x.org/o"])), own); // unlinked on another machine
    assert!(!flagged(&m));
    register(&m, r#", "link": "ghost""#);
    assert_eq!(
        folder(&m, &[], Some(&["x.org/a"])),
        Err(Refusal::Unreachable(Some(
            "this project is linked to ghost (the registry) but the store holds no folder for it"
                .to_owned()
        )))
    );
    register(&m, r#", "link": "demo""#);
    // git cannot read the remotes
    assert_eq!(
        folder(&m, &[], None),
        Err(Refusal::Unreachable(Some(
            "the store holds linked projects but could not read this repository's remotes"
                .to_owned()
        )))
    );
}

#[test]
fn a_link_found_by_remote_is_recorded_by_python_only_when_there_is_a_registry_to_write() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    link(&m, "aaa", "  remotes: [x.org/a]\n");
    assert!(records(&folder(&m, &[], Some(&["x.org/a"])), "aaa"));
    register(&m, "");
    assert!(records(&folder(&m, &[], Some(&["x.org/a"])), "aaa"));
    let none = Env::from_pairs([
        ("MEM_STORE", m.store.to_str().unwrap()),
        ("MEM_SANDBOX", "0"),
    ]);
    let locations = Locations::new(&none, false).unwrap();
    let found = locations.decide(&m.project, &|| Ok(Some(vec!["x.org/a".to_owned()])));
    assert_eq!(found.unwrap().unwrap().slug, "aaa"); // slug order; no data folder, so nothing to write
}

#[test]
fn a_mark_left_by_unlinking_clears_a_flag_only_when_one_is_there() {
    let m = machine();
    link(&m, "live", "  remotes: [x.org/l]\n"); // remotes are read only while a live link can match
    link(&m, "old", "  remotes: [x.org/o]\n  unlinked: 2026-12-01\n");
    assert_eq!(
        folder(&m, &[], Some(&["x.org/o"])),
        Ok(m.project.join(".memory"))
    );
    register(&m, "");
    assert_eq!(
        folder(&m, &[], Some(&["x.org/o"])),
        Ok(m.project.join(".memory"))
    );
    register(&m, r#", "link": "gone""#);
    let env = env(&m, &[]);
    let locations = Locations::new(&env, false).unwrap();
    let remotes = || Ok(Some(vec!["x.org/o".to_owned()]));
    let answer = locations.decide(&m.project, &remotes);
    assert!(matches!(answer, Err(Refusal::Unreachable(Some(_)))));
    register(&m, r#", "link": """#);
    assert_eq!(
        folder(&m, &[], Some(&["x.org/o"])),
        Ok(m.project.join(".memory"))
    );
    assert!(!flagged(&m));
}

#[test]
fn a_registry_that_cannot_be_used_is_refused_over_live_links_and_a_doubled_path_reads_the_first_entry()
 {
    let m = machine();
    fs::write(m.data.join("projects.json"), "{").unwrap();
    // no live link needs it: Python goes on with none
    assert_eq!(folder(&m, &[], Some(&[])), Ok(m.project.join(".memory")));
    fs::write(
        m.data.join("projects.json"),
        r#"{"a": {"path": "/x"}, "b": {"path": "/x"}}"#,
    )
    .unwrap();
    assert!(
        Locations::new(&env(&m, &[]), false)
            .unwrap()
            .registry()
            .is_ok()
    );
    let path = serde_json::to_string(&super::resolve(&m.project).display().to_string()).unwrap();
    let both = format!(r#"{{"a": {{"path": {path}}}, "b": {{"path": {path}}}}}"#);
    fs::write(m.data.join("projects.json"), both).unwrap();
    // both names hold the path: Python reads the first entry, with no flag it goes on to the local folder
    assert_eq!(folder(&m, &[], Some(&[])), Ok(m.project.join(".memory")));
}

#[test]
fn the_first_entry_of_the_file_decides_whatever_the_names_sort_to() {
    let m = machine();
    link(&m, "demo", "  remotes: [x.org/a]\n");
    let path = serde_json::to_string(&super::resolve(&m.project).display().to_string()).unwrap();
    // `z` comes first in the file but sorts last; `big` holds an integer past the model of `PyValue`,
    // which sends the file through the serde reader
    for pad in [
        "",
        r#", "big": 123456789012345678901234567890123456789012345678901234567890"#,
    ] {
        let text = format!(
            r#"{{"z": {{"path": {path}, "link": "demo"{pad}}}, "a": {{"path": {path}, "link": "ghost"}}}}"#
        );
        fs::write(m.data.join("projects.json"), text).unwrap();
        assert_eq!(
            folder(&m, &[], Some(&["x.org/a"])),
            Ok(slug_folder(&m, "demo")),
            "pad {pad:?}"
        );
    }
}

#[test]
fn a_store_that_is_not_a_folder_holds_no_link() {
    let m = machine();
    let gone: &Path = &m.store;
    fs::remove_dir_all(gone).unwrap();
    assert_eq!(folder(&m, &[], Some(&[])), Ok(m.project.join(".memory")));
    assert_eq!(
        folder(&m, &[("MEM_PROJECT_ID", "demo")], Some(&[])),
        Err(Refusal::Unreachable(Some(
            "this project is linked to demo (MEM_PROJECT_ID) but the store cannot be found"
                .to_owned()
        )))
    );
}

#[test]
fn recording_a_resolution_writes_the_project_and_its_link_to_the_registry() {
    let m = machine();
    let resolved = super::Resolved {
        folder: slug_folder(&m, "demo"),
        recording: Some((m.project.clone(), "demo".to_owned())),
    };
    assert!(resolved.records());
    resolved.record(&env(&m, &[]), "2026-12-06");
    let text = fs::read_to_string(m.data.join("projects.json")).unwrap();
    assert!(text.contains(r#""link": "demo""#) && text.contains(r#""seen": "2026-12-06""#));
}

#[test]
fn a_resolution_that_records_nothing_writes_nothing() {
    let m = machine();
    let resolved = super::Resolved {
        folder: m.project.join(".memory"),
        recording: None,
    };
    assert!(!resolved.records());
    resolved.record(&env(&m, &[]), "2026-12-06");
    assert!(!m.data.join("projects.json").exists());
}
