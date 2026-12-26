use super::{find_figures, with_see_also, without_urls};

#[test]
fn figures_are_found_as_the_regex_finds_them() {
    assert_eq!(
        find_figures("a 12 and 3.5% or -4,000 x"),
        ["12", "3.5%", "-4,000"]
    );
    // a digit run followed by a word character backtracks, then fails
    assert_eq!(find_figures("12ab x9 _7"), Vec::<&str>::new());
    // the group backtracks to the shorter match
    assert_eq!(find_figures("1.5x"), ["1"]);
    assert_eq!(find_figures("v1.2.3 (2026-01-02)"), ["2026", "01", "02"]);
    assert_eq!(find_figures("a-5 +6"), ["5", "+6"]);
    assert_eq!(find_figures("50%x"), ["50"]);
}

#[test]
fn urls_are_dropped_up_to_a_space_or_bracket() {
    assert_eq!(without_urls("see https://a.b/c?d=1 now"), "see  now");
    assert_eq!(without_urls("http://<x>"), "http://<x>");
    assert_eq!(without_urls("ftp://x https://"), "ftp://x https://");
}

#[test]
fn the_link_goes_before_the_sources_line() {
    assert_eq!(
        with_see_also("Body.\n\nSources: [a](b)\n", "H", "x.md#h"),
        "Body.\n\nSee also: [H](x.md#h)\n\nSources: [a](b)\n"
    );
    assert_eq!(
        with_see_also("Body.  \n\n", "H", "x.md#h"),
        "Body.\n\nSee also: [H](x.md#h)"
    );
}

#[test]
fn a_figure_next_to_an_accented_letter_is_counted() {
    let found = super::figures("café 4 ítems https://example.org/é9 y más");
    assert_eq!(
        found,
        std::collections::HashMap::from([("4".to_owned(), 1)])
    );
}
