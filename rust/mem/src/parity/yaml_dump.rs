//! `mem __yaml-dump --style A|B|C`: a hidden, test-only entry for the differential tests (`tests/parity/test_yaml_emit.py`, `test_roundtrip.py`).
//! It reads the canonical JSON of a value on stdin (the format of `mem __yaml-load`, see `mem_core::yaml::to_json`)
//! and prints the YAML text `mem_core::yaml::dump` writes. Styles are the engine call sites: `A` block, `B` leaf
//! collections in flow, `C` flow. A value that cannot be written prints the reason on stderr and exits 1; a usage
//! error or unreadable input exits 2. Not in `--help`, not a supported command.

use mem_core::yaml::{self, Layout, Value};
use serde_json::Value as Json;
use std::ffi::OsString;
use std::io::{Read, Write};

/// The command word that selects this entry.
pub(super) const COMMAND: &str = "__yaml-dump";

fn layout(args: &[OsString]) -> Option<Layout> {
    match args {
        [flag, name] if flag == "--style" => match name.to_str()? {
            "A" => Some(Layout::Block),
            "B" => Some(Layout::LeafFlow),
            "C" => Some(Layout::Flow),
            _ => None,
        },
        _ => None,
    }
}

fn items(payload: Option<&Json>) -> Result<&Vec<Json>, String> {
    payload
        .and_then(Json::as_array)
        .ok_or_else(|| "a collection needs an array payload".to_owned())
}

/// The value of one canonical JSON node `[tag, payload...]`.
pub(super) fn decode(node: &Json) -> Result<Value, String> {
    let parts = node.as_array().ok_or("a node is an array")?;
    let text = |at: usize| -> Result<String, String> {
        parts
            .get(at)
            .and_then(Json::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("{node}: a string payload is missing"))
    };
    match parts
        .first()
        .and_then(Json::as_str)
        .ok_or("a node starts with its tag")?
    {
        "null" => Ok(Value::Null),
        "bool" => parts
            .get(1)
            .and_then(Json::as_bool)
            .map(Value::Bool)
            .ok_or_else(|| format!("{node}: a bool payload is missing")),
        "int" => text(1).map(Value::Int),
        "float" => {
            let bits = u64::from_str_radix(&text(1)?, 16).map_err(|e| e.to_string())?;
            Ok(Value::Float(f64::from_bits(bits)))
        }
        "str" => text(1).map(Value::Str),
        "date" => text(1).map(Value::Date),
        "datetime" => Ok(Value::DateTime {
            text: text(1)?,
            offset: parts.get(2).and_then(Json::as_i64),
        }),
        "list" => items(parts.get(1))?
            .iter()
            .map(decode)
            .collect::<Result<_, _>>()
            .map(Value::List),
        "map" => items(parts.get(1))?
            .iter()
            .map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([key, value]) => Ok((decode(key)?, decode(value)?)),
                _ => Err(format!("{pair}: a map entry is [key, value]")),
            })
            .collect::<Result<_, String>>()
            .map(Value::Map),
        other => Err(format!("unknown tag {other:?}")),
    }
}

/// Runs the entry with the arguments after the command word and returns the exit code.
pub(super) fn run(args: &[OsString]) -> i32 {
    let Some(layout) = layout(args) else {
        eprintln!("usage: mem __yaml-dump --style A|B|C < canonical-json");
        return 2;
    };
    let mut input = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut input) {
        eprintln!("cannot read standard input: {error}");
        return 2;
    }
    let value = match serde_json::from_str::<Json>(&input)
        .map_err(|e| e.to_string())
        .and_then(|json| decode(&json))
    {
        Ok(value) => value,
        Err(error) => {
            eprintln!("bad canonical JSON: {error}");
            return 2;
        }
    };
    match yaml::dump(&value, layout) {
        Ok(text) => {
            // Raw bytes, no added newline: the tests compare the document exactly.
            if std::io::stdout().write_all(text.as_bytes()).is_err() {
                return 2;
            }
            0
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, layout};
    use mem_core::yaml::{Layout, Value, to_json};
    use std::ffi::OsString;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_known_style_is_accepted() {
        assert_eq!(layout(&args(&["--style", "A"])), Some(Layout::Block));
        assert_eq!(layout(&args(&["--style", "B"])), Some(Layout::LeafFlow));
        assert_eq!(layout(&args(&["--style", "C"])), Some(Layout::Flow));
        assert_eq!(layout(&args(&["--style", "D"])), None);
        assert_eq!(layout(&args(&[])), None);
    }

    #[test]
    fn decodes_what_the_loader_prints() {
        let value = Value::Map(vec![
            (Value::Str("k\n".into()), Value::Float(-1.5)),
            (
                Value::Int("-7".into()),
                Value::List(vec![
                    Value::Null,
                    Value::Bool(true),
                    Value::Date("2026-12-05".into()),
                ]),
            ),
        ]);
        let json = serde_json::from_str(&to_json(&value)).expect("the loader prints JSON");
        assert_eq!(decode(&json), Ok(value));
        assert!(decode(&serde_json::json!(["nope"])).is_err());
    }
}
