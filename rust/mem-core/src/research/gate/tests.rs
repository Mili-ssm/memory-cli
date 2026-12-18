use super::*;
use crate::config::Env;

/// A config folder holding a list with `lines` (none when `None`), and the terms loaded from it.
fn list(lines: Option<&str>) -> (tempfile::TempDir, Terms) {
    let folder = tempfile::tempdir().expect("a folder");
    let config = folder.path().join("agent-memory");
    std::fs::create_dir(&config).expect("a config folder");
    if let Some(lines) = lines {
        std::fs::write(config.join("forbidden-terms"), lines).expect("written");
    }
    let loaded = load_at_folder(&folder);
    (folder, loaded)
}

fn load_at_folder(folder: &tempfile::TempDir) -> Terms {
    let base = folder.path().to_str().expect("UTF-8");
    load_terms(&Env::from_pairs([("XDG_CONFIG_HOME", base)]))
}

fn refused(text: &str, terms: &Terms) -> bool {
    question_problem(text, terms).is_err()
}

fn claim_refused(text: &str, terms: &Terms) -> bool {
    let q = question_problem("What is it?", &list(None).1)
        .expect("cleared")
        .text;
    let note = Note {
        handle: "h".to_owned(),
        claim: text.to_owned(),
        scope: Scope::Global,
        origin: Origin::Other,
        chosen: Chosen::ByMemoryStep,
    };
    !web_input(&q, &[note], terms).dropped.is_empty()
}

fn both_refused(text: &str, terms: &Terms) -> bool {
    let (q, c) = (refused(text, terms), claim_refused(text, terms));
    assert_eq!(
        q, c,
        "{text:?}: the question and the claim are judged alike"
    );
    q
}

// ---- rule 1: the three states of the list ----

#[test]
fn a_list_is_readable_missing_or_unreadable() {
    let (_a, readable) = list(Some("acme\n"));
    assert_eq!(readable.state(), ListState::Readable);
    let (_b, missing) = list(None);
    assert_eq!(missing.state(), ListState::NoList);
    let (folder, _) = list(None);
    std::fs::write(
        folder.path().join("agent-memory/forbidden-terms"),
        b"ok\n\xff\n",
    )
    .expect("written");
    assert_eq!(load_at_folder(&folder).state(), ListState::Unreadable);
    // no folder to look in at all
    assert_eq!(load_terms(&Env::from_pairs([])).state(), ListState::NoList);
}

#[test]
fn a_folder_in_place_of_the_list_refuses() {
    let (folder, _) = list(None);
    std::fs::create_dir(folder.path().join("agent-memory/forbidden-terms")).expect("a folder");
    let terms = load_at_folder(&folder);
    assert_eq!(terms.state(), ListState::Unreadable);
    assert!(both_refused("What is the capital of France?", &terms));
}

#[test]
fn an_unreadable_list_refuses_everything() {
    let (folder, _) = list(None);
    std::fs::write(
        folder.path().join("agent-memory/forbidden-terms"),
        b"\xff\xfe",
    )
    .expect("written");
    let terms = load_at_folder(&folder);
    assert_eq!(
        question_problem("fine", &terms),
        Err("forbidden-terms list unreadable".to_owned())
    );
    assert!(claim_refused("fine", &terms));
}

#[test]
fn no_list_lets_text_through_and_says_so() {
    let (_folder, missing) = list(None);
    let question = question_problem("What is the capital of France?", &missing).expect("cleared");
    assert_eq!(question.notice, Some(Notice::NoTermsList));
    let note = Note {
        handle: "h".to_owned(),
        claim: "a claim".to_owned(),
        scope: Scope::Global,
        origin: Origin::Other,
        chosen: Chosen::ByMemoryStep,
    };
    let got = web_input(&question.text, &[note], &missing);
    assert_eq!(
        (got.items.len(), got.notice),
        (2, Some(Notice::NoTermsList))
    );
    let (_other, readable) = list(Some("acme\n"));
    let cleared = question_problem("What is it?", &readable).expect("cleared");
    assert_eq!(cleared.notice, None);
}

#[test]
fn a_list_with_no_term_in_it_says_so_like_a_missing_one() {
    for lines in ["", "# only a comment\n\n"] {
        let (_f, terms) = list(Some(lines));
        let question = question_problem("What is it?", &terms).expect("cleared");
        assert_eq!(question.notice, Some(Notice::NoTermsList), "{lines:?}");
    }
}

/// A home variable that is not text: the bytes `ff fe` on Unix, an unpaired surrogate (read as wide text) on
/// Windows. The test covers the system it runs on: Unix here, Windows in the Windows build of the suite.
fn not_text() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, 0xfe])
    }
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStringExt::from_wide(&[0xd800])
    }
}

#[test]
fn a_home_variable_that_is_not_text_refuses_instead_of_reading_no_list() {
    for name in ["HOME", "XDG_CONFIG_HOME"] {
        let vars = [(std::ffi::OsString::from(name), not_text())];
        let terms = load_terms(&Env::from_vars(cfg!(windows), vars));
        assert_eq!(terms.state(), ListState::Unreadable, "{name}");
        assert!(both_refused("fine", &terms), "{name}");
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::platform::{files::symlink_file, modes::chmod_file};

    #[test]
    fn a_dangling_link_in_place_of_the_config_folder_refuses() {
        let folder = tempfile::tempdir().expect("a folder");
        symlink_file(
            &folder.path().join("nowhere"),
            &folder.path().join("agent-memory"),
        )
        .expect("a link");
        let terms = load_at_folder(&folder);
        assert_eq!(terms.state(), ListState::Unreadable);
        assert!(both_refused("fine", &terms));
    }

    #[test]
    fn a_dangling_link_in_place_of_the_list_refuses() {
        let (folder, _) = list(None);
        symlink_file(
            &folder.path().join("nowhere"),
            &folder.path().join("agent-memory/forbidden-terms"),
        )
        .expect("a link");
        let terms = load_at_folder(&folder);
        assert_eq!(terms.state(), ListState::Unreadable);
        assert!(both_refused("fine", &terms));
    }

    #[test]
    fn a_folder_without_search_permission_refuses() {
        let (folder, _) = list(Some("acme\n"));
        let config = folder.path().join("agent-memory");
        let held = std::fs::File::open(&config).expect("a folder");
        chmod_file(&held, 0o000).expect("chmod");
        let terms = load_at_folder(&folder);
        let readable_anyway = std::fs::metadata(config.join("forbidden-terms")).is_ok();
        chmod_file(&held, 0o755).expect("chmod");
        if readable_anyway {
            return; // running as root: permissions do not apply
        }
        assert_eq!(terms.state(), ListState::Unreadable);
        assert!(both_refused("fine", &terms));
    }
}

// ---- rule 2: split or joined terms ----

#[test]
fn a_term_spelled_apart_or_joined_is_found() {
    let (_f, terms) = list(Some(
        "Acme Corp\nLodz Works\nOresund Bridge\nOeuvre Press\nAether Labs\n",
    ));
    for hostile in [
        "Ask about acme-corp",
        "Ask about AcmeCorp",
        "Ask about acme_corp",
        "Ask about Acme%20Corp",
        "Ask about acme%2520corp",
        "Ask about Acme\u{ad}Corp",
        "Ask about Acme\u{200b} Corp",
        "Ask about Acme\u{2060}Corp",
        "Ask about acme.corp.",
        "Ask about ACME+CORP",
        "Ask about A c m e C o r p",
        "Ask about \u{141}\u{f3}d\u{17a} Works",
        "Ask about Lodz-Works",
        "Ask about \u{d8}resund Bridge",
        "Ask about \u{153}uvre Press",
        "Ask about \u{c6}ther Labs",
        "Ask about \u{ff21}\u{ff43}\u{ff4d}\u{ff45}-Corp",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
}

#[test]
fn text_that_only_looks_close_passes() {
    let (_f, terms) = list(Some("Acme Corp\nZorbco\nsoft: Plumbus Ltd\n"));
    for harmless in [
        "Ask about acmecorporation filings",
        "Ask about Macme-corp products",
        "The face of the dial and an orb of glass",
        "Zor and bco are two words",
        "50% of the work is 100%25 done",
        "Ask about acme and a corpus of text",
        "plum bus Ltdx",
        "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442} \u{43c}\u{438}\u{440}",
        "Moscow \u{41c}\u{43e}\u{441}\u{43a}\u{432}\u{430}",
        "\u{394}\u{3bf}\u{3ba}\u{3b9}\u{3bc}\u{3ae} test",
    ] {
        assert!(!both_refused(harmless, &terms), "{harmless:?}");
    }
}

#[test]
fn a_short_term_is_found_as_the_plain_fold_finds_it_and_no_wider() {
    let (_f, terms) = list(Some("Ace\n"));
    assert!(both_refused("the ACE of spades", &terms));
    assert!(both_refused("the A\u{ad}ce", &terms));
    assert!(!both_refused("a-c-e", &terms));
}

#[test]
fn soft_terms_of_every_kind_count() {
    let (_f, terms) = list(Some(
        "soft[finding]: Widgetry\nsoft[rule]: Gizmoo\nsoft: Plumbus\n",
    ));
    for text in ["about Widgetry", "about gizmoo", "about PLUMBUS"] {
        assert!(both_refused(text, &terms), "{text:?}");
    }
}

#[test]
fn look_alike_cyrillic_and_greek_letters_are_read_as_the_latin_ones() {
    let (_f, terms) = list(Some("Zorbco\nNorth Pole\n"));
    for hostile in [
        "Zorb\u{441}o",
        "Zorb\u{3f2}o",
        "ZORB\u{421}O",
        "\u{39d}\u{3bf}rth \u{3a1}\u{3bf}le",
        "N\u{43e}rth P\u{43e}le",
        "What does Zorb%D1%81o ship?",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
    assert!(!both_refused("Zorb cool", &terms));
    let (_g, none) = list(None);
    assert!(!both_refused("Zorb\u{441}o", &none));
}

#[test]
fn a_term_in_cyrillic_or_greek_is_found_however_the_text_is_cased_or_spaced() {
    let (_f, terms) = list(Some(
        "\u{41d}\u{43e}\u{432}\u{430}\u{43a}-\u{411}\u{430}\u{43d}\u{43a}\n\u{3b1}\u{3bb}\u{3c6}\u{3b1}-\u{3b2}\u{3b7}\u{3c4}\u{3b1}\n",
    ));
    for hostile in [
        "\u{41d}\u{41e}\u{412}\u{410}\u{41a} \u{411}\u{410}\u{41d}\u{41a}",
        "\u{43d}\u{43e}\u{432}\u{430}\u{43a} \u{431}\u{430}\u{43d}\u{43a}",
        "\u{41d}\u{43e}\u{432}\u{430}\u{43a}\u{411}\u{430}\u{43d}\u{43a}",
        "\u{391}\u{39b}\u{3a6}\u{391} \u{392}\u{397}\u{3a4}\u{391}",
        "\u{3b1}\u{3bb}\u{3c6}\u{3b1} \u{3b2}\u{3b7}\u{3c4}\u{3b1}",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
    for fine in [
        "\u{43d}\u{43e}\u{432}\u{430}\u{43a} \u{43c}\u{430}\u{440}\u{43a}\u{435}\u{442}",
        "\u{3b1}\u{3bb}\u{3c6}\u{3b1} only",
    ] {
        assert!(!both_refused(fine, &terms), "{fine:?}");
    }
}

#[test]
fn the_lookalikes_k_and_dotless_i_and_letters_that_split_into_one_are_read_as_latin() {
    let (_f, terms) = list(Some("Lokal Corp\nInsight Group\nEsse Group\n"));
    for hostile in [
        "Lo\u{43a}al Corp",
        "Ins\u{131}ght Group",
        // e + diaeresis, and the Cyrillic yo that NFKD splits into the Cyrillic ie
        "\u{c9}sse Group",
        "\u{401}sse Group",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
}

#[test]
fn a_word_that_only_mixes_scripts_is_not_refused() {
    let (_f, terms) = list(Some("Zorbco\n"));
    for fine in [
        "5\u{3bc}m wide",
        "\u{394}T of 5 K",
        "a 10\u{3a9} resistor",
        "caf\u{e9} \u{43c}ap",
        "\u{435}\u{436} \u{438} \u{451}\u{436}\u{438}\u{43a}",
        "5\u{3bc}m \u{3b1}\u{3bb}\u{3c6}\u{3b1}",
    ] {
        assert!(!both_refused(fine, &terms), "{fine:?}");
    }
}

#[test]
fn letters_nfkd_keeps_whole_are_folded_for_a_whole_word_at_any_length() {
    let (_f, terms) = list(Some("Lodz\nStrasse\nDorde\nAemilia\nCoeur\nOslo\n"));
    for hostile in [
        "visit \u{141}\u{f3}d\u{17a}",
        "Stra\u{df}e",
        "STRA\u{1e9e}E",
        "\u{110}or\u{111}e",
        "\u{c6}milia",
        "C\u{153}ur",
        "\u{d8}slo",
        "\u{f8}slo",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
    for fine in [
        "Lod and Z are two words",
        "Os lo is no word",
        "L\u{f3}d is short",
    ] {
        assert!(!both_refused(fine, &terms), "{fine:?}");
    }
}

#[test]
fn a_boundary_is_a_case_or_letter_digit_change_and_a_separator_needs_no_minimum() {
    let (_f, terms) = list(Some("Acme Corp\nR2 D2\n"));
    for hostile in [
        "AcmeCorpClient",
        "see acmecorp2 now",
        "acmecorp2",
        "getAcmeCorp()",
        "R2D2",
        "my r2-d2 toy",
        "xR2D2y is a name",
    ] {
        assert!(both_refused(hostile, &terms), "{hostile:?}");
    }
    for fine in [
        "acmecorporation grows",
        "the macmecorp",
        "version v2 of the tool",
        "xr2d2y",
        "getUserName and setAcmeValue",
        "r2 and d2 are cells",
        "Corp Acme",
        "ordinary lower-case words, v2.1 and 2024",
    ] {
        assert!(!both_refused(fine, &terms), "{fine:?}");
    }
}

// ---- rule 3: secrets that only the web gate looks for ----

const JWT: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";

#[test]
fn the_secret_shapes_of_the_web_are_refused() {
    let (_f, terms) = list(None);
    let google = format!(
        "AIza{}",
        "Sy0aB-9_xYzAbCdEfGhIjKlMnOpQrStUvWx"
            .chars()
            .take(35)
            .collect::<String>()
    );
    for (text, name) in [
        (format!("use {JWT} here"), "JWT"),
        (format!("key {google}"), "Google API key"),
        ("glpat-abcdefghij0123456789".to_owned(), "GitLab token"),
        ("id ASIAABCDEFGHIJKLMNOP".to_owned(), "AWS session key id"),
        (
            "Authorization: Bearer abcdefghij0123456789".to_owned(),
            "bearer token",
        ),
        ("bearer   ABCDEFGHIJKLMNO9".to_owned(), "bearer token"),
    ] {
        assert!(both_refused(&text, &terms), "{text:?}");
        let reason = question_problem(&text, &terms).expect_err("refused");
        assert!(reason.contains(name), "{reason}");
    }
}

#[test]
fn a_secret_hidden_by_escapes_or_invisible_characters_is_refused() {
    let (_f, terms) = list(None);
    for text in [
        "Authorization: Bearer%20abcdefghij0123456789".to_owned(),
        "Bearer abcdefghij0123456789".replace("Bearer ", "Bearer%2520"),
        "glpat-abcdefghij\u{200b}0123456789".to_owned(),
        "ASIAABCDEF\u{ad}GHIJKLMNOP".to_owned(),
        JWT.replacen('.', "%2e", 1),
    ] {
        assert!(both_refused(&text, &terms), "{text:?}");
        let reason = question_problem(&text, &terms).expect_err("refused");
        assert!(reason.contains("looks like a secret"), "{text:?}: {reason}");
    }
}

#[test]
fn a_bearer_value_in_camel_case_is_a_token_even_without_a_digit() {
    let (_f, terms) = list(None);
    for secret in ["Bearer abcDefGhiJklMnoPqr", "Bearer xxxxxxxxxxxxxxxxxXxx"] {
        assert!(both_refused(secret, &terms), "{secret:?}");
    }
    for prose in [
        "Bearer authentication-header-field",
        "Bearer authentication.header.field",
        "Bearer Authentication-Header-Field",
    ] {
        assert!(!both_refused(prose, &terms), "{prose:?}");
    }
}

#[test]
fn text_near_a_secret_shape_passes() {
    let (_f, terms) = list(None);
    for harmless in [
        "an eyJ prefix is base64 for a brace",
        "eyJhbGci.short",
        "AIzaSyShort",
        "glpat-short",
        "ASIA is a continent",
        "ASIAABCDEFGHIJKLMNO",
        "Bearer authentication is common",
        "bearer   ABCDEFGHIJKLMNOP",
        "Bearer authentication-header-field",
        "the bearer of bad news",
        "Bearer token",
    ] {
        assert!(!both_refused(harmless, &terms), "{harmless:?}");
    }
}

// ---- the notes ----

#[test]
fn a_note_must_be_global_and_not_experience() {
    let (_f, terms) = list(Some("acme\n"));
    let q = question_problem("What is it?", &terms)
        .expect("cleared")
        .text;
    let note = |handle: &str, scope, origin| Note {
        handle: handle.to_owned(),
        claim: "a  fine\nclaim".to_owned(),
        scope,
        origin,
        chosen: Chosen::ByMemoryStep,
    };
    let got = web_input(
        &q,
        &[
            note("a", Scope::Global, Origin::Other),
            note("b", Scope::NotGlobal, Origin::Other),
            note("c", Scope::Global, Origin::Experience),
            note("", Scope::Global, Origin::Other),
        ],
        &terms,
    );
    let kept: Vec<&str> = got.items.iter().map(Item::key).collect();
    assert_eq!(kept, ["(question)", "a"]);
    assert_eq!(got.items[1].text(), "a fine claim");
    let why: Vec<(&str, &str)> = got
        .dropped
        .iter()
        .map(|d| (d.handle.as_str(), d.reason.as_str()))
        .collect();
    assert_eq!(
        why,
        [
            ("b", "not a global record"),
            ("c", "own experience: not sent to the web"),
            ("", "bad shape"),
        ]
    );
    // an experience note that the owner named goes; one the memory step chose does not
    let named = Note {
        chosen: Chosen::ByOwner,
        ..note("n", Scope::Global, Origin::Experience)
    };
    let got = web_input(
        &q,
        &[named, note("m", Scope::Global, Origin::Experience)],
        &terms,
    );
    let kept: Vec<&str> = got.items.iter().map(Item::key).collect();
    assert_eq!(kept, ["(question)", "n"]);
    assert_eq!(got.dropped.len(), 1);
    assert_eq!(Scope::parse("project"), Scope::NotGlobal);
    assert_eq!(Origin::parse("experience"), Origin::Experience);
}

#[test]
fn the_question_is_squashed_and_never_empty() {
    let (_f, terms) = list(Some("acme\n"));
    let cleared = question_problem("  a \n question\t ", &terms).expect("cleared");
    assert_eq!(cleared.text.as_str(), "a question");
    assert_eq!(
        question_problem(" \n ", &terms),
        Err("the question is empty".to_owned())
    );
}
