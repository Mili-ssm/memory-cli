use super::{Stage, cmp_int, scope_hits, stage};
use crate::memories::{Memory, Scope};
use std::cmp::Ordering;

const TODAY: &str = "2026-12-05";

fn memory(handle: &str, claim: &str, valid_until: Option<&str>) -> Memory {
    let mut m = Memory::base(Scope::Project, handle);
    m.claim = claim.to_owned();
    m.valid_until = valid_until.map(str::to_owned);
    m
}

#[test]
fn stages_change_on_the_day_forget_after_runs_out() {
    let ended = |date| stage(&memory("m", "c", Some(date)), TODAY, Some(20));
    assert_eq!(ended("2026-12-05"), Some(Stage::Live));
    assert_eq!(ended("2026-12-04"), Some(Stage::Cold));
    assert_eq!(ended("2026-11-15"), Some(Stage::Cold)); // 20 days ago
    assert_eq!(ended("2026-11-14"), Some(Stage::Forgotten)); // 21 days ago
    assert_eq!(
        stage(&memory("m", "c", Some("2020-01-01")), TODAY, None),
        Some(Stage::Cold)
    );
}

#[test]
fn only_active_readable_memories_have_a_stage() {
    let mut m = memory("m", "c", None);
    assert_eq!(stage(&m, TODAY, Some(20)), Some(Stage::Live));
    m.status = "forgotten";
    assert_eq!(stage(&m, TODAY, Some(20)), Some(Stage::Forgotten));
    for status in ["refuted", "superseded"] {
        m.status = status;
        assert_eq!(stage(&m, TODAY, Some(20)), None);
    }
    m.status = "forgotten";
    m.error = Some("bad".to_owned());
    assert_eq!(stage(&m, TODAY, Some(20)), None);
}

#[test]
fn integers_compare_as_python_does() {
    assert_eq!(cmp_int("9", "10"), Ordering::Less);
    assert_eq!(cmp_int("10", "9"), Ordering::Greater);
    assert_eq!(cmp_int("-2", "1"), Ordering::Less);
    assert_eq!(cmp_int("-10", "-9"), Ordering::Less);
    assert_eq!(
        cmp_int(
            "123456789012345678901234567890",
            "123456789012345678901234567891"
        ),
        Ordering::Less
    );
}

#[test]
fn the_cap_counts_more_and_the_forgotten_are_counted_not_shown() {
    let loaded = vec![
        memory("a-live", "cache retry queue", None),
        memory("b-cold", "cache retry queue", Some("2026-12-01")),
        memory("c-gone", "cache retry queue", Some("2026-01-01")),
        memory("d-live", "cache retry queue", Some("2027-01-01")),
    ];
    let tokens: Vec<String> = ["cache", "retry"].map(String::from).to_vec();
    let found = scope_hits("project", &loaded, &tokens, TODAY, (2, false, Some(20)));
    let handles: Vec<_> = found.hits.iter().map(|m| m.handle.as_str()).collect();
    assert_eq!(
        (handles, found.more, found.forgotten),
        (vec!["a-live", "d-live"], 1, 1)
    );
    let all = scope_hits("project", &loaded, &tokens, TODAY, (10, true, Some(20)));
    let handles: Vec<_> = all.hits.iter().map(|m| m.handle.as_str()).collect();
    assert_eq!(
        (handles, all.more, all.forgotten),
        (vec!["a-live", "b-cold", "c-gone", "d-live"], 0, 0)
    );
}

#[test]
fn half_of_the_terms_rounded_up_must_match() {
    let loaded = vec![memory("m", "cache build", None)];
    let ask = |words: &[&str]| {
        let tokens: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        scope_hits("p", &loaded, &tokens, TODAY, (3, false, None))
            .hits
            .len()
    };
    assert_eq!(ask(&["cache", "zzz"]), 1);
    assert_eq!(ask(&["cache", "zzz", "yyy"]), 0);
    assert_eq!(ask(&["the", "it"]), 0); // stop words only
}
