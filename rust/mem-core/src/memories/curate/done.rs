//! The state files `mem curate --done` writes (`curated-items.json`, `curated.json`): `json.dumps(known, indent=2,
//! sort_keys=True) + "\n"`, ASCII only.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// `json.dumps` of a string with `ensure_ascii`: anything outside the printable ASCII is an escape.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
    out
}

/// The marks file: folder to its sorted decision keys.
pub(super) fn marks_text(known: &BTreeMap<String, Vec<String>>) -> String {
    let mut entries = Vec::new();
    for (folder, keys) in known {
        let value = if keys.is_empty() {
            "[]".to_owned()
        } else {
            let items: Vec<String> = keys
                .iter()
                .map(|key| format!("    {}", quote(key)))
                .collect();
            format!("[\n{}\n  ]", items.join(",\n"))
        };
        entries.push(format!("  {}: {value}", quote(folder)));
    }
    object(&entries)
}

/// The passes file: folder to the day of its last pass.
pub(super) fn passes_text(known: &BTreeMap<String, String>) -> String {
    let entries: Vec<String> = known
        .iter()
        .map(|(folder, day)| format!("  {}: {}", quote(folder), quote(day)))
        .collect();
    object(&entries)
}

fn object(entries: &[String]) -> String {
    if entries.is_empty() {
        "{}\n".to_owned()
    } else {
        format!("{{\n{}\n}}\n", entries.join(",\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::{marks_text, passes_text, quote};
    use std::collections::BTreeMap;

    #[test]
    fn strings_are_escaped_as_json_dumps_does() {
        assert_eq!(
            quote("a\"b\\c\n\t\u{7f}\u{e9}\u{1f600}"),
            "\"a\\\"b\\\\c\\n\\t\\u007f\\u00e9\\ud83d\\ude00\""
        );
    }

    #[test]
    fn the_files_are_indented_by_two_with_sorted_keys() {
        let marks = BTreeMap::from([
            ("/a".to_owned(), vec!["x".to_owned(), "y".to_owned()]),
            ("/b".to_owned(), vec![]),
        ]);
        assert_eq!(
            marks_text(&marks),
            "{\n  \"/a\": [\n    \"x\",\n    \"y\"\n  ],\n  \"/b\": []\n}\n"
        );
        assert_eq!(marks_text(&BTreeMap::new()), "{}\n");
        let passes = BTreeMap::from([("/a".to_owned(), "2026-12-06".to_owned())]);
        assert_eq!(passes_text(&passes), "{\n  \"/a\": \"2026-12-06\"\n}\n");
    }
}
