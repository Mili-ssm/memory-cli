use super::{Link, Outcome, plan::Plan, refused_existing, restamped};

fn link() -> Link {
    Link {
        part_of: "queues#basics".to_owned(),
        stamp: "u:other".to_owned(),
        text: "Queues order work.".to_owned(),
    }
}

fn planned(text: &str) -> Plan {
    Plan {
        rel: "knowledge/cache/lru.md".to_owned(),
        text: text.to_owned(),
    }
}

#[test]
fn a_note_text_python_reads_back_unchanged_is_restamped_from_memory() {
    let text = "---\nclaim: x\npart_of_hash: u:other\n---\n\nBody.\n";
    assert!(matches!(restamped(&link(), &planned(text)), Ok(Some(_))));
}

#[test]
fn a_note_text_python_reads_back_changed_is_left_to_python() {
    for text in [
        "---\r\nclaim: x\n---\n\nB\r\n",
        "\u{feff}---\nclaim: x\n---\n\nB\n",
    ] {
        assert!(
            matches!(restamped(&link(), &planned(text)), Err(Outcome::Defer(_))),
            "{text:?}"
        );
    }
}

#[test]
fn a_taken_research_folder_or_note_path_is_worded_as_python_words_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("research/2026-12-a")).unwrap();
    std::fs::create_dir_all(root.join("knowledge/cache")).unwrap();
    std::fs::write(root.join("knowledge/cache/lru.md"), "x").unwrap();
    let said = |kind, rel| refused_existing(root, kind, rel).ok().unwrap();
    assert_eq!(
        said("research", "research/2026-12-a/README.md").as_deref(),
        Some("folder research/2026-12-a already exists: choose another slug")
    );
    assert_eq!(
        said("knowledge", "knowledge/cache/lru.md").as_deref(),
        Some("knowledge/cache/lru.md already exists")
    );
    assert_eq!(said("knowledge", "knowledge/cache/new.md"), None);
    assert_eq!(said("research", "research/2026-12-b/README.md"), None);
}
