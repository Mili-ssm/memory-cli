use super::{apply_index, with_index};
use crate::notes::Stop;

#[test]
fn a_block_is_appended_with_the_separator_the_text_needs() {
    let block = "\nX\n";
    let tail = "<!-- hub:index:start -->\nX\n<!-- hub:index:end -->\n";
    assert_eq!(with_index("", block).unwrap(), tail);
    assert_eq!(
        with_index("# T\n", block).unwrap(),
        format!("# T\n\n{tail}")
    );
    assert_eq!(with_index("# T", block).unwrap(), format!("# T\n\n{tail}"));
    assert_eq!(
        with_index("# T\n\n", block).unwrap(),
        format!("# T\n\n{tail}")
    );
}

#[test]
fn the_block_between_the_markers_is_replaced_and_stray_markers_are_refused() {
    let old = "a\n<!-- hub:index:start -->\nold\n<!-- hub:index:end -->\nz\n";
    assert_eq!(
        with_index(old, "NEW").unwrap(),
        "a\n<!-- hub:index:start -->NEW<!-- hub:index:end -->\nz\n"
    );
    for bad in [
        "<!-- hub:index:start -->",
        "<!-- hub:index:end -->\n<!-- hub:index:start -->",
        "<!-- hub:index:start --><!-- hub:index:start --><!-- hub:index:end -->",
    ] {
        assert!(with_index(bad, "x").is_err(), "{bad}");
    }
}

#[test]
fn a_missing_topics_file_is_pythons_message() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        apply_index(dir.path()),
        Err(Stop::Message("topics.yaml is missing".into()))
    );
}
