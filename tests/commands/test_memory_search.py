import datetime
import json
from typing import TypedDict, Unpack

import pytest
from commands_world import NOTE, REL
from memory_cli import mem
from memory_cli.commands import hooks
from memory_cli.memories import records
from support.store import days_ago, usage_log_path, write_note

PER_SCOPE_LIMIT = 3
MEMORY_SECTION_LINES = 2
USAGE_ERROR = 2
TABS_IN_LINE = 2


@pytest.fixture
def project(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    monkeypatch.setenv("MEM_PROJECT", str(root))
    return root / ".memory"


@pytest.fixture
def gfolder(tmp_path, monkeypatch):
    folder = tmp_path / "gmem"
    monkeypatch.setenv("MEM_MEMORIES", str(folder))
    return folder


class MemoryFields(TypedDict, total=False):
    kind: str
    status: str
    valid_until: str | None
    body: str
    created: str
    observed: int


def put(folder, claim, **fields: Unpack[MemoryFields]):
    kind = fields.get("kind", "lesson")
    status = fields.get("status", "active")
    valid_until = fields.get("valid_until")
    body = fields.get("body", "")
    created = fields.get("created", "2026-01-05")
    observed = fields.get("observed", 1)
    folder.mkdir(parents=True, exist_ok=True)
    slug = records.slug_of(claim)
    text = f"---\nkind: {kind}\nclaim: {claim}\ncreated: '{created}'\nobserved: {observed}\nstatus: {status}\n"
    if valid_until:
        text += f"valid_until: '{valid_until}'\n"
    (folder / f"{slug}.md").write_text(text + f"---\n{body}", encoding="utf-8")
    return slug


def run(capsys, *argv):
    code = mem.main(list(argv))
    out = capsys.readouterr()
    return code, out.out, out.err


def test_no_memory_matching_leaves_output_unchanged(hub_root, project, capsys):
    _, before, _ = run(capsys, "--root", str(hub_root), "search", "attention")
    put(project, "Unrelated pottery glaze notes")
    _, after, _ = run(capsys, "--root", str(hub_root), "search", "attention")
    assert after == before and after


def test_parity_after_removing_memory_sections(hub_root, project, gfolder, capsys):
    _, before, err0 = run(capsys, "--root", str(hub_root), "search", "attention recurrence")
    put(project, "Attention recurrence pitfall")
    put(gfolder, "Recurrence and attention lesson")
    _, after, err1 = run(capsys, "--root", str(hub_root), "search", "attention recurrence")
    keep, skipping = [], False
    for line in after.splitlines(keepends=True):
        if line.startswith("-- memories ("):
            skipping = True
        elif line == "-- notes --\n":
            skipping = False
        elif not skipping:
            keep.append(line)
    assert "".join(keep) == before
    assert "-- memories (project) --" in after and "-- memories (global) --" in after
    assert err1 == err0


def test_line_format_order_and_notes_separator(hub_root, project, capsys):
    slug = put(project, "Attention needs care", kind="pitfall", observed=3)
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--deep")
    lines = out.splitlines()
    assert lines[0] == "-- memories (project) --"
    assert (
        lines[1]
        == f"m:{slug}\t[memory: pitfall, observed 3, created 2026-01-05]\tAttention needs care"
    )
    assert lines[2] == "-- notes --"
    assert lines[3].startswith("literature/")


def test_dead_memories_hidden_then_shown(hub_root, project, capsys):
    put(project, "Attention refuted claim", status="refuted")
    put(project, "Attention superseded claim", status="superseded")
    put(project, "Attention forgotten claim", valid_until="2020-01-01")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention")
    assert ", refuted]" not in out and ", superseded]" not in out and "forgotten, " not in out
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--all-memories")
    assert ", refuted]" in out and ", superseded]" in out and "expired" not in out
    assert ", forgotten, ended 2020-01-01]" in out


def test_all_memories_names_the_stage_of_a_cold_match(hub_root, project, capsys):
    put(project, "Attention cold claim", valid_until=days_ago(5))
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--all-memories")
    assert f", cold, ended {days_ago(5)}]" in out and "expired" not in out


def test_at_most_three_per_scope(hub_root, project, capsys):
    for i in range(5):
        put(project, f"Attention variant {i}")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention")
    assert sum(line.startswith("m:") for line in out.splitlines()) == PER_SCOPE_LIMIT


def test_scopes(hub_root, project, capsys):
    put(project, "Attention memory")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    lines = out.splitlines()
    assert (
        lines[0] == "-- memories (project) --"
        and len(lines) == MEMORY_SECTION_LINES
        and "-- notes --" not in out
    )
    _, out, _ = run(
        capsys, "--root", str(hub_root), "search", "attention", "--scope", "notes", "--deep"
    )
    assert "-- memories" not in out and "-- notes --" not in out and out.startswith("literature/")


def test_no_memory_section_with_offset_or_filter(hub_root, project, capsys):
    put(project, "Attention memory")
    for extra in (["--offset", "1"], ["--type", "knowledge"]):
        _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", *extra)
        assert "m:" not in out and "-- " not in out
    _, out, _ = run(
        capsys,
        "--root",
        str(hub_root),
        "search",
        "attention",
        "--scope",
        "memories",
        "--detail",
        "paths",
    )
    assert out.splitlines() == ["m:attention-memory"]


def test_also_and_no_matches(hub_root, project, capsys):
    put(project, "Attention memory")
    _, out, err = run(
        capsys, "--root", str(hub_root), "search", "attention", "--also", "zzzunknown"
    )
    assert out.splitlines()[:2] == ["== attention ==", "-- memories (project) --"]
    assert "== zzzunknown ==" in out
    _, out, err = run(
        capsys, "--root", str(hub_root), "search", "zzzunknown", "--scope", "memories"
    )
    assert not out and "no matches" in err
    put(project, "Zzzunknown only memory")
    _, out, err = run(capsys, "--root", str(hub_root), "search", "zzzunknown")
    assert "m:" in out and "no matches" not in err


def test_broken_file_named_once(hub_root, project, capsys):
    project.mkdir(parents=True)
    (project / "bad.md").write_text("---\nkind: nope\nclaim: x\n---\n", encoding="utf-8")
    code, _, err = run(
        capsys, "--root", str(hub_root), "search", "attention", "--also", "recurrence"
    )
    assert code == 0
    assert err.count("mem: skipped") == 1 and "bad.md" in err and "Traceback" not in err


def test_usage_log_names_memories(hub_root, project, capsys):
    slug = put(project, "Attention memory")
    run(capsys, "--root", str(hub_root), "search", "attention")
    entry = json.loads(usage_log_path().read_text().splitlines()[-1])
    assert entry["memories"] == [f"m:{slug}"]


def test_search_memories_without_store(project, capsys):
    put(project, "Attention memory")
    code, out, _ = run(capsys, "search", "attention", "--scope", "memories")
    assert code == 0 and "-- memories (project) --" in out
    code, _, err = run(capsys, "search", "attention")
    assert code == USAGE_ERROR and "no store is set" in err


def test_show_memory(hub_root, project, gfolder, capsys):
    slug = put(project, "Attention needs care", body="Body text here.\n")
    code, out, _ = run(capsys, "--root", str(hub_root), "show", f"m:{slug}")
    assert code == 0
    assert out == (
        f"== m:{slug} (project)\nkind: lesson · observed 1 · status active · created 2026-01-05\n"
        "\n## Claim\nAttention needs care\n\nBody text here.\n"
    )
    _, out, _ = run(capsys, "--root", str(hub_root), "show", f"m:{slug}", "--section", "conclusion")
    assert out.rstrip("\n").endswith("Attention needs care") and "Body text" not in out


def test_show_logs_the_memories_it_opened_beside_the_notes(hub_root, project, capsys):
    slug = put(project, "Attention needs care")
    write_note(hub_root, REL, NOTE)
    code, _, _ = run(capsys, "--root", str(hub_root), "show", f"m:{slug}", REL, f"m:{slug}")
    assert code == 0
    entry = json.loads(usage_log_path().read_text().splitlines()[-1])
    assert entry["cmd"] == "show"
    assert entry["paths"] == [REL] and entry["memories"] == [f"m:{slug}"]


def test_show_mixed_and_unknown(hub_root, project, capsys):
    slug = put(project, "Attention needs care")
    code, out, _ = run(
        capsys, "--root", str(hub_root), "show", "attention-replaces-recurrence", f"m:{slug}"
    )
    assert code == 0 and out.index("== knowledge/") < out.index("== m:")
    code, out, err = run(capsys, "--root", str(hub_root), "show", "m:nope")
    assert code == 1 and "m:nope" in err


def test_stats_counts_memories(hub_root, project, gfolder, capsys):
    _, out, _ = run(capsys, "--root", str(hub_root), "stats")
    assert "memories:" not in out
    put(project, "One")
    put(gfolder, "Two", status="refuted")
    _, out, _ = run(capsys, "--root", str(hub_root), "stats")
    lines = out.splitlines()
    assert (
        lines[0].startswith("store:")
        and lines[1] == "memories: 1 live project, 0 live global (1 dead)"
    )


def test_show_broken_memory_reports_and_fails(hub_root, project, capsys):
    project.mkdir()
    (project / "bad.md").write_text("---\nkind: nonsense\nclaim: Bad one.\n---\n")
    code, out, err = run(capsys, "--root", str(hub_root), "show", "m:bad")
    assert code == 1 and "== m:bad" not in out
    assert err.startswith("mem: skipped ") and "bad.md: " in err and "kind" in err


def test_show_memory_needs_no_store(project, capsys):
    slug = put(project, "Attention needs care")
    code, out, _ = run(capsys, "show", f"m:{slug}")
    assert code == 0 and out.startswith(f"== m:{slug} (project)")
    code, _, err = run(capsys, "show", "some-note")
    assert code == USAGE_ERROR and "no store is set" in err


def test_claim_whitespace_is_collapsed_in_line_and_block(hub_root, project, capsys):
    project.mkdir()
    (project / "tabby.md").write_text('---\nkind: lesson\nclaim: "Tab\\there\\nand newline"\n---\n')
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "tab newline", "--scope", "memories")
    line = next(ln for ln in out.splitlines() if ln.startswith("m:tabby"))
    assert line.endswith("\tTab here and newline") and line.count("\t") == TABS_IN_LINE
    _, out, _ = run(capsys, "--root", str(hub_root), "show", "m:tabby")
    assert "## Claim\nTab here and newline" in out


def test_read_is_an_alias_of_show(hub_root, project, capsys):
    slug = put(project, "Attention needs care", body="Body text here.\n")
    _, shown, _ = run(capsys, "--root", str(hub_root), "show", f"m:{slug}")
    code, read, _ = run(capsys, "--root", str(hub_root), "read", f"m:{slug}")
    assert code == 0 and read == shown
    code, read, _ = run(capsys, "read", f"m:{slug}")
    assert code == 0 and read == shown


def test_document_listing_and_show_sources_line(project, capsys):
    put(project, "Vendor spec says X", kind="document")
    text = (
        (project / "vendor-spec-says-x.md")
        .read_text()
        .replace("status: active\n", "status: active\nsources:\n- a.pdf\n- https://example.org/b\n")
    )
    (project / "vendor-spec-says-x.md").write_text(text)
    assert mem.main(["search", "vendor", "--scope", "memories"]) == 0
    assert "[memory: document, observed 1, created 2026-01-05]" in capsys.readouterr().out
    assert mem.main(["show", "m:vendor-spec-says-x"]) == 0
    lines = capsys.readouterr().out.splitlines()
    assert (
        lines[1].startswith("kind: document")
        and lines[2] == "sources: a.pdf, https://example.org/b"
    )


def ended(days):
    return (datetime.date.today() - datetime.timedelta(days=days)).isoformat()


def future(days):
    return (datetime.date.today() + datetime.timedelta(days=days)).isoformat()


def test_the_line_labels_its_date_and_shows_an_end_still_ahead(hub_root, project, capsys):
    put(project, "Attention ends soon", valid_until=future(9))
    put(project, "Attention has no end")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert f"[memory: lesson, observed 1, created 2026-01-05, until {future(9)}]" in out
    assert "[memory: lesson, observed 1, created 2026-01-05]\tAttention has no end" in out


def test_stats_and_the_session_index_count_the_same_live_global_memories(
    hub_root, project, gfolder, capsys
):
    put(gfolder, "Live one")
    put(gfolder, "Live two")
    put(gfolder, "Dead by date", valid_until=ended(90))
    _, out, _ = run(capsys, "--root", str(hub_root), "stats")
    assert "memories: 0 live project, 2 live global (1 dead)" in out
    assert "Global memories: 2." in hooks.session_index(None, None, gfolder, datetime.date.today())


def test_cold_matches_follow_live_ones_marked_with_their_end_date(hub_root, project, capsys):
    put(project, "Attention cold claim here", valid_until=ended(5))
    put(project, "Attention live claim")
    code, out, err = run(
        capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories"
    )
    assert code == 0 and not err
    lines = out.splitlines()
    assert lines[0] == "-- memories (project) --"
    assert ", created 2026-01-05]\tAttention live claim" in lines[1]
    assert f", created 2026-01-05, cold, ended {ended(5)}]\tAttention cold claim here" in lines[2]
    assert "forgotten" not in out


def test_forgotten_matches_are_hidden_and_counted_once(hub_root, project, gfolder, capsys):
    put(project, "Attention forgotten by date", valid_until=ended(61))
    put(project, "Attention forgotten by status", status="forgotten")
    put(gfolder, "Attention global forgotten", valid_until=ended(90))
    put(project, "Attention refuted claim", status="refuted")
    put(project, "Attention live claim")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert out.count("m:") == 1
    assert (
        out.splitlines()[-1] == "2 forgotten memories match: add --all-memories"
    )  # not the status one
    _, out, _ = run(
        capsys,
        "--root",
        str(hub_root),
        "search",
        "attention",
        "--scope",
        "memories",
        "--all-memories",
    )
    assert out.count("m:") == PER_SCOPE_LIMIT + 1 and "forgotten memories match" not in out


def test_one_forgotten_match_keeps_the_no_matches_exit(hub_root, project, capsys):
    put(project, "Attention forgotten claim", valid_until=ended(61))
    code, out, err = run(
        capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories"
    )
    assert code == 0 and "no matches" in err
    assert out == "1 forgotten memory matches: add --all-memories\n"


def test_unconfirmed_global_record_stays_hidden_and_uncounted(hub_root, project, gfolder, capsys):
    slug = put(gfolder, "Attention quarantined lesson", valid_until=ended(90))
    path = gfolder / f"{slug}.md"
    path.write_text(
        path.read_text().replace("status: active\n", "status: active\norigin: transcript\n")
    )
    listed = run(capsys, "memories", "--global", "--quarantine", "--dead")[1]
    assert listed.count("m:") == 1 and ", quarantine" in listed.split("\t")[1]  # the compact mark
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert not out


def test_the_settings_decide_the_stage_without_a_file_change(
    hub_root, project, tmp_path, monkeypatch, capsys
):
    put(project, "Attention old claim", valid_until=ended(20))
    args = ("--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert ", cold, ended " in run(capsys, *args)[1]
    project.joinpath("mem-project.yaml").write_text("lifetimes: {forget_after: 10}\n")
    assert run(capsys, *args)[1] == "1 forgotten memory matches: add --all-memories\n"


def test_a_global_memory_ignores_the_project_settings(hub_root, project, gfolder, capsys):
    put(gfolder, "Attention global claim", valid_until=ended(20))
    project.mkdir(parents=True, exist_ok=True)
    project.joinpath("mem-project.yaml").write_text("lifetimes: {forget_after: 10}\n")
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert ", cold, ended " in out and "forgotten" not in out


def test_unconfirmed_global_record_ended_recently_gives_no_hit_and_no_line(
    hub_root, project, gfolder, capsys
):
    slug = put(gfolder, "Attention quarantined lesson", valid_until=ended(5))
    path = gfolder / f"{slug}.md"
    path.write_text(
        path.read_text().replace("status: active\n", "status: active\norigin: transcript\n")
    )
    _, out, _ = run(capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories")
    assert not out


def test_search_never_prints_settings_problems_but_remember_does(hub_root, project, capsys):
    project.mkdir(parents=True, exist_ok=True)
    project.joinpath("mem-project.yaml").write_text("lifetimes: {state: nope}\n")
    put(project, "Attention old claim", valid_until=ended(20))
    code, _, err = run(
        capsys, "--root", str(hub_root), "search", "attention", "--scope", "memories"
    )
    assert code == 0 and not err
    code, _, err = run(capsys, "--root", str(hub_root), "memories", "--dead")
    assert not err
    code, _, err = run(capsys, "--root", str(hub_root), "curate")
    assert "lifetimes" not in err
    code, _, err = run(
        capsys,
        "--root",
        str(hub_root),
        "remember",
        "--kind",
        "lesson",
        "--claim",
        "Attention fresh claim",
    )
    assert err.count("lifetimes.state") == 1


def test_a_skipped_project_memory_prints_a_relative_path_and_the_message(
    tmp_path, monkeypatch, capsys
):
    project = tmp_path / "repo"
    (project / ".memory").mkdir(parents=True)
    (project / ".memory" / "big.md").write_bytes(b"x" * (1024 * 1024 + 1))
    (tmp_path / "store").mkdir()
    (tmp_path / "store" / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(tmp_path / "store"))
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    monkeypatch.chdir(project)
    (tmp_path / "store" / "topics.yaml").write_text("topics: {}\n", encoding="utf-8")
    mem.main(["search", "anything"])
    err = capsys.readouterr().err
    assert "mem: skipped .memory/big.md: larger than 1024 KiB, not read" in err
    assert str(tmp_path) not in err
