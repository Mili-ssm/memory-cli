"""`check` reports files with conflict markers and memories that do not parse (a merge may leave both)."""

from memory_cli import mem
from memory_cli.core.conflict_markers import has_markers
from memory_cli.notes import check as check_rules
from notes_world import edit, has, know

MARKED = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> origin/main\n"
MEMORY = "---\nkind: lesson\nclaim: {claim}\nobserved: 1\n---\nBody\n"
NOTE_MARKERS = "conflict markers left in the file"


def memory(root, name, text):
    folder = root / "memories"
    folder.mkdir(exist_ok=True)
    (folder / f"{name}.md").write_text(text, encoding="utf-8")
    return f"memories/{name}.md"


def test_has_markers_needs_an_opening_and_a_later_closing_line():
    assert has_markers(MARKED)
    assert not has_markers("<<<<<<< HEAD\nonly an opening\n")
    assert not has_markers(">>>>>>> x\n<<<<<<< y\n")
    assert not has_markers("a <<<<<<< b\nc >>>>>>> d\n")
    assert has_markers("```\n<<<<<<< HEAD\n=======\n>>>>>>> x\n```\n")  # stated limit


def test_note_with_markers_in_the_body(hub_root):
    path = know(hub_root)
    edit(path, "## Claim\n", "## Claim\n" + MARKED)
    problems = [p for p in check_rules.check(hub_root) if NOTE_MARKERS in p.message]
    assert [p.path for p in problems] == [path.relative_to(hub_root).as_posix()]


def test_memory_with_markers_in_the_front_matter(hub_root):
    rel = memory(hub_root, "bad", "---\nkind: lesson\n" + MARKED + "---\nBody\n")
    problems = [p for p in check_rules.check(hub_root) if p.path == rel]
    assert len(problems) == 1
    assert NOTE_MARKERS in problems[0].message


def test_any_text_file_with_markers_is_reported_and_a_binary_one_is_not(hub_root):
    (hub_root / "extra.json").write_text(MARKED, encoding="utf-8")
    (hub_root / "extra.txt").write_text(MARKED, encoding="utf-8")
    (hub_root / "blob.bin").write_bytes(b"\xff\xfe" + MARKED.encode())
    problems = [p for p in check_rules.check(hub_root) if NOTE_MARKERS in p.message]
    assert sorted(p.path for p in problems) == ["extra.json", "extra.txt"]


def test_unparsable_memory_is_reported(hub_root):
    rel = memory(hub_root, "broken", "no front matter here\n")
    assert has(check_rules.check(hub_root), rel, "memory does not parse: ValueError")


def test_readable_memory_is_clean(hub_root):
    memory(hub_root, "fine", MEMORY.format(claim="fine"))
    assert check_rules.check(hub_root) == []


def test_mem_check_exits_1_naming_the_path(hub_root, capsys, monkeypatch):
    monkeypatch.setenv("MEM_STORE", str(hub_root))
    rel = memory(hub_root, "bad", "---\nkind: lesson\n" + MARKED + "---\nBody\n")
    assert mem.main(["check"]) == 1
    assert rel in capsys.readouterr().out


def test_the_memory_rules_cover_a_linked_projects_memories(hub_root, monkeypatch):
    marked = memory(hub_root, "m", "---\nkind: lesson\n" + MARKED + "---\nBody\n")
    folder = hub_root / "projects" / "x"
    folder.mkdir(parents=True)
    (folder / "marked.md").write_text(MARKED, encoding="utf-8")
    (folder / "broken.md").write_text("no front matter here\n", encoding="utf-8")
    (folder / "big.md").write_text(MEMORY.format(claim="big") + "x" * 200, encoding="utf-8")
    monkeypatch.setattr(check_rules, "MAX_FILE_BYTES", 100)
    problems = {(p.path, p.message) for p in check_rules.check(hub_root)}
    assert ("projects/x/marked.md", NOTE_MARKERS) in problems
    assert any(
        path == "projects/x/broken.md" and msg.startswith("memory does not parse")
        for path, msg in problems
    )
    assert any(
        path == "projects/x/big.md" and msg.startswith("file over 5 MB") for path, msg in problems
    )
    assert marked  # the global rules still apply


def test_a_marked_project_memory_is_reported_once_as_marked(hub_root):
    folder = hub_root / "projects" / "x"
    folder.mkdir(parents=True)
    (folder / "bad.md").write_text("---\nkind: lesson\n" + MARKED + "---\nBody\n", encoding="utf-8")
    problems = [p for p in check_rules.check(hub_root) if p.path == "projects/x/bad.md"]
    assert [p.message for p in problems] == [NOTE_MARKERS]


def test_note_rules_and_the_link_scan_ignore_projects(hub_root):
    folder = hub_root / "projects" / "x"
    (folder / "knowledge" / "wrong").mkdir(parents=True)
    (folder / "knowledge" / "wrong" / "Bad Name.md").write_text(
        "TODO(hub): later\n[gone](missing.md)\n", encoding="utf-8"
    )
    (folder / "syntheses").mkdir()
    (folder / "syntheses" / "s.md").write_text("[gone](missing.md)\n", encoding="utf-8")
    (folder / "ok.md").write_text(
        MEMORY.format(claim="fine") + "[gone](missing.md)\n", encoding="utf-8"
    )
    assert check_rules.check(hub_root) == []
