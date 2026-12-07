//! `mem __remember-text`: a hidden, test-only entry for the differential test (`tests/parity/test_remember_text.py`).
//! It reads a JSON list of texts on standard input and prints, for each, the file name of the claim, its words as
//! `_same_claim` reads them and the tokens of `matching.tokenize`, whether the secret scan's screen holds it and
//! whether its characters are outside what both implementations are known to agree on. Not in `--help`.

use mem_core::memories;
use serde_json::Value as Json;
use std::ffi::OsString;
use std::io::Read;

pub(super) const COMMAND: &str = "__remember-text";

pub(super) fn run(_args: &[OsString]) -> i32 {
    let mut input = String::new();
    let parsed = std::io::stdin()
        .read_to_string(&mut input)
        .ok()
        .and_then(|_| serde_json::from_str::<Vec<String>>(&input).ok());
    let Some(texts) = parsed else {
        eprintln!("mem: __remember-text reads a JSON list of texts");
        return 2;
    };
    let facts: Vec<Json> = texts
        .iter()
        .map(|text| {
            serde_json::json!({
                "slug": memories::slug_of(text),
                "words": memories::claim_words(text),
                "tokens": memories::tokenize(text),
                "secret": memories::may_hold_secret(&[text]),
                "uncertain": memories::uncertain(text),
            })
        })
        .collect();
    println!("{}", Json::Array(facts));
    0
}
