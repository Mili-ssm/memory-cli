"""Renewal (D7): observing a memory moves its end date to `today + lifetime of its kind`, never earlier."""

import datetime

from memory_cli.memories import lifetimes, records
from memory_cli.memories.write import renewed

DAY0 = datetime.date(2026, 1, 1)


def day(n):
    return DAY0 + datetime.timedelta(days=n)


def table(text):
    return lifetimes.merged([("store", f"lifetimes: {text}\n")])


def seed(tmp_path, kind="finding", **extra):
    extra.setdefault("sources", ["session a"] if kind in {"finding", "document"} else [])
    return records.write_memory(
        tmp_path, "project", kind=kind, claim="A claim.", body="", today=DAY0, **extra
    )


def test_a_finding_observed_on_day_80_ends_on_day_170(tmp_path):
    m = seed(tmp_path)
    assert m.valid_until == day(90)
    assert records.observe(m, day(80), lifetimes.Lifetimes.builtin()).valid_until == day(170)


def test_a_later_date_than_the_renewal_is_kept(tmp_path):
    m = seed(tmp_path, valid_until=day(200))
    assert records.observe(m, day(10), lifetimes.Lifetimes.builtin()).valid_until == day(200)


def test_observe_without_settings_uses_the_built_in_table(tmp_path):
    assert records.observe(seed(tmp_path), day(80)).valid_until == day(170)


def test_a_manual_date_and_a_manual_no_date_are_never_renewed(tmp_path):
    dated = seed(tmp_path, valid_until=day(5), valid_until_set="manual")
    assert records.observe(dated, day(80)).valid_until == day(5)
    free = seed(tmp_path, valid_until=None, valid_until_set="manual")
    after = records.observe(free, day(80))
    assert after.valid_until is None and after.valid_until_set == "manual"


def test_a_record_without_a_date_gains_one_only_when_its_kind_has_a_lifetime(tmp_path):
    configured, built_in = seed(tmp_path, kind="lesson"), seed(tmp_path / "b", kind="lesson")
    assert configured.valid_until is None
    assert records.observe(configured, day(40), table("{lesson: 365}")).valid_until == day(405)
    assert records.observe(built_in, day(40), lifetimes.Lifetimes.builtin()).valid_until is None


def test_a_settings_change_after_the_write_moves_nothing_until_the_observation(tmp_path):
    m = seed(tmp_path)
    assert m.valid_until == day(90)
    assert renewed(m, day(0), table("{finding: 10}")) == {}  # a shorter lifetime never shortens
    assert records.observe(m, day(1), table("{finding: 365}")).valid_until == day(366)


def test_a_transcript_record_is_not_renewed_by_its_kind(tmp_path):
    m = seed(tmp_path, kind="finding", origin="transcript", weight="medium")
    assert renewed(m, day(80), lifetimes.Lifetimes.builtin()) == {}
    kept = records.observe(m, day(80))
    assert kept.valid_until == m.valid_until


def test_add_sighting_with_a_counted_source_renews_nothing(tmp_path):
    m = seed(tmp_path, kind="lesson", origin="transcript", weight="medium", sources=["session a"])
    again, added = records.add_sighting(m, "session a", day(30), lifetimes=table("{lesson: 365}"))
    assert not added and again.valid_until == m.valid_until


def test_add_sighting_with_a_counted_plain_source_on_a_finding_renews_nothing(tmp_path):
    m = seed(tmp_path, kind="finding", sources=["session a"])
    again, added = records.add_sighting(m, "session a", day(30), lifetimes=table("{finding: 365}"))
    assert not added and again.valid_until == m.valid_until == day(90)
