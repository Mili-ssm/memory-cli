import datetime
import random
from typing import TypedDict, Unpack

from memory_cli.memories import records
from support.store import TODAY, put

OBSERVED_AFTER_UPDATE = 4  # the `observed` count the update test writes
MIN_REFUTED_PAIRS = 2  # fewer refuted pairs would make the old/new comparison trivial
LIVE_TOKENIZATIONS = 10  # claims of the live memories in the `_abc` fixture plus its extras
BUDGET_TOKENIZATIONS = 2  # a budget of 1 lets at most this many claims be tokenized


class MemFields(TypedDict, total=False):
    status: str
    created: datetime.date
    refuted: datetime.date | None


def test_update_keeps_unknown_keys_and_body_and_removes_none(tmp_path):
    path = put(
        tmp_path,
        "123",
        "Alpha beta gamma.",
        body="Body text.\n",
        extra="reviewed: '2026-01-01'\nold: x\n",
    )
    m = records.load_memories(tmp_path, "project")[0]
    out = records.update(m, TODAY, observed=4, old=None, new_key=TODAY)
    text = path.read_text()
    assert (
        "reviewed: '2026-01-01'" in text
        and "old:" not in text
        and f"new_key: '{TODAY.isoformat()}'" in text
    )
    assert (
        text.endswith("---\nBody text.\n")
        and out.observed == OBSERVED_AFTER_UPDATE
        and out.body == "Body text.\n"
    )
    assert not list(tmp_path.glob(".*.tmp"))


def test_pairs_lists_near_copy_and_negation_not_unrelated_nor_dead(tmp_path):
    ms = [
        records.Memory(
            "project", tmp_path / f"{h}.md", h, "lesson", c, TODAY, 1, st, None, None, [], "", None
        )
        for h, c, st in [
            ("a", "Retries need idempotency keys on every payment call", "active"),
            ("b", "Retries need idempotency keys on every payment call always", "active"),
            ("c", "Retries never need idempotency keys on every payment call", "active"),
            ("d", "Pottery glaze firing temperature chart", "active"),
            ("e", "Retries need idempotency keys on every payment call", "forgotten"),
        ]
    ]
    got = records.pairs(ms, TODAY, tokenize=records.tokenize)
    names = {(a.handle, b.handle) for a, b, _ in got}
    assert ("a", "b") in names and ("a", "c") in names
    assert not any("d" in n or "e" in n for n in names)
    assert [s for *_, s in got] == sorted((s for *_, s in got), reverse=True)


def _mem(tmp_path, h, claim, **fields: Unpack[MemFields]):
    status = fields.get("status", "active")
    created = fields.get("created", TODAY)
    return records.Memory(
        "project",
        tmp_path / f"{h}.md",
        h,
        "lesson",
        claim,
        created,
        1,
        status,
        None,
        None,
        [],
        "",
        None,
        refuted=fields.get("refuted"),
    )


def _old_pairs(memories, today, *, tokenize):
    """A copy of the implementation before the search took `among` and `budget`."""
    live = sorted((m for m in memories if records.is_live(m, today)), key=lambda m: m.handle)
    tokens = [tokenize(m.claim) for m in live]
    found = []
    for i, a in enumerate(live):
        for j in range(i + 1, len(live)):
            score = max(
                records.containment(tokens[i], set(tokens[j])),
                records.containment(tokens[j], set(tokens[i])),
            )
            if (
                score >= records.STRONG
                and live[j].handle not in a.distinct_from
                and a.handle not in live[j].distinct_from
            ):
                found.append((a, live[j], score))
    found.sort(key=lambda t: (-t[2], t[0].handle, t[1].handle))
    return found


def test_pairs_unchanged_without_new_arguments(tmp_path):
    base = "Retries need idempotency keys on every payment call"
    claims = []
    for n in range(6):
        claims += [
            f"{base} version{n}",
            f"{base} never version{n}",
            f"Glaze number{n} firing chart for kiln{n} pottery",
        ]
    claims += [f"Unrelated topic{n} words alpha{n} beta{n} gamma{n}" for n in range(12)]
    ms = [_mem(tmp_path, f"m{n:02d}", c) for n, c in enumerate(claims)]
    ms[1] = records.replace(ms[1], distinct_from=["m00"])
    got = records.pairs(ms, TODAY, tokenize=records.tokenize)
    assert got and got == _old_pairs(ms, TODAY, tokenize=records.tokenize)


def _abc(tmp_path):
    ms = [
        _mem(tmp_path, "a", "Retries need idempotency keys on every payment call"),
        _mem(tmp_path, "b", "Retries need idempotency keys on every payment call always today"),
        _mem(tmp_path, "c", "Retries need idempotency keys on every payment call always today now"),
    ]
    ms += [_mem(tmp_path, f"x{n}", f"Unrelated topic{n} words alpha{n} beta{n}") for n in range(7)]
    return ms


def test_pairs_among_compares_only_pairs_with_a_listed_memory(tmp_path):
    ms = _abc(tmp_path)
    allp = {(a.handle, b.handle) for a, b, _ in records.pairs(ms, TODAY, tokenize=records.tokenize)}
    assert {("a", "b"), ("b", "c"), ("a", "c")} <= allp
    got = records.pairs(ms, TODAY, tokenize=records.tokenize, among=["c"])
    assert {(a.handle, b.handle) for a, b, _ in got} == {("a", "c"), ("b", "c")}
    both = records.pairs(ms, TODAY, tokenize=records.tokenize, among=["b", "c"])
    assert sorted((a.handle, b.handle) for a, b, _ in both) == [("a", "b"), ("a", "c"), ("b", "c")]


def test_pairs_budget_stops_and_reports(tmp_path):
    ms = _abc(tmp_path)
    budget = records.Budget(1)
    got = records.pairs(ms, TODAY, tokenize=records.tokenize, among=["a", "x0"], budget=budget)
    assert budget.left == 0 and budget.exhausted and len(got) <= 1
    roomy = records.Budget(10_000)
    records.pairs(ms, TODAY, tokenize=records.tokenize, among=["a", "x0"], budget=roomy)
    assert roomy.left == 10_000 - 17 and not roomy.exhausted  # 9 partners of a, 8 more of x0
    exact = records.Budget(17)
    records.pairs(ms, TODAY, tokenize=records.tokenize, among=["a", "x0"], budget=exact)
    assert exact.left == 0 and not exact.exhausted  # used up with nothing left to compare


def test_refuted_pairs_among_and_budget(tmp_path):
    ms = [
        _mem(
            tmp_path,
            "r",
            "Retries need idempotency keys on every payment call",
            status="refuted",
            created=TODAY - datetime.timedelta(days=5),
            refuted=TODAY - datetime.timedelta(days=3),
        ),
        _mem(tmp_path, "a", "Retries need idempotency keys on every payment call again"),
        _mem(tmp_path, "b", "Retries need idempotency keys on every payment call once more"),
    ]
    assert [
        (a.handle, r.handle)
        for a, r, _ in records.refuted_pairs(ms, TODAY, tokenize=records.tokenize)
    ] == [("a", "r"), ("b", "r")]
    only = records.refuted_pairs(ms, TODAY, tokenize=records.tokenize, among=["b"])
    assert [(a.handle, r.handle) for a, r, _ in only] == [("b", "r")]
    budget = records.Budget(1)
    got = records.refuted_pairs(
        ms, TODAY, tokenize=records.tokenize, among=["a", "b"], budget=budget
    )
    assert len(got) == 1 and budget.left == 0 and budget.exhausted


def _old_refuted_pairs(memories, today, *, tokenize):
    """A copy of the implementation before the search took `among` and `budget`."""
    live = sorted((m for m in memories if records.is_live(m, today)), key=lambda m: m.handle)
    dead = sorted(
        (m for m in memories if m.error is None and m.status == "refuted"), key=lambda m: m.handle
    )
    found = []
    for a in live:
        ta = tokenize(a.claim)
        for r in dead:
            if r.handle in a.distinct_from or a.handle in r.distinct_from:
                continue
            since = r.refuted or r.created
            if a.created is None or (since is not None and a.created <= since):
                continue
            tr = tokenize(r.claim)
            score = max(records.containment(ta, set(tr)), records.containment(tr, set(ta)))
            if score >= records.STRONG:
                found.append((a, r, score))
    found.sort(key=lambda t: (-t[2], t[0].handle, t[1].handle))
    return found


def _refuted_fixture(tmp_path):
    base = "Retries need idempotency keys on every payment call"
    old = TODAY - datetime.timedelta(days=9)
    ms = []
    for n in range(4):
        ms.extend([
            _mem(
                tmp_path,
                f"r{n}",
                f"{base} version{n}",
                status="refuted",
                created=old,
                refuted=TODAY - datetime.timedelta(days=3 + n),
            ),
            _mem(
                tmp_path,
                f"a{n}",
                f"{base} never version{n}",
                created=TODAY - datetime.timedelta(days=n),
            ),
        ])
    ms.extend([
        _mem(tmp_path, "older", f"{base} version1", created=old - datetime.timedelta(days=1)),
        _mem(tmp_path, "same", f"{base} version2 again", created=old),
        *[_mem(tmp_path, f"x{n}", f"Unrelated topic{n} words alpha{n} beta{n}") for n in range(5)],
    ])
    ms[1] = records.replace(ms[1], distinct_from=["r0"])
    return ms


def test_refuted_pairs_unchanged_without_new_arguments(tmp_path):
    ms = _refuted_fixture(tmp_path)
    got = records.refuted_pairs(ms, TODAY, tokenize=records.tokenize)
    assert len(got) > MIN_REFUTED_PAIRS and got == _old_refuted_pairs(
        ms, TODAY, tokenize=records.tokenize
    )


def _counting(calls):
    def tokenize(text):
        calls.append(text)
        return records.tokenize(text)

    return tokenize


def test_pairs_tokenizes_once_per_live_memory(tmp_path):
    ms = [*_abc(tmp_path), _mem(tmp_path, "gone", "Pottery glaze chart", status="forgotten")]
    calls = []
    records.pairs(ms, TODAY, tokenize=_counting(calls))
    assert len(calls) == LIVE_TOKENIZATIONS


def test_refuted_pairs_tokenizes_each_claim_at_most_once(tmp_path):
    ms = _refuted_fixture(tmp_path)
    live = [m for m in ms if records.is_live(m, TODAY)]
    dead = [m for m in ms if m.status == "refuted"]
    calls = []
    records.refuted_pairs(ms, TODAY, tokenize=_counting(calls))
    assert len(calls) <= len(live) + len(dead)
    calls.clear()
    records.refuted_pairs(ms, TODAY, tokenize=_counting(calls), among=["a3"])
    assert len(calls) <= 1 + len(dead)
    calls.clear()
    records.refuted_pairs(
        ms, TODAY, tokenize=_counting(calls), among=["x0"], budget=records.Budget(1)
    )
    assert len(calls) <= BUDGET_TOKENIZATIONS


def test_differing_words_drops_stopwords_and_keeps_negations():
    assert records.differing_words("the cache is warm", "cache is not warm") == ["not"]
    assert records.differing_words("retry 3 times", "retry 5 times") == ["3", "5"]
    assert records.differing_words("the cache is warm", "a cache is warm") == []


def d_(n):
    return TODAY - datetime.timedelta(days=n)


def test_pairs_skips_distinct_and_refuted_pairs_are_listed_apart(tmp_path):
    ms = [
        records.Memory(
            "project",
            tmp_path / f"{h}.md",
            h,
            "lesson",
            c,
            TODAY if st == "active" else d_(3),
            1,
            st,
            None,
            None,
            [],
            "",
            None,
            distinct_from=d,
        )
        for h, c, st, d in [
            ("a", "Retries need idempotency keys on every payment call", "active", ["b"]),
            ("b", "Retries need idempotency keys on every payment call always", "active", []),
            ("r", "Retries need idempotency keys on every payment call", "refuted", []),
        ]
    ]
    assert records.pairs(ms, TODAY, tokenize=records.tokenize) == []
    got = records.refuted_pairs(ms, TODAY, tokenize=records.tokenize)
    assert [(a.handle, b.handle) for a, b, _ in got] == [("a", "r"), ("b", "r")]


def test_refuted_pairs_list_only_memories_written_after_the_refutation(tmp_path):
    def pair(live_created, refuted, r_created):
        ms = [
            records.Memory(
                "project",
                tmp_path / "a.md",
                "a",
                "lesson",
                "Retries need keys",
                live_created,
                1,
                "active",
                None,
                None,
                [],
                "",
                None,
            ),
            records.Memory(
                "project",
                tmp_path / "r.md",
                "r",
                "lesson",
                "Retries need keys",
                r_created,
                1,
                "refuted",
                None,
                None,
                [],
                "",
                None,
                refuted=refuted,
            ),
        ]
        return records.refuted_pairs(ms, TODAY, tokenize=records.tokenize)

    assert len(pair(d(1), d(3), d(9))) == 1
    assert pair(d(3), d(3), d(9)) == [] and pair(d(5), d(3), d(9)) == []
    assert len(pair(d(1), None, d(3))) == 1 and pair(d(3), None, d(3)) == []


def test_state_memory_without_valid_until_expires_after_30_days(tmp_path):
    m = records.write_memory(
        tmp_path, "project", kind="state", claim="Migration window is open", body="", today=TODAY
    )
    assert m.valid_until == TODAY + datetime.timedelta(days=30)
    n = records.write_memory(
        tmp_path,
        "project",
        kind="state",
        claim="Other window is open",
        body="",
        today=TODAY,
        valid_until=TODAY + datetime.timedelta(days=5),
    )
    assert n.valid_until == TODAY + datetime.timedelta(days=5)
    assert (
        f"valid_until: '{(TODAY + datetime.timedelta(days=30)).isoformat()}'" in m.path.read_text()
    )


# amendment D: when a pass is due


def d(n):
    return TODAY - datetime.timedelta(days=n)


def _brute_pairs(ms, floor):
    """The definition of `pairs_by`: every pair of live memories scored by containment in both directions."""
    live = sorted(ms, key=lambda m: m.handle)
    found = []
    for i, a in enumerate(live):
        for b in live[i + 1 :]:
            if b.handle in a.distinct_from or a.handle in b.distinct_from:
                continue
            score = max(
                records.containment(records.tokenize(a.claim), records.tokenize(b.claim)),
                records.containment(records.tokenize(b.claim), records.tokenize(a.claim)),
            )
            if score >= floor:
                found.append((a.handle, b.handle, score))
    return sorted(found, key=lambda t: (-t[2], t[0], t[1]))


def test_pairs_by_matches_the_all_pairs_definition_at_any_floor(tmp_path):
    rng = random.Random(7)
    vocab = [f"w{n}" for n in range(14)] + [
        "the",
        "of",
        "2026",
    ]  # stop words and digits are no terms
    ms = [
        _mem(tmp_path, f"m{n:02d}", " ".join(rng.choices(vocab, k=rng.randint(1, 7))))
        for n in range(40)
    ]
    ms[3].distinct_from = [ms[4].handle]
    for floor in (0.01, 0.34, 0.5, 0.6, 0.67, 1.0, 1.5):
        got = records.pairs_by(ms, TODAY, records.tokenize, records.PairSearch(floor=floor))
        assert [(a.handle, b.handle, s) for a, b, s in got] == _brute_pairs(ms, floor)
    zero = records.pairs_by(ms, TODAY, records.tokenize, records.PairSearch(floor=0.0))
    assert len(zero) == len(_brute_pairs(ms, 0.0))


def test_tokenize_gives_the_same_tokens_for_ascii_and_accented_text():
    assert records.tokenize("García Café café, ABC-123") == [
        "garcia",
        "cafe",
        "cafe",
        "abc",
        "123",
    ]
    assert records.tokenize("Plain ASCII, Tokens-42!") == ["plain", "ascii", "tokens", "42"]
