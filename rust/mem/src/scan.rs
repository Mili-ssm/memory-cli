//! `mem __scan`: a hidden, test-only entry for the differential test (`tests/parity/test_scan.py`). It reads one JSON
//! document on stdin and prints the canonical JSON of what the secret and forbidden-term scans answer, case by case.
//! Not in `--help`, not a supported command.
//!
//! ```text
//! {"cases": [{"op": "secret", "texts": [HEX, ...]},
//!            {"op": "terms", "texts": [HEX, ...], "kind": "rule" | null, "config_home": DIR},
//!            {"op": "fold", "texts": [HEX]},
//!            {"op": "fold-range", "first": N, "last": N},
//!            {"op": "secret-sweep", "first": N, "last": N, "before": HEX, "after": HEX}]}
//! ```
//!
//! A text is the hex of its UTF-8 bytes (Python's `surrogatepass`), so a lone surrogate reaches the entry: a text that
//! is not UTF-8 answers `{"uncertain": ...}` as the caller of a scan defers it to Python. `config_home` is the
//! `XDG_CONFIG_HOME` that locates the `forbidden-terms` file. Answers: `{"secret": NAME | null}`,
//! `{"hits": [{"line", "text", "soft", "kind"}]}` (file order), `{"error": "unreadable"}`, `{"fold": TEXT}`,
//! `{"folds": [[CODE POINT, FOLD | null]]}` for the code points of the range whose fold is not themselves (null:
//! uncertain), `{"runs": [[FIRST, LAST, NAME | null]]}` for a sweep (`secret_in` of `before`, each code point of the
//! range, then `after`: runs of code points with the same answer, the surrogates left out) or `{"uncertain": REASON}`.

use mem_core::config::{Env, config_dir};
use mem_core::memories::scan::{ListError, Uncertain, fold, read_terms, secret_in, term_hits};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::Read;

/// The command word of the entry.
pub(crate) const COMMAND: &str = "__scan";

fn unhex(value: &Value) -> Option<Vec<u8>> {
    let hex = value.as_str()?;
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The texts of a case; `Err` is the answer when one is not UTF-8.
fn texts(case: &Value) -> Result<Vec<String>, Value> {
    let raw = case["texts"].as_array().ok_or(json!({"error": "usage"}))?;
    raw.iter()
        .map(|value| {
            let bytes = unhex(value).ok_or(json!({"error": "usage"}))?;
            String::from_utf8(bytes).map_err(|_| json!({"uncertain": "a text is not valid UTF-8"}))
        })
        .collect()
}

fn uncertain(why: Uncertain) -> Value {
    json!({"uncertain": why.0})
}

fn terms_answer(texts: &[&str], case: &Value) -> Value {
    let Some(home) = case["config_home"].as_str() else {
        return json!({"error": "usage"});
    };
    let env = Env::from_pairs([("XDG_CONFIG_HOME", home)]);
    let Some(path) = config_dir(&env).map(|dir| dir.join("forbidden-terms")) else {
        return json!({"error": "usage"});
    };
    let terms = match read_terms(&path) {
        Ok(terms) => terms,
        Err(ListError::Unreadable) => return json!({"error": "unreadable"}),
        Err(ListError::Uncertain(why)) => return uncertain(why),
    };
    match term_hits(texts, &terms, case["kind"].as_str()) {
        Ok(hits) => json!({"hits": hits.iter().map(|t| json!({
            "line": t.line, "text": t.text, "soft": t.soft, "kind": t.kind,
        })).collect::<Vec<_>>()}),
        Err(why) => uncertain(why),
    }
}

fn fold_range(case: &Value) -> Value {
    let bounds = (case["first"].as_u64(), case["last"].as_u64());
    let (Some(first), Some(last)) = bounds else {
        return json!({"error": "usage"});
    };
    let folds: Vec<Value> = (first..=last)
        .filter_map(|n| char::from_u32(u32::try_from(n).ok()?).map(|c| (n, c)))
        .filter_map(|(n, c)| {
            let one = c.to_string();
            match fold(&one) {
                Ok(folded) if folded == one => None,
                Ok(folded) => Some(json!([n, folded])),
                Err(_) => Some(json!([n, null])),
            }
        })
        .collect();
    json!({"folds": folds})
}

fn secret_sweep(case: &Value) -> Value {
    let fields = (
        case["first"].as_u64(),
        case["last"].as_u64(),
        unhex(&case["before"]).and_then(|b| String::from_utf8(b).ok()),
        unhex(&case["after"]).and_then(|b| String::from_utf8(b).ok()),
    );
    let (Some(first), Some(last), Some(before), Some(after)) = fields else {
        return json!({"error": "usage"});
    };
    let mut runs: Vec<(u64, u64, Option<&str>)> = Vec::new();
    for n in first..=last {
        let Some(c) = u32::try_from(n).ok().and_then(char::from_u32) else {
            continue;
        };
        let name = secret_in(&[&format!("{before}{c}{after}")]);
        match runs.last_mut() {
            Some((_, end, last_name)) if *last_name == name && *end + 1 == n => *end = n,
            _ => runs.push((n, n, name)),
        }
    }
    json!({"runs": runs})
}

fn answer(case: &Value) -> Value {
    let op = case["op"].as_str().unwrap_or_default();
    match op {
        "fold-range" => return fold_range(case),
        "secret-sweep" => return secret_sweep(case),
        _ => {}
    }
    let owned = match texts(case) {
        Ok(owned) => owned,
        Err(answer) => return answer,
    };
    let texts: Vec<&str> = owned.iter().map(String::as_str).collect();
    match op {
        "secret" => json!({"secret": secret_in(&texts)}),
        "terms" => terms_answer(&texts, case),
        "fold" => match texts.first().map(|text| fold(text)) {
            Some(Ok(folded)) => json!({"fold": folded}),
            Some(Err(why)) => uncertain(why),
            None => json!({"error": "usage"}),
        },
        _ => json!({"error": "usage"}),
    }
}

/// Runs `__scan` with the arguments after the command word and returns the exit code.
pub(crate) fn run(args: &[OsString]) -> i32 {
    let mut input = String::new();
    let document = std::io::stdin()
        .read_to_string(&mut input)
        .ok()
        .and_then(|_| serde_json::from_str::<Value>(&input).ok());
    let cases = document.as_ref().and_then(|d| d["cases"].as_array());
    let Some(cases) = cases.filter(|_| args.is_empty()) else {
        eprintln!("usage: mem __scan < {{\"cases\": [...]}}");
        return 2;
    };
    let answers: Vec<Value> = cases.iter().map(answer).collect();
    println!("{}", Value::Array(answers));
    0
}

#[cfg(test)]
mod tests {
    use super::answer;
    use serde_json::json;

    #[test]
    fn a_text_that_is_not_utf8_is_uncertain_and_a_secret_is_named() {
        let bad = json!({"op": "secret", "texts": ["ff"]});
        assert_eq!(
            answer(&bad),
            json!({"uncertain": "a text is not valid UTF-8"})
        );
        // "token=abcdefgh1"
        let hex = "token=abcdefgh1"
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let found = json!({"op": "secret", "texts": [hex]});
        assert_eq!(answer(&found), json!({"secret": "secret assignment"}));
    }
}
