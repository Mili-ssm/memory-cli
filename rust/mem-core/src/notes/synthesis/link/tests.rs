use super::{AttachRequest, Unlinked, attach_note, section_ref};
use crate::config::Env;
use crate::memories::Outcome;
use std::path::Path;

const SYNTHESIS: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nWhat.\n\n## Basics\n\nOld.\n\nSources: experience 2026-11-30\n";
const NOTE: &str = "---\nclaim: C\nupdated: '2026-12-01'\n---\n\nBody.\n";

fn store(note: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("knowledge/a")).expect("folder");
    std::fs::create_dir_all(root.join("syntheses")).expect("folder");
    std::fs::write(root.join("mem-store.yaml"), "{}\n").expect("marker");
    std::fs::write(root.join("syntheses/t.md"), SYNTHESIS).expect("synthesis");
    std::fs::write(root.join("knowledge/a/n.md"), note).expect("note");
    dir
}

fn attach(root: &Path, note: &str, target: &str) -> Outcome {
    let env = Env::from_pairs([("MEM_USAGE_LOG", "0")]);
    attach_note(&AttachRequest {
        env: &env,
        store: Some(root),
        cwd: None,
        note,
        target,
    })
}

#[test]
fn a_section_reference_gives_the_link_and_the_text() {
    let dir = store(NOTE.as_bytes());
    let linked = section_ref(dir.path(), "s:t#basics").ok().expect("found");
    assert_eq!(linked.part_of, "t#basics");
    assert_eq!(linked.text, "Old.\n\nSources: experience 2026-11-30");
}

#[test]
fn a_reference_that_names_no_section_is_refused_in_pythons_words() {
    let dir = store(NOTE.as_bytes());
    for (reference, text) in [
        (
            "s:t",
            "s:t must name an existing synthesis section: s:<handle>#<section handle>",
        ),
        (
            "s:none#basics",
            "s:none#basics must name an existing synthesis section: s:<handle>#<section handle>",
        ),
        ("s:t#none", "no section none in s:t"),
    ] {
        let Err(Unlinked::Refused(message)) = section_ref(dir.path(), reference) else {
            panic!("{reference}");
        };
        assert_eq!(message, text);
    }
}

#[test]
fn a_note_with_no_frontmatter_is_logged_and_then_refused_as_python_does() {
    let dir = store(b"Body only.\n");
    let Outcome::Done {
        stdout,
        stderr,
        code,
    } = attach(dir.path(), "n", "s:t#basics")
    else {
        panic!("answered");
    };
    assert_eq!(
        (stdout.as_str(), stderr.as_str(), code),
        ("", "mem: the note has no frontmatter\n", 2)
    );
    let log = std::fs::read_to_string(dir.path().join(".curation-log")).expect("log");
    assert!(log.contains("\"before\": \"Body only.\\n\""));
    let note = std::fs::read(dir.path().join("knowledge/a/n.md")).expect("note");
    assert_eq!(note, b"Body only.\n");
}

#[test]
fn a_synthesis_that_does_not_load_is_refused_with_the_error_python_gives_it() {
    let dir = store(NOTE.as_bytes());
    let broken = SYNTHESIS.replace("## Summary", "## Intro");
    std::fs::write(dir.path().join("syntheses/t.md"), broken).expect("synthesis");
    let Err(Unlinked::Refused(message)) = section_ref(dir.path(), "s:t#basics") else {
        panic!("refused");
    };
    assert_eq!(
        message,
        "t.md: ValueError: the first section must be `## Summary`"
    );
    std::fs::write(dir.path().join("syntheses/t.md"), "title: [oops\n").expect("synthesis");
    let Err(Unlinked::Refused(message)) = section_ref(dir.path(), "s:t#basics") else {
        panic!("refused");
    };
    assert_eq!(message, "t.md: ValueError: no YAML frontmatter");
    std::fs::write(
        dir.path().join("syntheses/t.md"),
        "---\ntitle: [oops\n---\n",
    )
    .expect("synthesis");
    let Err(Unlinked::Refused(message)) = section_ref(dir.path(), "s:t#basics") else {
        panic!("refused");
    };
    assert_eq!(message, "t.md: ParserError: while parsing a flow sequence");
}

#[test]
fn the_note_gets_the_link_and_the_log_the_old_text() {
    let dir = store(NOTE.as_bytes());
    let Outcome::Done { stdout, code, .. } = attach(dir.path(), "n", "s:t#basics") else {
        panic!("answered");
    };
    assert_eq!((stdout.as_str(), code), ("n\tpart of s:t#basics\n", 0));
    let text = std::fs::read_to_string(dir.path().join("knowledge/a/n.md")).expect("note");
    assert!(text.starts_with(
        "---\nclaim: C\nupdated: '2026-12-01'\npart_of: \"t#basics\"\npart_of_hash: \""
    ));
    let log = std::fs::read_to_string(dir.path().join(".curation-log")).expect("log");
    assert!(log.contains("\"action\": \"attach\", \"handle\": \"knowledge/a/n.md\""));
}

#[test]
fn a_note_this_port_does_not_read_as_python_does_is_left_unwritten() {
    for note in [
        b"---\nclaim: \xff\n---\n".to_vec(),
        NOTE.replace('\n', "\r\n").into_bytes(),
        [b"\xef\xbb\xbf", NOTE.as_bytes()].concat(),
    ] {
        let dir = store(&note);
        assert!(matches!(
            attach(dir.path(), "n", "s:t#basics"),
            Outcome::Defer(_)
        ));
        assert_eq!(
            std::fs::read(dir.path().join("knowledge/a/n.md")).expect("note"),
            note
        );
        assert!(!dir.path().join(".curation-log").exists());
    }
}
