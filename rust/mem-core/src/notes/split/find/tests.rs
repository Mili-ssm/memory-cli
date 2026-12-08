use super::{Candidate, Part, find};
use crate::notes::{Note, Topics};
use crate::yaml::{Profile, load};

const TOPICS: &str = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\n";

fn note(rel: &str, head: &str) -> Note {
    Note {
        kind: "knowledge",
        rel: rel.to_owned(),
        meta: load(head, Profile::Hub).unwrap(),
        body: String::new(),
        body_line: 1,
        text: String::new(),
        error: None,
        error_line: 1,
    }
}

fn five(head: &str) -> Vec<Note> {
    (0..5)
        .map(|n| note(&format!("knowledge/queue/n{n}.md"), head))
        .collect()
}

const ATTACHED: &str = "part_of: queues#basics\ntopics: [queue]";

fn run(notes: &[Note], declared: &[String]) -> Vec<Candidate> {
    let parts = [Part {
        name: "queues#basics".to_owned(),
        topics: declared,
    }];
    find(notes, &parts, &Topics::from_text(TOPICS).unwrap())
}

const NONE: [&str; 0] = [];

fn topics(found: &[Candidate]) -> Vec<&str> {
    found.iter().map(|c| c.topic.as_str()).collect()
}

#[test]
fn five_notes_on_a_descendant_topic_make_a_candidate() {
    let found = run(&five(ATTACHED), &["cache".to_owned()]);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].part.as_str(), found[0].topic.as_str()),
        ("queues#basics", "queue")
    );
    assert_eq!(found[0].notes.len(), 5);
}

#[test]
fn what_python_leaves_out_is_left_out() {
    let cache = ["cache".to_owned()];
    assert_eq!(
        topics(&run(&five(ATTACHED)[..4], &cache)),
        NONE,
        "four notes"
    );
    assert!(
        run(&five(ATTACHED), &["queue".to_owned()]).is_empty(),
        "declared"
    );
    assert!(
        run(&five(ATTACHED), &["vault".to_owned()]).is_empty(),
        "no ancestor"
    );
    assert_eq!(
        topics(&run(
            &five("part_of: queues#basics\ntopics: [vault]"),
            &cache
        )),
        NONE
    );
    assert_eq!(
        topics(&run(
            &five("part_of: queues#other\ntopics: [queue]"),
            &cache
        )),
        NONE
    );
    assert_eq!(
        topics(&run(
            &five(&format!("{ATTACHED}\nsuperseded_by: x")),
            &cache
        )),
        NONE
    );
    let mut notes = five(ATTACHED);
    notes[0].kind = "literature";
    notes[1].error = Some("broken".to_owned());
    assert_eq!(
        topics(&run(&notes, &cache)),
        NONE,
        "two are no live knowledge"
    );
}
