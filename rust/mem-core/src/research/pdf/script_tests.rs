//! The reader against a shell script that stands in for `pdftotext` (Unix): flooding, hanging and failing children.
#![cfg(unix)]

use super::*;

/// A reader that is `sh -c <script>`; the real arguments arrive as `"$@"`.
fn script(body: &str) -> Pdftotext {
    Pdftotext {
        launch: ["/bin/sh", "-c", body, "pdftotext"]
            .map(str::to_owned)
            .into(),
    }
}

const HALF: Duration = Duration::from_millis(500);
const LONG: Duration = Duration::from_secs(20);
const FILL: &str = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";

#[test]
fn a_reader_that_behaves_gives_its_text_in_a_boxed_run() {
    // arguments, an empty folder and an environment without `HOME`
    let reader = script(
        r#"[ "$*" = "-l 200 -q -enc UTF-8 - -" ] && set -- * && [ "$1" = "*" ] && [ -z "${HOME+x}" ] && printf 'fine text'"#,
    );
    assert_eq!(reader.read(b"%PDF", LONG).unwrap(), "fine text");
}

#[test]
fn a_flood_on_standard_output_is_cut_and_not_checked() {
    let reader = script(&format!(
        "s={FILL}; while :; do printf '%s%s%s%s%s%s%s%s%s%s%s%s%s%s%s%s' $s $s $s $s $s $s $s $s $s $s $s $s $s $s $s $s; done"
    ));
    assert_eq!(
        reader.read(b"%PDF", LONG),
        Err(not_checked(" (output too large)"))
    );
}

#[test]
fn a_flood_on_standard_error_is_cut_and_not_checked() {
    let reader = script(&format!(
        "s={FILL}; printf ok; while :; do printf '%s%s%s%s%s%s%s%s%s%s' $s $s $s $s $s $s $s $s $s $s >&2; done"
    ));
    assert_eq!(
        reader.read(b"%PDF", LONG),
        Err(not_checked(" (output too large)"))
    );
}

#[test]
fn a_reader_that_hangs_is_killed_at_the_time_left() {
    let reader = script("while :; do :; done");
    let started = Instant::now();
    assert_eq!(
        reader.read(b"%PDF", HALF),
        Err(not_checked(" (TimeoutExpired)"))
    );
    assert!(started.elapsed() < LONG);
}

#[test]
fn a_reader_that_exits_non_zero_or_with_nothing_is_not_checked() {
    for body in ["printf 'some text'; exit 3", "exit 0", "kill -9 $$"] {
        assert_eq!(
            script(body).read(b"%PDF", LONG),
            Err(not_checked(" unreadable")),
            "{body}"
        );
    }
}
