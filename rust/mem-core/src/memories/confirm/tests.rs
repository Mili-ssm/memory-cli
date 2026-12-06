use super::plus_days;

#[test]
fn days_are_added_to_an_iso_date_and_stop_at_year_9999() {
    assert_eq!(plus_days("2026-12-06", 90).as_deref(), Some("2027-03-06"));
    assert_eq!(plus_days("2028-02-28", 1).as_deref(), Some("2028-02-29"));
    assert_eq!(plus_days("9999-12-31", 1), None);
}
