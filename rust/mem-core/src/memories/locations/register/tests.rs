use super::{Registry, dump, plan, usable, write};
use crate::config::Env;
use crate::py::json::value::parse_value_wide;
use std::path::Path;

/// What Python's `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"` writes for this registry.
const PYTHON_BYTES: &str = "{\n  \"demo\": {\n    \"path\": \"/home/u/demo\",\n    \"seen\": \"2026-12-06\"\n  },\n  \"demo-2\": {\n    \"path\": \"/home/u/otro/demo\",\n    \"seen\": \"2026-12-01\",\n    \"link\": \"slug\"\n  },\n  \"café \\\"q\\\"\": {\n    \"path\": \"/home/ü/ñandú/日本\\n\\u001f\\\\\",\n    \"seen\": \"2026-12-05\",\n    \"link\": null,\n    \"n\": 3,\n    \"ok\": true\n  }\n}\n";
const TODAY: &str = "2026-12-06";

fn entries(text: &str) -> Registry {
    usable(parse_value_wide(text).expect("held").expect("json")).expect("a registry")
}

fn registry_of(data: &Path, text: &str) {
    std::fs::write(data.join("projects.json"), text).expect("written");
}

/// A file of one registered project at `project`, with the given `seen` and an entry before and after it.
fn file_for(project: &Path, seen: &str) -> String {
    let here = crate::files::resolve(project);
    let here = here.to_str().expect("utf-8");
    let text = format!(
        "{{\n  \"a\": {{\n    \"path\": \"/x/a\",\n    \"seen\": \"2026-01-01\"\n  }},\n  \"demo\": {{\n    \"path\": {},\n    \"seen\": \"{seen}\",\n    \"link\": \"slug\"\n  }},\n  \"z\": {{\n    \"path\": \"/x/z\",\n    \"seen\": \"2026-01-02\"\n  }}\n}}\n",
        serde_json::to_string(here).expect("json")
    );
    // `json.dumps` with ensure_ascii=False keeps a non-ASCII path as it is; serde does the same
    text
}

/// `Ok` when a start would leave the registry as it is.
fn unchanged(env: &Env, project: &Path) -> Result<(), crate::memories::Unsupported> {
    match plan(env, project, TODAY)? {
        Some(planned) if planned.changes => Err(crate::memories::Unsupported::new("changes")),
        _ => Ok(()),
    }
}

fn run(root: &Path, text: Option<&str>) -> Result<(), crate::memories::Unsupported> {
    let data = root.join("data");
    std::fs::create_dir_all(&data).expect("data");
    if let Some(text) = text {
        registry_of(&data, text);
    }
    let env = Env::from_pairs([("MEM_DATA", data.to_str().expect("utf-8"))]);
    unchanged(&env, &root.join("demo"))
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
fn values_this_port_cannot_hold_go_to_python() {
    let root = tempfile::tempdir().expect("tempdir");
    let ok = file_for(&root.path().join("demo"), TODAY);
    for odd in [
        "\"link\": \"\\ud800\"",                   // a lone surrogate
        &format!("\"link\": {}", "9".repeat(641)), // more digits than Python reads
    ] {
        let text = ok.replace("\"link\": \"slug\"", odd);
        assert!(run(root.path(), Some(&text)).is_err(), "{odd}");
    }
}

#[test]
fn nested_and_unusual_values_are_written_back_as_python_dumps_them() {
    let root = tempfile::tempdir().expect("tempdir");
    let demo = root.path().join("demo");
    let ok = file_for(&demo, TODAY);
    // Each value, written as Python's `json.dumps(indent=2)` words it, is a fixpoint of the write.
    for (read, written) in [
        ("[1]", "[\n      1\n    ]"),
        ("[]", "[]"),
        ("{}", "{}"),
        (
            "{\"a\": [null, {\"b\": 1}]}",
            "{\n      \"a\": [\n        null,\n        {\n          \"b\": 1\n        }\n      ]\n    }",
        ),
        ("-0", "0"),
        ("-0.0", "-0.0"),
        ("1e999", "Infinity"),
        ("-1e999", "-Infinity"),
        ("NaN", "NaN"),
        ("123456789012345678901", "123456789012345678901"),
        (
            "-123456789012345678901234567890123456789012",
            "-123456789012345678901234567890123456789012",
        ),
        ("1e5", "100000.0"),
    ] {
        let text = ok.replace("\"link\": \"slug\"", &format!("\"link\": {read}"));
        let want = ok.replace("\"link\": \"slug\"", &format!("\"link\": {written}"));
        assert_eq!(dump(&entries(&text)), want, "{read}");
    }
}

#[test]
fn a_repeated_key_keeps_its_place_and_takes_the_last_value() {
    let root = tempfile::tempdir().expect("tempdir");
    let ok = file_for(&root.path().join("demo"), TODAY);
    let repeated = ok.replace(
        "\"link\": \"slug\"",
        "\"link\": \"a\",\n    \"link\": \"slug\"",
    );
    assert_eq!(dump(&entries(&repeated)), ok);
}

#[test]
fn floats_are_written_back_as_python_words_them() {
    let root = tempfile::tempdir().expect("tempdir");
    let demo = root.path().join("demo");
    let ok = file_for(&demo, TODAY);
    for float in [
        "1.5", "0.1", "100000.0", "1e-07", "2.5e-05", "1e+16", "-12.25",
    ] {
        let text = ok.replace("\"link\": \"slug\"", &format!("\"link\": {float}"));
        assert_eq!(run(root.path(), Some(&text)), Ok(()), "{float}");
    }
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
    assert_eq!(unchanged(&env, &root.path().join("demo")), Ok(()));
    // a folder where the file should be: reading it fails, Python raises, nothing is written
    let folder = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(folder.path().join("data").join("projects.json")).expect("folder");
    let env = Env::from_pairs([(
        "MEM_DATA",
        folder.path().join("data").to_str().expect("utf-8"),
    )]);
    assert_eq!(unchanged(&env, &folder.path().join("demo")), Ok(()));
}

#[test]
fn an_empty_registry_dumps_as_python_does() {
    assert_eq!(dump(&[]), "{}\n");
}

fn planned_bytes(root: &Path, text: Option<&str>) -> Option<String> {
    let data = root.join("data");
    std::fs::create_dir_all(&data).expect("data");
    if let Some(text) = text {
        registry_of(&data, text);
    }
    let env = Env::from_pairs([("MEM_DATA", data.to_str().expect("utf-8"))]);
    let planned = plan(&env, &root.join("demo"), TODAY).expect("supported")?;
    write(&planned).expect("written");
    Some(std::fs::read_to_string(data.join("projects.json")).expect("read back"))
}

#[test]
fn a_new_project_is_registered_under_its_folder_name_and_a_free_suffix() {
    let root = tempfile::tempdir().expect("tempdir");
    // As JSON writes it: a Windows path doubles its backslashes.
    let here = json_text(&crate::files::resolve(&root.path().join("demo")));
    assert_eq!(
        planned_bytes(root.path(), None).expect("written"),
        format!(
            "{{\n  \"demo\": {{\n    \"path\": \"{here}\",\n    \"seen\": \"{TODAY}\"\n  }}\n}}\n"
        )
    );
    let taken = "{\"demo\": {\"path\": \"/else/demo\", \"seen\": \"2026-01-01\"}, \"demo-2\": {\"path\": \"/else/d2\"}}";
    let written = planned_bytes(root.path(), Some(taken)).expect("written");
    assert!(written.contains("\"demo-3\": {"), "{written}");
    assert!(written.contains(&format!("\"seen\": \"{TODAY}\"")));
}

#[test]
fn a_held_project_keeps_its_keys_and_gains_seen_last() {
    let root = tempfile::tempdir().expect("tempdir");
    // As JSON writes it: a Windows path doubles its backslashes.
    let here = json_text(&crate::files::resolve(&root.path().join("demo")));
    let text = format!("{{\"x\": {{\"link\": \"s\", \"path\": \"{here}\"}}}}");
    assert_eq!(
        planned_bytes(root.path(), Some(&text)).expect("written"),
        format!(
            "{{\n  \"x\": {{\n    \"link\": \"s\",\n    \"path\": \"{here}\",\n    \"seen\": \"{TODAY}\"\n  }}\n}}\n"
        )
    );
}

#[test]
fn nothing_is_planned_for_a_registry_python_cannot_read_or_without_a_data_folder() {
    let root = tempfile::tempdir().expect("tempdir");
    assert!(planned_bytes(root.path(), Some("{oops")).is_none());
    assert!(
        plan(&Env::from_pairs([]), &root.path().join("demo"), TODAY)
            .expect("ok")
            .is_none()
    );
}

/// A path as `json.dumps` writes it inside quotes.
fn json_text(path: &std::path::Path) -> String {
    path.display().to_string().replace('\\', "\\\\")
}
