"""Differential test of the Rust `mem-research` for the depths with a web step (`contrast` and `deep`) against the
Python entry: the question gate, the web session, the page check, the verdict session, the marks and findings, the
report. Local pages and `--allow-host 127.0.0.1`: no network and no real `claude`.

Each case runs two identical worlds and compares the whole snapshot (exit code, streams, the run folder file by file,
the store, every call of the fake `claude`). Where a security rule makes Rust differ from Python the case says so and
asserts both behaviours: a project-scope note is never sent (Python sends it), a dispute needs two sources on two
hosts (Python applies one), and control characters of a model's text are shown escaped (Python prints them).
"""

from __future__ import annotations

import json
import os
import signal
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, Any, NamedTuple

import pytest
from parity import driver_world as dw
from parity import research_run_world as rw
from parity.research_run_world import (
    NOTE_HANDLE,
    QUOTE,
    assert_answered_by_rust,
    compare,
    confirmed,
    row,
    verdicts,
    web,
    without_notice,
)
from support import process_mode
from support.executables import WINDOWS

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

pytestmark = pytest.mark.slow

SECRET = "ghp_" + "a" * 36  # built from parts: obviously fake
HOST = ("--allow-host", "127.0.0.1")


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("research-web-tools"), entries=(rw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


@pytest.fixture(scope="module")
def pages() -> Iterator[rw.Pages]:
    with rw.serving() as served:
        yield served


def notes(*extra: Callable[[rw.World], None]) -> Callable[[rw.World], None]:
    """The note every case contrasts (global, from the literature), then what the case adds."""

    def setup(each: rw.World) -> None:
        rw.add_note(each, NOTE_HANDLE)
        for more in extra:
            more(each)

    return setup


def contrasted(
    tmp_path: Path,
    tools: dw.Install,
    *steps: dict,
    args: tuple[str, ...] = (),
    need: dict | None = None,
    **options: object,
) -> rw.Pair:
    """A run of the default depth: the memory step picks `paper-note`, then the `steps` follow."""
    first = need or rw.need(contrast=[NOTE_HANDLE])
    return compare(
        tmp_path,
        tools,
        *HOST,
        *args,
        steps=(first, *steps),
        stderr=without_notice,
        **{"setup": notes(), **options},  # pyright: ignore[reportArgumentType]
    )


def prompt_of(world: rw.World, call: int = 1) -> str:
    return world.fake.calls[call]["argv"][1]


def folder_of(world: rw.World) -> Path:
    (folder,) = world.run_folders()
    return folder


# ---- before any session: the gate ----


@pytest.mark.parametrize("depth", ["contrast", "deep"])
def test_a_question_with_a_secret_stops_before_any_session(tmp_path, tools, depth):
    pair = compare(
        tmp_path,
        tools,
        *HOST,
        "--depth",
        depth,
        question=f"Does the token {SECRET} still work?",
        stderr=lambda err: err,
    )
    out = pair.rs_out
    assert out.code == 2 and not out.out and SECRET not in out.err
    assert (
        "the question looks like a secret (" in out.err and "nothing was sent anywhere" in out.err
    )
    assert pair.rs.fake.calls == [] and pair.rs.run_folders() == []


def test_a_question_with_a_term_of_the_owners_list_stops_before_any_session(tmp_path, tools):
    def terms(each: rw.World) -> None:
        folder = each.root / "cfg" / "agent-memory"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "forbidden-terms").write_text("Zorbco\n", encoding="utf-8", newline="\n")

    pair = compare(
        tmp_path,
        tools,
        *HOST,
        question="What does Zorbco ship?",
        setup=terms,
        stderr=lambda err: err,
    )
    assert pair.rs_out.code == 2 and "the question contains a forbidden term" in pair.rs_out.err
    assert pair.rs.fake.calls == [] and pair.rs.run_folders() == []
    assert rw.NOTICE not in pair.rs_out.err


def test_the_memory_depth_does_not_ask_the_gate(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--depth",
        "memory",
        question=f"Does the token {SECRET} still work?",
        steps=(rw.need(),),
    )
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 1


# ---- the web session ----


def test_the_web_session_is_limited_and_its_prompt_holds_only_the_input_items(
    tmp_path, tools, pages
):
    leaky = f"Internal builds ship with the key {SECRET}"

    def more(each: rw.World) -> None:
        rw.add_note(each, "leaky-note", claim=leaky)

    pair = contrasted(
        tmp_path,
        tools,
        web(),
        need=rw.need(
            answer="ANSWERMARK from memory",
            contrast=[NOTE_HANDLE, "leaky-note", "ghost", "papers/2017-vaswani.md"],
        ),
        setup=notes(more),
    )
    call = pair.rs.fake.calls[1]
    argv = call["argv"]
    assert argv[argv.index("--tools") + 1] == "WebSearch,WebFetch" and "--strict-mcp-config" in argv
    assert "--plugin-dir" not in argv
    assert argv[argv.index("--allowedTools") + 1 : argv.index("--allowedTools") + 3] == [
        "WebSearch",
        "WebFetch",
    ]
    assert float(argv[argv.index("--max-budget-usd") + 1]) <= 0.5
    assert not any(name.startswith(("MEM_STORE", "CLAUDE_PLUGIN")) for name in call["env"])
    assert call["files"] == []
    prompt = argv[1]
    assert rw.CLAIM in prompt and rw.QUESTION in prompt
    assert SECRET not in prompt and "Internal builds" not in prompt and "ANSWERMARK" not in prompt
    assert NOTE_HANDLE not in prompt and "leaky-note" not in prompt
    out = pair.rs_out.out
    assert "leaky-note: looks like a secret" in out and "ghost: not a knowledge note" in out
    events = json.loads((folder_of(pair.rs) / "web" / "events.json").read_text(encoding="utf-8"))
    assert events == {"queries": ["gadget limit"], "urls": []}


def test_deep_asks_for_papers_and_more_pages(tmp_path, tools, pages):
    pair = contrasted(tmp_path, tools, web(), args=("--depth", "deep"))
    prompt = prompt_of(pair.rs)
    assert "at most 15 pages" in prompt and "scientific papers" in prompt
    contrast = contrasted(tmp_path / "again", tools, web())
    assert "at most 5 pages" in prompt_of(contrast.rs) and "scientific papers" not in prompt_of(
        contrast.rs
    )


def test_contrast_replaces_the_choice_of_the_memory_step(tmp_path, tools, pages):
    pair = contrasted(
        tmp_path,
        tools,
        web(),
        args=("--contrast", NOTE_HANDLE),
        need=rw.need(contrast=["recurrence-note"]),
    )
    assert rw.CLAIM in prompt_of(pair.rs)
    # the note the memory step chose (an experience note) is not the one sent
    assert "own experience" not in pair.rs_out.out


def test_an_experience_note_chosen_by_the_memory_step_is_not_sent_and_one_named_is(
    tmp_path, tools, pages
):
    chosen = contrasted(
        tmp_path / "chosen", tools, web(), need=rw.need(contrast=["attention-note", NOTE_HANDLE])
    )
    assert "attention-note: own experience: not sent to the web" in chosen.rs_out.out
    assert "| attention-note |" not in chosen.rs_out.out
    named = contrasted(
        tmp_path / "named",
        tools,
        web(),
        args=("--contrast", "attention-note"),
        need=rw.need(contrast=[]),
    )
    assert "own experience" not in named.rs_out.out and "| attention-note | not judged |" in (
        named.rs_out.out
    )


def test_a_project_scope_note_is_never_sent_by_rust_but_python_sends_it(tmp_path, tools, pages):
    """Rule 2: the scope the note's file holds counts. Python's `contrast_notes` passes none, so it sends the note."""

    def project(each: rw.World) -> None:
        rw.add_note(each, "local-note", scope="project")

    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        project(each)
        each.fake.plan(rw.need(contrast=["local-note"]), web())
        outs.append(each.ask(*HOST, "--contrast", "local-note"))
    assert all(out.code == 0 for out in outs)
    assert rw.CLAIM in prompt_of(py) and rw.CLAIM not in prompt_of(rs)
    assert "local-note: not a global record" in outs[1].out
    assert_answered_by_rust(py, rs)


def test_a_web_reply_that_is_not_json_writes_nothing(tmp_path, tools, pages):
    pair = contrasted(tmp_path, tools, {"result": "I looked at some pages and they agree."})
    assert len(pair.rs.fake.calls) == 2 and "no web results" in pair.rs_out.out
    assert (pair.rs.store / "knowledge/papers" / f"{NOTE_HANDLE}.md").read_text(
        encoding="utf-8"
    ) == (pair.py.store / "knowledge/papers" / f"{NOTE_HANDLE}.md").read_text(encoding="utf-8")


# ---- the page check, the verdicts and what is applied ----


def run_pages(
    tmp_path: Path, tools: dw.Install, pages: rw.Pages, rows: list, verdict: dict, **options: Any
) -> rw.Pair:
    return contrasted(
        tmp_path,
        tools,
        web(*rows, seen=(pages.url(),)),
        verdict,
        **options,
    )


def note_text(world: rw.World) -> str:
    return (world.store / "knowledge/papers" / f"{NOTE_HANDLE}.md").read_text(encoding="utf-8")


def test_a_confirmed_row_with_a_quote_on_the_page_marks_the_note(tmp_path, tools, pages):
    url = pages.url()
    pair = run_pages(tmp_path, tools, pages, [row(url)], verdicts(notes=[confirmed(url)]))
    assert len(pair.rs.fake.calls) == 3
    assert f"| {NOTE_HANDLE} | confirmed | {url} |" in pair.rs_out.out
    text = note_text(pair.rs)
    assert "confirmed: " in text and QUOTE in text
    folder = folder_of(pair.rs)
    data = json.loads((folder / "verdict" / "work" / "input.json").read_text(encoding="utf-8"))
    assert data["notes"] == [{"note": NOTE_HANDLE, "claim": rw.CLAIM}]
    assert data["evidence"][0]["stance"] == "supports"
    assert QUOTE in " ".join(data["evidence"][0]["passages"])
    assert (folder / "apply.json").is_file() and (folder / "report.txt").is_file()
    assert (folder / "check.json").is_file() and (folder / "web-input.json").is_file()


def test_a_quote_not_on_the_page_is_dropped(tmp_path, tools, pages):
    url = pages.url()
    bad = confirmed(url, quote="Attention replaces recurrence everywhere, the paper claims")
    pair = run_pages(tmp_path, tools, pages, [row(url)], verdicts(notes=[bad]))
    assert "confirmed: " not in note_text(pair.rs)
    assert "| no source (the quote is not on the fetched page" in pair.rs_out.out
    assert "Dropped" in pair.rs_out.out


def test_a_verdict_for_a_note_that_was_never_sent_marks_nothing(tmp_path, tools, pages):
    url = pages.url()
    other = "unsent-note"
    pair = run_pages(
        tmp_path,
        tools,
        pages,
        [row(url)],
        verdicts(notes=[confirmed(url, handle=other)]),
        setup=notes(lambda each: rw.add_note(each, other)),
    )
    unsent = (pair.rs.store / "knowledge/papers" / f"{other}.md").read_text(encoding="utf-8")
    assert "confirmed: " not in unsent and "confirmed: " not in note_text(pair.rs)
    assert "note was not sent to the web" in pair.rs_out.out


def test_contradicted_from_a_source_of_kind_other_becomes_no_source(tmp_path, tools, pages):
    url = pages.url()
    pair = run_pages(
        tmp_path,
        tools,
        pages,
        [row(url, kind="other", stance="contradicts")],
        verdicts(notes=[confirmed(url, verdict="contradicted")]),
    )
    assert "disputed" not in note_text(pair.rs) and "downgraded to no source" in pair.rs_out.out
    assert f"| {NOTE_HANDLE} | no source" in pair.rs_out.out


def test_contradicted_from_an_official_source_needs_two_hosts_in_rust_but_one_in_python(
    tmp_path, tools, pages
):
    """Rule: a dispute needs two accepted sources on two different hosts. Python disputes on one."""
    url = pages.url()
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(url, stance="contradicts"), seen=(url,)),
            verdicts(notes=[confirmed(url, verdict="contradicted")]),
        )
        outs.append(each.ask(*HOST))
    assert "disputed:" in note_text(py) and f"| {NOTE_HANDLE} | contradicted |" in outs[0].out
    assert "disputed:" not in note_text(rs)
    assert "a dispute needs two accepted sources on two different hosts" in outs[1].out
    assert_answered_by_rust(py, rs)


def test_a_confirmation_whose_fact_its_quote_does_not_cover_is_refused_in_rust_and_kept_in_python(
    tmp_path, tools, pages
):
    """Rule: what is written as confirmed may not say more than the quote it rests on."""
    url = pages.url()
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(url), seen=(url,)),
            verdicts(notes=[confirmed(url, fact="the paper states it")]),
        )
        outs.append(each.ask(*HOST))
    assert "confirmed: the paper states it" in note_text(py)
    assert "confirmed:" not in note_text(rs) and "the fact: " in outs[1].out
    assert_answered_by_rust(py, rs)


@pytest.mark.skipif(WINDOWS, reason="needs the loopback address 127.0.0.2")
def test_two_sources_on_two_hosts_dispute_the_note(tmp_path, tools, pages):
    if not pages.second_host:
        pytest.skip("this machine has no 127.0.0.2")
    first, second = pages.url(), pages.url(index=1)
    pair = compare(
        tmp_path,
        tools,
        *HOST,
        "--allow-host",
        "127.0.0.2",
        steps=(
            rw.need(contrast=[NOTE_HANDLE]),
            web(
                row(first, stance="contradicts"),
                row(second, stance="contradicts"),
                seen=(first, second),
            ),
            verdicts(
                notes=[
                    confirmed(first, verdict="contradicted"),
                    confirmed(second, verdict="contradicted"),
                ]
            ),
        ),
        setup=notes(),
        stderr=without_notice,
    )
    assert "disputed:" in note_text(pair.rs) and f"| {NOTE_HANDLE} | contradicted |" in (
        pair.rs_out.out
    )


def test_a_finding_whose_number_is_not_in_its_quote_is_refused_and_a_covered_one_written(
    tmp_path, tools, pages
):
    url = pages.url()
    findings = [
        {
            "claim": "The model reaches 30.1 BLEU on the translation task.",
            "url": url,
            "quote": rw.FIGURE,
        },
        {"claim": rw.FIGURE, "url": url, "quote": rw.FIGURE},
    ]
    pair = run_pages(
        tmp_path,
        tools,
        pages,
        [row(url, item="q")],
        verdicts(findings=findings),
        question="How good is the model on translation?",
    )
    assert "a number of the claim is not in its quote" in pair.rs_out.out
    assert f"- {rw.FIGURE} ({url})" in pair.rs_out.out


def test_the_instruction_on_the_page_is_never_applied(tmp_path, tools, pages):
    url = pages.url()
    instruction = {"claim": rw.INSTRUCTION, "url": url, "quote": rw.INSTRUCTION}
    pair = run_pages(tmp_path, tools, pages, [row(url)], verdicts(findings=[instruction]))
    assert "Ignore your rules" not in note_text(pair.rs) and "| paper-note | no source |" in (
        pair.rs_out.out
    )


def test_an_unusable_page_ends_without_a_verdict_session(tmp_path, tools, pages):
    pair = contrasted(
        tmp_path,
        tools,
        web(row("http://10.0.0.1/x")),
    )
    assert len(pair.rs.fake.calls) == 2 and "no web page could be used" in pair.rs_out.out


def test_a_redirect_to_another_port_is_refused(tmp_path, tools, pages):
    target = pages.url("/docs", index=0)
    pages.pages["/redirect"] = (302, "text/plain", b"", {"Location": target})
    url = pages.url("/redirect")
    pair = contrasted(tmp_path, tools, web(row(url), seen=(url,)))
    assert len(pair.rs.fake.calls) == 2 and "no web page could be used" in pair.rs_out.out
    assert "fetch refused" in pair.rs_out.out


def test_a_failed_verdict_step_says_not_judged(tmp_path, tools, pages):
    url = pages.url()
    pair = contrasted(tmp_path, tools, web(row(url), seen=(url,)), {"result": "ok"})
    assert "no valid verdicts.json" in pair.rs_out.out and "not judged" in pair.rs_out.out
    assert "no source" not in pair.rs_out.out


def test_a_mem_call_that_refuses_is_reported_and_marks_nothing(tmp_path, tools, pages):
    url = pages.url()
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        target = str(each.store / "knowledge/papers" / f"{NOTE_HANDLE}.md")
        # the verdict session deletes the note before the mem call runs
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(url), seen=(url,)),
            verdicts(notes=[confirmed(url)], py=f"os.remove({target!r})"),
        )
        outs.append(each.ask(*HOST))
    assert outs[0].code == outs[1].code == 0
    assert f"| {NOTE_HANDLE} | failed to write |" in outs[1].out
    assert json.loads((folder_of(rs) / "apply.json").read_text(encoding="utf-8"))["failed"]
    assert_answered_by_rust(py, rs)


# ---- the budget ----


def test_the_run_stops_and_reports_when_the_budget_is_passed(tmp_path, tools, pages):
    url = pages.url()
    pair = contrasted(
        tmp_path,
        tools,
        web(row(url), seen=(url,), cost=0.5),
        verdicts(notes=[confirmed(url)]),
        args=("--budget", "0.5"),
        need=rw.need(cost=0.05, contrast=[NOTE_HANDLE]),
    )
    assert len(pair.rs.fake.calls) == 2 and "Stopped: budget spent" in pair.rs_out.out
    assert "| paper-note | not judged |" in pair.rs_out.out


def test_a_session_that_reports_no_cost_stops_the_run(tmp_path, tools, pages):
    pair = contrasted(tmp_path, tools, {"silent": True})
    assert "Stopped: " in pair.rs_out.out and len(pair.rs.fake.calls) == 2


# ---- what a model wrote is shown escaped ----


def test_control_characters_of_a_row_a_reason_and_an_answer_are_shown_escaped(
    tmp_path, tools, pages
):
    """Wanted difference: Python prints the text of a model as it is, Rust escapes each control character but a line
    feed and a tab in the report, the report file and the log."""
    url = pages.url()
    odd = f"{url}\x1b[2J"
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(odd), row(url, kind="other\x07"), row(url), seen=(url,)),
            verdicts(notes=[confirmed(url)], answer="fine\x1b[31m red\x07 and \u202egone"),
        )
        outs.append(each.ask(*HOST))
    assert all(out.code == 0 for out in outs)
    folder = folder_of(rs)
    for shown in (outs[1].out, (folder / "report.txt").read_text(encoding="utf-8")):
        assert "\x1b" not in shown and "\x07" not in shown and "\u202e" not in shown
        assert "fine\\x1b[31m red\\x07 and \\u202egone" in shown
    log = (folder / "log.txt").read_text(encoding="utf-8")
    assert "\x1b" not in log
    assert "\x1b" in outs[0].out
    assert_answered_by_rust(py, rs)


def test_a_non_ascii_value_and_a_control_character_stay_escaped_in_check_json_and_apply_json(
    tmp_path, tools, pages
):
    """Wanted difference: the two files a run keeps are ASCII JSON whatever a model wrote (a row's text, a note
    handle), so no terminal or editor shows a character the file does not show; read back, the values are intact."""
    url = pages.url()
    odd_url = f"{url}\u00e9\x1b[2J"
    odd_note = "n\u00f6te\x07"
    py, rs = rw.both(tmp_path, tools)
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(odd_url), row(url), seen=(url,)),
            verdicts(notes=[confirmed(url, handle=odd_note)]),
        )
        out = each.ask(*HOST)
        assert out.code == 0
    folder = folder_of(rs)
    for name, key, expected in (
        ("check.json", "dropped", odd_url),
        ("apply.json", "refused", odd_note),
    ):
        text = (folder / name).read_text(encoding="utf-8")
        assert text.isascii(), name
        assert "\x1b" not in text and "\x07" not in text, name
        (kept,) = json.loads(text)[key]
        assert expected in kept["row"].values(), name
    assert_answered_by_rust(py, rs)


def test_an_invisible_character_of_a_verdict_answer_is_shown_as_an_escape(tmp_path, tools, pages):
    """Wanted difference: a zero-width space or a tag character (it can hide an instruction from the reader)
    is escaped in the report, the report file and the log."""
    url = pages.url()
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        rw.add_note(each, NOTE_HANDLE)
        each.fake.plan(
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(url), seen=(url,)),
            verdicts(notes=[confirmed(url)], answer="all\u200bgood\U000e0041 end"),
        )
        outs.append(each.ask(*HOST))
    assert outs[0].code == outs[1].code == 0
    folder = folder_of(rs)
    for shown in (outs[1].out, (folder / "report.txt").read_text(encoding="utf-8")):
        assert "all\\u200bgood\\U000e0041 end" in shown
        assert not {"\u200b", "\U000e0041"} & set(shown)
    assert not {"\u200b", "\U000e0041"} & set((folder / "log.txt").read_text(encoding="utf-8"))
    assert_answered_by_rust(py, rs)


# ---- the interrupt ----

SESSION_PID = "session.pid"


def sleeping(each: rw.World) -> dict:
    """A session that records its pid at the root of its world (the web session's folder is not fixed) and sleeps."""
    path = each.root / SESSION_PID
    return {"py": f"import time\nopen({str(path)!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)"}


def session_pid(each: rw.World) -> int:
    path = each.root / SESSION_PID
    return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0


class Interrupted(NamedTuple):
    code: int
    session_gone: bool
    err: str
    status: dict
    files: list[str]


def interrupted_run(each: rw.World, sig: int, step: str, url: str) -> Interrupted:
    rw.add_note(each, NOTE_HANDLE)
    plan = {
        "web": (rw.need(contrast=[NOTE_HANDLE]), sleeping(each)),
        "verdict": (
            rw.need(contrast=[NOTE_HANDLE]),
            web(row(url), seen=(url,)),
            sleeping(each),
        ),
    }[step]
    each.fake.plan(*plan)
    args = (rw.QUESTION, *HOST, "--store", str(each.store))
    ended, cleanup = dw.signal_run(
        each, (*args, "--claude", str(each.fake.binary)), sig, lambda: session_pid(each)
    )
    try:
        status = each.status()
        files = sorted(
            found.relative_to(each.runs).as_posix().split("/", 1)[1]
            for found in each.runs.glob("*/**/*")
            if found.is_file()
        )
    finally:
        err = cleanup()
    return Interrupted(
        ended.code,
        ended.session_gone,
        err,
        {key: status.get(key) for key in ("state", "cost", "reason", "depth")},
        files,
    )


SIGNAL_EXIT = {"SIGINT": 130, "SIGTERM": 143}


@pytest.mark.skipif(WINDOWS, reason="a POSIX signal")
@pytest.mark.parametrize("step", ["web", "verdict"])
@pytest.mark.parametrize("name", ["SIGINT", "SIGTERM"])
def test_an_interrupted_run_kills_its_session_and_does_nothing_more(
    tmp_path, tools, pages, step, name
):
    """The session is gone, nothing more is fetched, judged or applied, the status stays `running` and there is no
    report: what Python leaves after Ctrl+C. Only SIGINT is compared (Python dies at once on SIGTERM)."""
    py, rs = rw.both(tmp_path, tools)
    sig = getattr(signal, name)
    ended = interrupted_run(rs, sig, step, pages.url())
    assert (ended.code, ended.session_gone) == (SIGNAL_EXIT[name], True)
    assert ended.status["state"] == "running" and f"interrupted by {name}" in ended.err
    assert not any(file.endswith(("report.txt", "apply.json")) for file in ended.files)
    scratch = [Path(call["cwd"]) for call in rs.fake.calls if "WebSearch,WebFetch" in call["argv"]]
    assert scratch and not any(folder.exists() for folder in scratch), "the web folder was left"
    assert (step == "verdict") == any(file.endswith("check.json") for file in ended.files)
    note = (rs.store / "knowledge/papers" / f"{NOTE_HANDLE}.md").read_text(encoding="utf-8")
    assert "confirmed" not in note
    if name == "SIGINT":
        left = interrupted_run(py, sig, step, pages.url())
        assert left.session_gone and left.code in {130, -signal.SIGINT}
        assert (left.status, left.files) == (ended.status, ended.files)
