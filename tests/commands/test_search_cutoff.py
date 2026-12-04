"""`mem search` hides notes under half the top note's score and says so; `rank` itself stays whole."""

import pytest
from memory_cli import mem
from memory_cli.notes import search as note_search
from support.store import add


def run(root, capsys, *args):
    assert mem.main(["--root", str(root), "search", *args]) == 0
    out = capsys.readouterr()
    return out.out.splitlines(), out.err


def rels(lines):
    return [line.split("\t")[0] for line in lines if line.startswith("knowledge/")]


def strong_and_weak(root, weak=3):
    """One note about zebra stripes, and `weak` notes that mention only zebra."""
    add(root, "strong", "Zebra stripes tsetse", "Zebra stripes tsetse " * 3)
    for i in range(weak):
        add(root, f"weak-{i}", f"Zebra {i}", "Zebra. " + "Filler words about nothing. " * 12)


QUERY = "zebra stripes tsetse"


def scores(root, query=QUERY):
    corpus = note_search.build_corpus(root, type="knowledge")
    return [(n.rel, s) for n, s in note_search.rank(corpus, query, limit=len(corpus.notes))]


def test_notes_under_half_the_top_score_are_hidden_and_counted(hub_root, capsys):
    strong_and_weak(hub_root)
    ranked = scores(hub_root)
    top = ranked[0][1]
    assert any(s < top * note_search.CUTOFF for _, s in ranked[1:])
    out, err = run(hub_root, capsys, QUERY, "--scope", "notes")
    assert rels(out) == [r for r, s in ranked if s >= top * note_search.CUTOFF]
    assert "lower-scoring notes hidden" in err and "show: --all-notes" in err


def test_all_notes_prints_every_match_and_no_hidden_line(hub_root, capsys):
    strong_and_weak(hub_root)
    out, err = run(hub_root, capsys, QUERY, "--scope", "notes", "--all-notes")
    assert rels(out) == [r for r, _ in scores(hub_root)]
    assert "hidden" not in err


def test_the_paging_footer_counts_only_notes_above_the_cutoff(hub_root, capsys):
    strong_and_weak(hub_root, weak=1)
    add(hub_root, "strong-2", "Zebra stripes tsetse again", "Zebra stripes tsetse " * 3)
    add(hub_root, "strong-3", "Zebra stripes tsetse thrice", "Zebra stripes tsetse " * 3)
    kept = [r for r, s in scores(hub_root) if s >= scores(hub_root)[0][1] * note_search.CUTOFF]
    _, err = run(hub_root, capsys, QUERY, "--scope", "notes", "--limit", "2")
    assert f"-- 1-2 of {len(kept)}; next: --offset 2 --" in err


def test_a_term_only_a_hidden_note_holds_is_named_with_its_path(hub_root, capsys):
    add(hub_root, "strong", "Zebra stripes", "Zebra stripes " * 10)
    add(hub_root, "other", "Zebra stripes herd", "Zebra stripes herd " * 10)
    add(hub_root, "lone", "Plains animals", "Quagga " + "Filler words about nothing. " * 150)
    query = "zebra stripes quagga"
    ranked = scores(hub_root, query)
    assert ranked[-1][0].endswith("/lone.md")
    assert ranked[-1][1] < ranked[0][1] * note_search.CUTOFF
    out, err = run(hub_root, capsys, query, "--scope", "notes")
    assert not any(r.endswith("/lone.md") for r in rels(out))
    assert 'only note with "quagga": knowledge/computing/lone.md' in err


def test_the_cut_off_names_at_most_three_sole_holders(hub_root, capsys):
    add(hub_root, "strong", "Zebra stripes", "Zebra stripes " * 10)
    add(hub_root, "other", "Zebra stripes herd", "Zebra stripes herd " * 10)
    terms = ["quagga", "okapi", "gnu", "oryx", "eland"]
    for term in terms:
        add(
            hub_root,
            f"lone-{term}",
            "Plains animals",
            f"{term} " + "Filler words about nothing. " * 150,
        )
    _, err = run(hub_root, capsys, "zebra stripes " + " ".join(terms), "--scope", "notes")
    assert err.count("only note with") == 3 and "+2 more" in err


@pytest.mark.parametrize("limit", ["10", "1"])
def test_links_never_name_a_note_the_cut_off_hides(hub_root, capsys, limit):
    strong_and_weak(hub_root, weak=1)
    path = "knowledge/computing/strong.md"
    note = hub_root / path
    note.write_text(
        note.read_text(encoding="utf-8") + "\nSee [weak](weak-0.md).\n", encoding="utf-8"
    )
    assert scores(hub_root)[-1][0].endswith("/weak-0.md")
    out, err = run(hub_root, capsys, QUERY, "--scope", "notes", "--links", "--limit", limit)
    assert not any(r.endswith("/weak-0.md") for r in rels(out))
    assert "linked to the results above" not in "\n".join(out)
    assert "1 lower-scoring note hidden" in err


def test_a_query_term_no_note_holds_is_named(hub_root, capsys):
    strong_and_weak(hub_root, weak=0)
    _, err = run(hub_root, capsys, f"{QUERY} xyzzy plugh", "--scope", "notes")
    assert "-- no note holds: xyzzy, plugh --" in err


def test_stop_words_are_not_named_as_missing(hub_root, capsys):
    strong_and_weak(hub_root, weak=0)
    _, err = run(hub_root, capsys, f"the {QUERY}", "--scope", "notes")
    assert "no note holds" not in err


def test_rank_keeps_every_match(hub_root):
    strong_and_weak(hub_root)
    assert len(scores(hub_root)) == len(note_search.search(hub_root, QUERY, limit=99))
    assert len(scores(hub_root)) == 4
