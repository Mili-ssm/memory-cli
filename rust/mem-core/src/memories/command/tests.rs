use super::{Deferral, Kind, Outcome, defer, defer_byte_exact, plus_days, strict_date};
use crate::memories::defer_unported;

#[test]
fn days_are_added_to_an_iso_date_and_stop_at_year_9999() {
    assert_eq!(plus_days("2026-12-06", 90).as_deref(), Some("2027-03-06"));
    assert_eq!(plus_days("2028-02-28", 1).as_deref(), Some("2028-02-29"));
    assert_eq!(plus_days("9999-12-31", 1), None);
}

#[test]
fn only_a_real_iso_day_is_a_date() {
    for good in ["2026-12-06", "0001-01-01", "2028-02-29"] {
        assert_eq!(strict_date(good), Some(good));
    }
    for bad in [
        "2027-02-30",
        "2027-1-1",
        "0000-01-01",
        "20270101",
        "2027-01-01 ",
        "\u{ff12}027-01-01",
        "2027-13-01",
        "",
    ] {
        assert_eq!(strict_date(bad), None, "{bad:?}");
    }
}

fn deferral(answer: Result<(), Outcome>) -> Deferral {
    match answer {
        Err(Outcome::Defer(why)) => why,
        other => panic!("not a deferral: {other:?}"),
    }
}

#[test]
fn each_constructor_carries_its_kind_and_reason() {
    assert_eq!(deferral(defer("a")), Deferral::new(Kind::Unclassified, "a"));
    assert_eq!(
        deferral(defer_unported("b")),
        Deferral::new(Kind::Unported, "b")
    );
    assert_eq!(
        deferral(defer_byte_exact("c")),
        Deferral::new(Kind::ByteExact, "c")
    );
    assert_eq!(Deferral::bare().kind, Kind::Unclassified);
    assert!(Deferral::bare().why.is_empty());
}
