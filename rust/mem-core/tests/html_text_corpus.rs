//! Every page of `tests/fixtures/html_text` must convert to the text Python 3.12 gives it (`<name>.txt`, written by
//! `tests/research/test_html_text_corpus.py`, which also compares the current Python with it): the Rust half of the
//! differential test. `manifest.json` lists the pages Python 3.15 converts differently (they still must equal the 3.12
//! text) and the pages whose charset this port does not decode (they must report it, with Python's codec name).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mem_core::py::html_text::{UnsupportedCharset, html_to_text};
use serde::Deserialize;

#[derive(Deserialize)]
struct Manifest {
    differs_on_newer_python: BTreeMap<String, String>,
    unsupported_in_rust: BTreeMap<String, String>,
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/html_text")
}

fn pages() -> Vec<PathBuf> {
    let mut pages: Vec<PathBuf> = fs::read_dir(folder())
        .expect("the fixture folder")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "html"))
        .collect();
    pages.sort();
    pages
}

#[test]
fn the_corpus_is_large_enough() {
    assert!(pages().len() >= 40, "{} pages", pages().len());
}

#[test]
fn every_page_converts_to_the_text_python_gives() {
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(folder().join("manifest.json")).expect("the manifest"))
            .expect("a valid manifest");
    let mut wrong = Vec::new();
    for page in pages() {
        let name = page
            .file_stem()
            .and_then(|n| n.to_str())
            .expect("a name")
            .to_owned();
        let bytes = fs::read(&page).expect("the page");
        let got = html_to_text(&bytes);
        if let Some(codec) = manifest.unsupported_in_rust.get(&name) {
            if got
                != Err(UnsupportedCharset {
                    codec: codec.clone(),
                })
            {
                wrong.push(format!(
                    "{name}: expected an unsupported {codec}, got {got:?}"
                ));
            }
            continue;
        }
        let want = fs::read_to_string(page.with_extension("txt")).expect("the expected text");
        if got.as_deref() != Ok(want.as_str()) {
            wrong.push(format!("{name}:\n  python {want:?}\n  rust   {got:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} pages differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    for name in manifest
        .differs_on_newer_python
        .keys()
        .chain(manifest.unsupported_in_rust.keys())
    {
        assert!(
            folder().join(format!("{name}.html")).exists(),
            "{name} is in the manifest but has no page"
        );
    }
}
