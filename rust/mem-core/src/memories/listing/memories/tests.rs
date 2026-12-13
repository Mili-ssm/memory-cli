use super::{Options, Shape, Which, continue_command, more_line, page_size, quoted};

fn options() -> Options {
    Options {
        which: Which::Project,
        kind: None,
        dead: false,
        quarantine: false,
        shape: Shape::default(),
        limit: None,
        offset: 0,
    }
}

#[test]
fn a_word_is_quoted_as_shlex_does() {
    assert_eq!(quoted("demo-1.x"), "demo-1.x");
    assert_eq!(quoted("two words"), "'two words'");
    assert_eq!(quoted("it's"), "'it'\"'\"'s'");
    assert_eq!(quoted(""), "''");
}

#[test]
fn the_page_is_fifty_unless_a_limit_a_kind_or_names_say_otherwise() {
    assert_eq!(page_size(&options()), Some(50));
    assert_eq!(
        page_size(&Options {
            limit: Some(0),
            ..options()
        }),
        None
    );
    assert_eq!(
        page_size(&Options {
            limit: Some(7),
            ..options()
        }),
        Some(7)
    );
    assert_eq!(
        page_size(&Options {
            kind: Some("state".into()),
            ..options()
        }),
        None
    );
}

#[test]
fn the_next_page_repeats_the_scope_filters_and_form() {
    let asked = Options {
        which: Which::Named("my proj".into()),
        kind: Some("lesson".into()),
        dead: true,
        quarantine: false,
        shape: Shape {
            names: true,
            pretty: true,
            full: false,
        },
        limit: Some(3),
        offset: 0,
    };
    assert_eq!(
        continue_command(&asked, 3),
        "mem memories --project 'my proj' --dead --names --pretty --kind lesson --limit 3 --offset 3"
    );
    assert_eq!(
        more_line(&options(), 1, 50),
        "-- 1 more memory; --names lists them all by handle; continue with: mem memories --offset 50"
    );
}
