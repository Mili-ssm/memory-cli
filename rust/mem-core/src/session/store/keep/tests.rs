use super::plan;

const DAY: &str = "2027-01-15";

fn planned(existing: Option<&str>, key: &str) -> Result<String, String> {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("due-counts.json");
    if let Some(text) = existing {
        std::fs::write(&cache, text).unwrap();
    }
    plan(&cache, key, DAY, (3, 2))
        .map(|p| p.text().to_owned())
        .map_err(|e| e.0.into_owned())
}

#[test]
fn a_missing_or_unreadable_cache_holds_only_this_store() {
    let only = "{\n  \"/s\": {\n    \"date\": \"2027-01-15\",\n    \"rereads\": 2,\n    \"retests\": 3\n  }\n}\n";
    for existing in [
        None,
        Some("{not json"),
        Some("[1]"),
        Some("\"x\""),
        Some("7"),
    ] {
        assert_eq!(planned(existing, "/s").unwrap(), only, "{existing:?}");
    }
}

#[test]
fn only_todays_entries_stay_and_keys_sort_by_code_point() {
    let old = r#"{"/z": {"date": "2027-01-15", "retests": 1, "rereads": 0, "x": [1, {"b": null, "a": true}, []]},
        "/old": {"date": "2027-01-14", "retests": 9, "rereads": 9}, "/list": [1], "/é": {"date": "2027-01-15"}}"#;
    let text = planned(Some(old), "/s").unwrap();
    let keys: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("  \""))
        .map(|l| l.trim_end_matches(": {"))
        .collect();
    assert_eq!(keys, ["  \"/s\"", "  \"/z\"", "  \"/\\u00e9\""]);
    assert!(text.contains("\"x\": [\n      1,\n      {\n        \"a\": true,\n        \"b\": null\n      },\n      []\n    ]"));
    assert!(!text.contains("/old"));
    assert!(text.ends_with("}\n"));
}

#[test]
fn what_python_rewrites_in_a_way_this_port_does_not_is_left_to_it() {
    for existing in [
        r#"{"/z": {"date": "2027-01-15", "f": 1.5}}"#,
        r#"{"/z": {"date": "2027-01-15", "n": NaN}}"#,
        r#"{"/z": {"date": "2027-01-15", "n": 1e999}}"#,
    ] {
        assert!(planned(Some(existing), "/s").is_err(), "{existing}");
    }
}

#[test]
fn the_write_leaves_the_file_and_no_temporary_one() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("data").join("due-counts.json");
    let planned = plan(&cache, "/s", DAY, (0, 1)).unwrap();
    planned.write();
    assert_eq!(std::fs::read_to_string(&cache).unwrap(), planned.text());
    assert_eq!(
        std::fs::read_dir(cache.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn a_text_the_model_cannot_hold_is_left_to_python_before_any_write() {
    for existing in [
        r#"{"/o": {"date": "2027-01-14", "x": "\ud800"}}"#,
        r#"{"/z": {"date": "2027-01-15", "n": 12345678901234567890123456789012345678901234567890}}"#,
    ] {
        assert!(planned(Some(existing), "/s").is_err(), "{existing}");
    }
}

#[test]
fn an_integer_past_64_bits_is_kept_as_python_keeps_it() {
    let text = planned(
        Some(r#"{"/z": {"date": "2027-01-15", "retests": 12345678901234567890123, "rereads": 1}}"#),
        "/s",
    )
    .unwrap();
    assert!(
        text.contains("\"retests\": 12345678901234567890123\n"),
        "{text}"
    );
}
