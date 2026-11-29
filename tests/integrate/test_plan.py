import pytest
from memory_cli.integrate.answers import answer_lines
from memory_cli.integrate.plan import Offered, PartInfo, agreed, ignored_lines, placement_rows
from memory_cli.integrate.rows import Row

FP = "ab12cd34ef"
TARGET = "s:alpha#basics"
UNITS = 2
ROW = f"n1 | {TARGET} | append | {FP}"


def _offered(*notes: str, units: int = UNITS) -> Offered:
    return Offered(frozenset(notes or ("n1",)), {TARGET: PartInfo(FP, units)})


@pytest.mark.parametrize(
    ("line", "offered_notes", "refused_reason"),
    [
        pytest.param(
            f"n1 | {TARGET} | unit 9 | {FP}",
            ("n1",),
            ["n1: no such unit 9"],
            id="test_placement_rows_drop_unoffered_unit",
        ),
        pytest.param(
            f"n1 | {TARGET} | unit {UNITS + 1} | {FP}",
            ("n1",),
            [f"n1: no such unit {UNITS + 1}"],
            id="test_placement_rows_drop_unit_one_past_the_end",
        ),
        pytest.param(
            f"n1 | {TARGET} | unit 0 | {FP}",
            ("n1",),
            ["malformed row"],
            id="test_placement_rows_drop_unit_zero_as_malformed",
        ),
        pytest.param(
            f"n1 | {TARGET} | append | {FP} please",
            ("n1",),
            ["malformed row"],
            id="test_placement_rows_drop_a_row_parse_rows_rejects",
        ),
        pytest.param(
            f"n1 | s:beta#other | unit 1 | {FP}",
            ("n1",),
            ["n1: part not offered"],
            id="test_part_not_offered_is_distinct_from_unit_range",
        ),
        pytest.param(
            f"n9 | {TARGET} | append | {FP}",
            ("n1",),
            ["n9: not offered"],
            id="test_note_not_offered",
        ),
        pytest.param(
            f"n1 | s:beta#other | append | {FP}",
            ("n1",),
            ["n1: part not offered"],
            id="test_part_not_offered",
        ),
        pytest.param(
            f"n1 | {TARGET} | append | 0123456789",
            ("n1",),
            ["n1: part changed since it was read"],
            id="test_part_changed_since_read",
        ),
        pytest.param(
            f"--owner-approved | {TARGET} | append | {FP}",
            ("--owner-approved",),
            ["malformed row"],
            id="test_placement_row_with_dash_note_is_refused",
        ),
    ],
)
def test_placement_rows_refuse(line, offered_notes, refused_reason):
    rows, refused = placement_rows([line], _offered(*offered_notes))
    assert rows == [] and refused == refused_reason


@pytest.mark.parametrize(
    "texts",
    [
        pytest.param(
            (
                "I think n1 belongs to basics.",
                f"n1 | {TARGET} | append | {FP}\nand also this",
                "",
            ),
            id="test_malformed_answer_plans_nothing",
        ),
        pytest.param(
            (
                f"none\nn1 | {TARGET} | append | {FP}",
                f"n1 | {TARGET} | append | {FP}\nnone",
            ),
            id="test_none_with_rows_is_a_contradiction",
        ),
        pytest.param(
            (
                f"```n1 | {TARGET} | append | {FP}",
                f"```\nn1 | {TARGET} | append | {FP}\n```x y",
            ),
            id="test_fence_glued_row_refuses_the_whole_answer",
        ),
        pytest.param(
            (f"n1 | {TARGET} | append | {FP} because it fits",),
            id="test_row_with_trailing_prose_refuses_the_answer",
        ),
    ],
)
def test_answer_lines_refuses(texts):
    for text in texts:
        assert answer_lines(text) is None, text


@pytest.mark.parametrize(
    "text",
    [
        pytest.param(f"```\r\n{ROW}\r\n```\r\n", id="test_crlf_answer_is_accepted"),
        pytest.param(f"```text\n{ROW}\n```", id="test_language_tagged_fence_is_accepted"),
    ],
)
def test_answer_lines_accepts_a_fence_variant(text):
    assert answer_lines(text) == [ROW]


def test_answer_lines_tolerates_fences_and_none():
    assert answer_lines("```\nnone\n```") == ["none"]


def test_offered_notes_are_matched_whole_not_as_substrings():
    assert isinstance(_offered("n1").notes, frozenset)
    rows, refused = placement_rows([f"n | {TARGET} | append | {FP}"], _offered("n1"))
    assert rows == [] and refused == ["n: not offered"]


def test_none_alone_is_valid():
    assert answer_lines("none") == ["none"]
    assert answer_lines("none\nnone") == ["none", "none"]


def test_note_placed_twice():
    lines = [f"n1 | {TARGET} | append | {FP}", f"n1 | {TARGET} | unit 1 | {FP}"]
    rows, refused = placement_rows(lines, _offered())
    assert rows == [Row("n1", TARGET, "append", None, FP)]
    assert refused == ["n1: placed twice"]


def test_none_and_comments_produce_nothing():
    assert placement_rows(["none", "# nothing fits"], _offered()) == ([], [])


def test_valid_unit_row_is_kept():
    rows, refused = placement_rows([f"n1 | {TARGET} | unit 2 | {FP}"], _offered())
    assert rows == [Row("n1", TARGET, "unit", 2, FP)] and refused == []


def test_fenced_answer_end_to_end():
    lines = answer_lines(f"```\nn1 | {TARGET} | append | {FP}\nn2 | {TARGET} | unit 5 | {FP}\n```")
    assert lines is not None
    rows, refused = placement_rows(lines, _offered("n1", "n2"))
    assert rows == [Row("n1", TARGET, "append", None, FP)]
    assert refused == ["n2: no such unit 5"]


def test_comment_only_answer_decides_nothing():
    assert answer_lines("# nothing fits\n# really") is None
    assert answer_lines(f"# note\nn1 | {TARGET} | append | {FP}") is not None
    assert answer_lines("# note\nnone") == ["# note", "none"]


def _proposed() -> list[Row]:
    return [Row("n1", TARGET, "append", None, FP), Row("n2", TARGET, "unit", 1, FP)]


R1 = f"n1 | {TARGET} | append | {FP}"
R2 = f"n2 | {TARGET} | unit 1 | {FP}"


def test_agreed_accepts_a_row_label():
    assert agreed(_proposed(), f"row: {R1}\n  ROW:  {R2}") == _proposed()


def test_agreed_ignores_a_cut_line_and_keeps_the_rest():
    cut = f"{TARGET} | append | {FP}"
    answer = f"{cut}\n{R2}"
    assert agreed(_proposed(), answer) == [_proposed()[1]]
    assert ignored_lines(_proposed(), answer) == [cut]


def test_agreed_never_accepts_a_row_not_proposed():
    other = f"n3 | {TARGET} | append | {FP}"
    assert agreed(_proposed(), f"{other}\n{R1}") == [_proposed()[0]]
    assert agreed(_proposed(), other) is None


def test_agreed_none_is_empty_and_none_with_a_row_is_void():
    assert agreed(_proposed(), "none") == []
    assert (
        agreed(_proposed(), "# why\nnone") is None
    )  # a `#` line may be a heading: it voids a check answer
    assert agreed(_proposed(), f"none\n{R1}") is None


def test_agreed_garbage_or_empty_decides_nothing():
    assert agreed(_proposed(), "I think n1 fits.\nand more") is None
    assert agreed(_proposed(), "") is None
    assert agreed(_proposed(), "# only a comment") is None


def test_agreed_handles_fences():
    assert agreed(_proposed(), f"```text\n{R1}\n```") == [_proposed()[0]]
    assert agreed(_proposed(), "```\nnone\n```") == []


def test_agreed_a_prose_line_voids_the_answer():
    # A header such as "Rejected:" may sit above rows the check session refused: a line that is not row-shaped
    # (no ` | `) makes the answer untrustworthy, so nothing is kept.
    assert agreed(_proposed(), f"Accepted:\n{R1}\nRejected:\n{R2}") is None
    assert agreed(_proposed(), f"{R1}\nThe second row does not fit.") is None
    assert agreed(_proposed(), f"{R1}\n## Rejected:\n{R2}") is None
    assert agreed(_proposed(), f"# Accepted\n{R1}") is None
