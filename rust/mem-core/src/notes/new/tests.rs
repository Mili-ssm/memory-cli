use super::{Link, Outcome, plan::Plan, restamped};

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
