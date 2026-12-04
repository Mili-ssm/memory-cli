"""`mem search` says when more memories match than it shows, lets `--limit` raise the cap, and stays honest
about what matched in `--detail paths` and `snippet`; `mem show m:` takes a unique prefix."""

import shlex

import pytest
from memory_cli import mem
from support.store import add, gfolder, put

__all__ = ["gfolder"]  # re-exported: pytest finds the fixture in this module by its name

MEMORIES = 5


def run(capsys, root, *args):
    code = mem.main(["--root", str(root), *args])
    out = capsys.readouterr()
    return code, out.out, out.err


@pytest.fixture
def many(gfolder, hub_root):
    for i in range(MEMORIES):
        put(gfolder, f"ruffy-{i}", f"Ruff rule number {i} needs a pinned version")
    return hub_root


def memory_rows(out):
    return [line for line in out.splitlines() if line.startswith("[")]


def test_a_scope_with_more_matches_than_the_cap_says_how_many_and_how_to_see_them(many, capsys):
    _, out, _ = run(capsys, many, "search", "--scope", "memories", "--", "ruff pinned version")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 3
    line = next(ln for ln in out.splitlines() if "more memories match" in ln)
    assert line.startswith("-- 2 more memories match in global; show them with: ")
    command = line.split("with: ", 1)[1]  # the whole tail, exactly as printed
    assert shlex.split(command)[:2] == ["mem", "search"]
    _, shown, _ = run(capsys, many, *shlex.split(command)[1:])
    assert len([ln for ln in shown.splitlines() if "Ruff rule" in ln]) == MEMORIES
    assert "more memories" not in shown


def test_limit_raises_the_memory_cap_with_scope_memories_only(many, capsys):
    _, out, _ = run(capsys, many, "search", "--scope", "memories", "--limit", "4", "ruff pinned")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 4
    assert "-- 1 more memory match in global;" in out
    _, out, _ = run(capsys, many, "search", "--limit", "4", "ruff pinned")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 3


def test_no_line_when_every_match_is_shown(gfolder, hub_root, capsys):
    put(gfolder, "ruffy-0", "Ruff rule needs a pinned version")
    _, out, _ = run(capsys, hub_root, "search", "--scope", "memories", "ruff pinned")
    assert "more memor" not in out


def test_paths_mode_prints_memory_handles_when_only_memories_match(many, capsys):
    code, out, err = run(capsys, many, "search", "--detail", "paths", "ruff pinned version")
    assert code == 0 and "no matches" not in err
    handles = out.splitlines()
    assert len(handles) == 3
    assert all(h.startswith("m:ruffy-") for h in handles)
    assert "more memories" in err and "more memories" not in out
    code, shown, _ = run(capsys, many, "show", handles[0])
    assert code == 0 and "Ruff rule" in shown


def test_paths_mode_lists_matching_memories_after_the_note_paths(many, capsys):
    add(many, "pin", "Ruff needs a pinned version", "Ruff pinned version.")
    _, out, _ = run(capsys, many, "search", "--detail", "paths", "ruff pinned version")
    lines = out.splitlines()
    assert lines[0] == "knowledge/computing/pin.md"
    assert len(lines) == 1 + 3 and all(ln.startswith("m:ruffy-") for ln in lines[1:])


def test_paths_mode_with_also_lists_each_querys_memories(gfolder, hub_root, capsys):
    put(gfolder, "ruffy-0", "Ruff needs a pinned version")
    add(hub_root, "zebra", "Zebra stripes", "Zebra stripes tsetse.")
    code, out, err = run(capsys, hub_root, "search", "--detail", "paths", "ruff", "--also", "zebra")
    assert code == 0 and "no matches" not in err
    assert out.splitlines() == [
        "== ruff ==",
        "m:ruffy-0",
        "== zebra ==",
        "knowledge/computing/zebra.md",
    ]


def test_paths_mode_still_says_no_matches_when_nothing_matched(many, capsys):
    _, out, err = run(capsys, many, "search", "--detail", "paths", "zebra")
    assert not out and "no matches" in err


def test_snippet_skips_a_body_line_equal_to_the_title(hub_root, capsys):
    add(hub_root, "dup", "Zebra stripes", "Zebra stripes\n\nStripes confuse the tsetse fly.")
    _, out, _ = run(capsys, hub_root, "search", "--detail", "snippet", "zebra")
    assert "  Stripes confuse the tsetse fly." in out.splitlines()
    assert "  Zebra stripes" not in out.splitlines()


def test_show_names_the_next_command_for_a_missing_memory_in_one_line(gfolder, hub_root, capsys):
    code, out, err = run(capsys, hub_root, "show", "m:nope")
    assert code == 1 and not out
    assert err.splitlines() == ['mem: no memory m:nope; find it with: mem search "<words>"']


def test_show_names_the_next_command_for_a_missing_note_in_one_line(hub_root, capsys):
    code, out, err = run(capsys, hub_root, "show", "nothing-like-it")
    assert code == 1 and not out
    assert err.splitlines() == ['mem: no note nothing-like-it; find it with: mem search "<words>"']


def test_a_memory_prefix_resolves_among_the_memories_show_finds_by_handle(
    gfolder, hub_root, capsys
):
    put(gfolder, "alpha-live", "Alpha live claim")
    put(gfolder, "alpha-gone", "Alpha gone claim", status="forgotten")
    code, _, _ = run(capsys, hub_root, "show", "m:alpha-gone")
    assert code == 0  # the exact handle shows a forgotten memory, so a prefix counts it
    code, out, err = run(capsys, hub_root, "show", "m:alpha")
    assert code == 1 and not out and "matches 2 memories" in err
    code, out, _ = run(capsys, hub_root, "show", "m:alpha-g")
    assert code == 0 and "Alpha gone claim" in out


def test_show_resolves_a_unique_memory_prefix(gfolder, hub_root, capsys):
    put(gfolder, "alpha-one", "Alpha one claim")
    put(gfolder, "beta-two", "Beta two claim")
    code, out, _ = run(capsys, hub_root, "show", "m:alp")
    assert code == 0 and "Alpha one claim" in out


def test_show_lists_the_candidates_of_an_ambiguous_memory_prefix(gfolder, hub_root, capsys):
    put(gfolder, "alpha-one", "Alpha one claim")
    put(gfolder, "alpha-two", "Alpha two claim")
    code, out, err = run(capsys, hub_root, "show", "m:alp")
    assert code == 1 and not out
    assert err.splitlines() == [
        "ambiguous: m:alp matches 2 memories:",
        "m:alpha-one",
        "m:alpha-two",
    ]


def test_a_writer_does_not_resolve_a_memory_prefix(gfolder, hub_root, capsys):
    put(gfolder, "alpha-one", "Alpha one claim")
    code, _, err = run(capsys, hub_root, "confirm", "m:alp")
    assert code != 0 and "no memory named m:alp" in err


def test_related_says_it_works_on_notes_only(gfolder, hub_root, capsys):
    put(gfolder, "alpha-one", "Alpha one claim")
    code, out, err = run(capsys, hub_root, "related", "m:alpha-one")
    assert code == 1 and not out
    assert err.splitlines() == [
        (
            "mem: related works on notes only; for a memory, search its words: "
            'mem search --scope memories "<words>"'
        )
    ]


def test_no_paging_footer_when_only_notes_under_the_cutoff_remain(hub_root, capsys):
    add(hub_root, "strong", "Zebra stripes tsetse", "Zebra stripes tsetse " * 3)
    add(hub_root, "weak", "Zebra", "Zebra. " + "Filler words about nothing. " * 12)
    _, _, err = run(
        capsys, hub_root, "search", "--scope", "notes", "--limit", "1", "zebra stripes tsetse"
    )
    assert "lower-scoring note hidden" in err and "next: --offset" not in err
