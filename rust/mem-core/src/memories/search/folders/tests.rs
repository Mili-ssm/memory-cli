use super::parent_labels;
use std::path::PathBuf;

fn labels(paths: &[&str]) -> Vec<String> {
    parent_labels(&paths.iter().map(PathBuf::from).collect::<Vec<_>>())
}

#[test]
fn a_shared_folder_name_takes_the_shortest_tail_that_tells_them_apart() {
    assert_eq!(labels(&["/h/a", "/h/b"]), ["parent: a", "parent: b"]);
    assert_eq!(
        labels(&["/h/ws/mid/ws", "/h/ws"]),
        ["parent: mid/ws", "parent: h/ws"]
    );
    assert_eq!(
        labels(&["/x/ws", "/y/ws", "/z/other"]),
        ["parent: x/ws", "parent: y/ws", "parent: other"]
    );
}

#[test]
fn identical_tails_all_the_way_up_keep_the_whole_path() {
    assert_eq!(labels(&["/ws", "/ws"]), ["parent: //ws", "parent: //ws"]);
}
