use super::{Ordered, Scalar, dump, refresh};
use crate::config::Env;
use std::path::Path;

/// What Python's `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"` writes for this registry.
const PYTHON_BYTES: &str = "{\n  \"demo\": {\n    \"path\": \"/home/u/demo\",\n    \"seen\": \"2026-12-06\"\n  },\n  \"demo-2\": {\n    \"path\": \"/home/u/otro/demo\",\n    \"seen\": \"2026-12-01\",\n    \"link\": \"slug\"\n  },\n  \"café \\\"q\\\"\": {\n    \"path\": \"/home/ü/ñandú/日本\\n\\u001f\\\\\",\n    \"seen\": \"2026-12-05\",\n    \"link\": null,\n    \"n\": 3,\n    \"ok\": true\n  }\n}\n";
const TODAY: &str = "2026-12-06";

fn entries(text: &str) -> Vec<(String, Vec<(String, Scalar)>)> {
    let Ordered(parsed) = serde_json::from_str::<Ordered<Ordered<Scalar>>>(text).expect("parses");
    parsed.into_iter().map(|(n, Ordered(e))| (n, e)).collect()
}

fn registry_of(data: &Path, text: &str) {
    std::fs::write(data.join("projects.json"), text).expect("written");
}

/// A file of one registered project at `project`, with the given `seen` and an entry before and after it.
fn file_for(project: &Path, seen: &str) -> String {
    let here = crate::usage::resolve(project);
    let here = here.to_str().expect("utf-8");
    let text = format!(
        "{{\n  \"a\": {{\n    \"path\": \"/x/a\",\n    \"seen\": \"2026-01-01\"\n  }},\n  \"demo\": {{\n    \"path\": {},\n    \"seen\": \"{seen}\",\n    \"link\": \"slug\"\n  }},\n  \"z\": {{\n    \"path\": \"/x/z\",\n    \"seen\": \"2026-01-02\"\n  }}\n}}\n",
        serde_json::to_string(here).expect("json")
    );
    // `json.dumps` with ensure_ascii=False keeps a non-ASCII path as it is; serde does the same
    text
}

fn run(root: &Path, text: Option<&str>) -> Result<(), super::Unsupported> {
    let data = root.join("data");
    std::fs::create_dir_all(&data).expect("data");
    if let Some(text) = text {
        registry_of(&data, text);
    }
    let env = Env::from_pairs([("MEM_DATA", data.to_str().expect("utf-8"))]);
    refresh(&env, &root.join("demo"), TODAY)
}

#[test]
fn what_python_writes_is_a_fixpoint_of_the_ordered_reading() {
    assert_eq!(dump(&entries(PYTHON_BYTES)), PYTHON_BYTES);
}

#[test]
fn a_registry_that_the_write_would_leave_alone_goes_on() {
    let root = tempfile::tempdir().expect("tempdir");
    let text = file_for(&root.path().join("demo"), TODAY);
    assert_eq!(run(root.path(), Some(&text)), Ok(()));
}

#[test]
fn a_write_that_would_change_the_file_goes_to_python() {
    let root = tempfile::tempdir().expect("tempdir");
    let demo = root.path().join("demo");
    // an older `seen` date, a project that is not there, no file at all, a file not in the form Python writes
    let older = file_for(&demo, "2026-12-05");
    assert!(run(root.path(), Some(&older)).is_err());
    let other = file_for(&root.path().join("other"), TODAY);
    assert!(run(root.path(), Some(&other)).is_err());
    let spaced = file_for(&demo, TODAY).replace(": ", ":  ");
    assert!(run(root.path(), Some(&spaced)).is_err());
    let crlf = file_for(&demo, TODAY).replace('\n', "\r\n");
    assert!(run(root.path(), Some(&crlf)).is_err());
    let fresh = tempfile::tempdir().expect("tempdir");
    assert!(run(fresh.path(), None).is_err());
}

#[test]
fn values_that_this_port_cannot_write_back_go_to_python() {
    let root = tempfile::tempdir().expect("tempdir");
    let demo = root.path().join("demo");
    let ok = file_for(&demo, TODAY);
    for odd in ["\"link\": 1.5", "\"link\": [1]", "\"link\": {\"a\": 1}"] {
        let text = ok.replace("\"link\": \"slug\"", odd);
        assert!(run(root.path(), Some(&text)).is_err(), "{odd}");
    }
    let repeated = ok.replace(
        "\"link\": \"slug\"",
        "\"link\": \"a\",\n    \"link\": \"b\"",
    );
    assert!(run(root.path(), Some(&repeated)).is_err());
    assert!(run(root.path(), Some("{\"a\": NaN}")).is_err());
}

#[test]
fn a_registry_python_cannot_read_is_not_written_by_python_either() {
    let root = tempfile::tempdir().expect("tempdir");
    for broken in [
        "",
        "{",
        "[]",
        "{\"a\": 1}",
        "{\"a\": {\"path\": 3}}",
        "{\"a\": {}}",
    ] {
        assert_eq!(run(root.path(), Some(broken)), Ok(()), "{broken:?}");
    }
    std::fs::write(root.path().join("data").join("projects.json"), b"\xff\xfe").expect("written");
    let env = Env::from_pairs([(
        "MEM_DATA",
        root.path().join("data").to_str().expect("utf-8"),
    )]);
    assert_eq!(refresh(&env, &root.path().join("demo"), TODAY), Ok(()));
    // a folder where the file should be: reading it fails, Python raises, nothing is written
    let folder = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(folder.path().join("data").join("projects.json")).expect("folder");
    let env = Env::from_pairs([(
        "MEM_DATA",
        folder.path().join("data").to_str().expect("utf-8"),
    )]);
    assert_eq!(refresh(&env, &folder.path().join("demo"), TODAY), Ok(()));
}

#[test]
fn an_empty_registry_dumps_as_python_does() {
    assert_eq!(dump(&[]), "{}\n");
}
