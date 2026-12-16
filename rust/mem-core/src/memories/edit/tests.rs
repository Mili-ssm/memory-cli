use super::{links, shrink_refusal};

#[test]
fn links_are_the_targets_of_label_target_pairs() {
    assert_eq!(
        links("see [a](x.md), [b c](y z) and [d](http://e) [](f) [g]() [h](i"),
        ["x.md", "http://e", "f"]
    );
    assert_eq!(links("[a](b"), [] as [&str; 0]);
    assert_eq!(links("[[a](b)"), ["b"]);
}

#[test]
fn a_claim_that_drops_words_or_links_is_refused() {
    let old = "one two three four five six seven eight nine ten";
    assert_eq!(shrink_refusal(old, old, false), None);
    assert_eq!(
        shrink_refusal(old, "one two three four five six seven eight nine", false),
        None
    );
    assert_eq!(
        shrink_refusal(old, "one two three four five six seven", false),
        Some("the new text drops 3 words; use --shrink if that is meant.".to_owned())
    );
    assert_eq!(
        shrink_refusal("a [x](p) b [y](q) [z](p)", "a b c d e f", false),
        Some("the new text drops the links p, q; use --shrink if that is meant.".to_owned())
    );
    assert_eq!(
        shrink_refusal("a b c d e [x](p)", "a b c", false),
        Some(
            "the new text drops 3 words and the links p; use --shrink if that is meant.".to_owned()
        )
    );
}

#[test]
fn a_body_that_drops_a_sentence_is_refused_but_a_claim_is_not_judged_by_sentences() {
    let old =
        "The first long sentence has seven words. The second long sentence has seven words too.";
    let new =
        "The second long sentence has seven words too. The first long sentence has seven words.";
    assert_eq!(shrink_refusal(old, new, true), None);
    let swapped =
        "The first long sentence has seven words. A different closing sentence appears right here.";
    assert_eq!(
        shrink_refusal(old, swapped, true),
        Some(
            "the new text drops 1 words and 1 sentences; use --shrink if that is meant.".to_owned()
        )
    );
    assert_eq!(shrink_refusal(old, swapped, false), None);
}
