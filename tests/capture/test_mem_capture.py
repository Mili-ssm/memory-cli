"""`bin/mem-capture run`: the offline trial of capture from a transcript, with a fake `claude` and invented transcripts."""

import datetime
import json
import os
import subprocess
import time
from pathlib import Path
from types import SimpleNamespace

import pytest
from memory_cli.capture import apply as capture_apply
from memory_cli.capture import prompt as capture_prompt
from memory_cli.capture import window as capture_window
from memory_cli.core import headless, mem_child, resources, write_lock
from memory_cli.entry import capture as capture_entry
from memory_cli.memories import records
from support.capture import FAKE, GOOD, OWNER, entry
from support.executables import write_fake
from support.launch import dispatch_mem, mem_run, run_entry
from support.markers import needs_uv, posix_permissions, process_temp_roots
from support.modes import assert_mode
from support.privileges import running_as_root

CAPTURE = resources.mem_command("mem-capture")
MODE_FILE = 0o600
MODE_DIR = 0o700
USAGE_EXIT = 2
OWNER_LINE = 3
EXTRACT_PARTS = 2
WRITTEN_THREE = 3
RULES_CHARS = 30_000
WORK_PLACEHOLDER = "{work}"  # the brief must not leave this template field unfilled

PARAPHRASE = {
    **GOOD,
    "claim": "Prefer a real database over a mock when testing storage code here.",
    "evidence": "the owner asked us to stop mocking the database",
}


def transcript(path, owners=(OWNER, "ok, continue", "run the suite again")):
    lines = []
    for text in owners:
        lines += [
            entry("user", text),
            entry("assistant", [{"type": "text", "text": "Working on it."}]),
        ]
    path.write_text("\n".join(json.dumps(x) for x in lines) + "\n", encoding="utf-8")
    return path


@pytest.fixture
def mem_world(tmp_path, monkeypatch):
    fake = write_fake(tmp_path, "fake-claude", FAKE)
    cands = tmp_path / "cands.json"
    cands.write_text(json.dumps([GOOD, PARAPHRASE]))
    monkeypatch.setenv("FAKE_CALLS", str(tmp_path / "calls"))
    monkeypatch.setenv("FAKE_CANDIDATES", str(cands))
    monkeypatch.setenv("TMPDIR", str(tmp_path / "tmp"))
    monkeypatch.setenv("TEMP", str(tmp_path / "tmp"))  # Windows reads these two, not TMPDIR
    monkeypatch.setenv("TMP", str(tmp_path / "tmp"))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))  # never the real global memories
    monkeypatch.setenv("HOME", str(tmp_path / "home"))  # no real instruction file is ever read
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / "config"))
    (tmp_path / "tmp").mkdir()

    (tmp_path / "sessions").mkdir()
    project = tmp_path / "project"
    project.mkdir()
    return SimpleNamespace(
        tmp=tmp_path,
        fake=fake,
        cands=cands,
        transcript=transcript(tmp_path / "sessions" / "abc.jsonl"),
        out=tmp_path / "results" / "deep" / "out.json",
        project=project,
        calls=lambda: (
            [json.loads(x) for x in (tmp_path / "calls").read_text().splitlines()]
            if (tmp_path / "calls").exists()
            else []
        ),
    )


def _run_argv(w, extra, transcript_path):
    return [
        "run",
        "--transcript",
        str(transcript_path or w.transcript),
        "--out",
        str(w.out),
        "--project",
        str(w.project),
        "--claude",
        str(w.fake),
        *extra,
    ]


def run_process(w, *extra, mode="good", env=None, transcript_path=None):
    """`run` as a real `bin/mem-capture` process: the one launch check per command path (the others run in-process)."""
    cmd = [*CAPTURE, *_run_argv(w, extra, transcript_path)]
    # the suite's conftest sets MEM_PROJECT to an isolated folder; mem-capture resolves --project like mem does, so drop it
    base = {k: v for k, v in os.environ.items() if k != "MEM_PROJECT"}
    return subprocess.run(
        cmd,
        env={**base, "FAKE_MODE": mode, **(env or {})},
        capture_output=True,
        text=True,
        check=False,
    )


def run(w, *extra, mode="good", env=None, transcript_path=None):
    """The same call as `run_process`, in-process through `capture_entry.main(argv)`: the output is captured, the
    `bin/mem` calls of `--write` run in-process (the fake `claude` stays a process) and the process environment and
    working folder must come back unchanged."""
    argv = _run_argv(w, extra, transcript_path)
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(subprocess, "run", dispatch_mem(subprocess.run))
        # the suite's conftest sets MEM_PROJECT to an isolated folder; mem-capture resolves --project like mem does
        base = {k: v for k, v in os.environ.items() if k != "MEM_PROJECT"}
        return run_entry(capture_entry.main, argv, env={**base, "FAKE_MODE": mode, **(env or {})})


def mem_in(w, *args, stdin=None):
    """`bin/mem *args` in-process, on the world's project."""
    return mem_run(
        *args, env={**os.environ, "MEM_PROJECT": str(w.project)}, cwd=w.project, stdin=stdin
    )


def result(w):
    return json.loads(w.out.read_text())


def test_main_takes_its_arguments_from_argv(mem_world, capsys):
    argv = ["run", "--transcript", str(mem_world.transcript), "--out", str(mem_world.out)]
    argv += ["--project", str(mem_world.project), "--claude", str(mem_world.fake)]
    assert capture_entry.main(argv) == 0
    assert capsys.readouterr().out == "mem-capture: 1 kept, 1 dropped, lines 1-6, cost 0.030\n"
    assert result(mem_world)["candidates"] == [{**GOOD}]


@needs_uv
@pytest.mark.slow
def test_run_writes_validated_candidates(mem_world):
    done = run_process(mem_world)
    assert done.returncode == 0, done.stderr
    assert done.stdout == "mem-capture: 1 kept, 1 dropped, lines 1-6, cost 0.030\n"
    r = result(mem_world)
    assert r["candidates"] == [{**GOOD}] and [d["reason"] for d in r["dropped"]] == [
        "evidence not in the transcript"
    ]
    assert (
        r["transcript"] == "abc.jsonl"
        and r["lines"] == [1, 6]
        and r["model"] == "haiku"
        and r["reason"] is None
    )
    assert r["cost"] == pytest.approx(0.03)
    assert (
        r["extract"]["parts"] == 1
        and r["extract"]["cut"] is False
        and r["extract"]["lines"]["OWNER"] == OWNER_LINE
    )
    assert_mode(mem_world.out, MODE_FILE)
    assert_mode(mem_world.out.parent, MODE_DIR)
    assert_mode(mem_world.out.parent.parent, MODE_DIR)


def test_the_session_gets_no_bash_and_no_hooks(mem_world):
    assert run(mem_world).returncode == 0
    assert run(mem_world, "--model", "sonnet", "--budget", "0.75").returncode == 0
    first, second = mem_world.calls()
    args = first["args"]
    work = first["cwd"]
    disallowed = args[args.index("--disallowedTools") + 1 : args.index("--output-format")]
    assert {"Bash", "WebSearch", "WebFetch"} <= set(disallowed)
    allowed = args[args.index("--allowedTools") + 1 : args.index("--disallowedTools")]
    assert [t.split("(")[0] for t in allowed] == ["Read", "Write", "Edit"] and all(
        # the engine resolves the work folder (macOS /var -> /private/var), the path the fake reports as its cwd
        t.split("(", 1)[1][:-4] == headless.permission_path(os.path.realpath(work))
        for t in allowed
    )
    assert json.loads(first["settings"])["disableAllHooks"] is True
    assert (
        args[args.index("--model") + 1] == "haiku"
        and args[args.index("--max-budget-usd") + 1] == "0.2500"
    )
    prompt = args[args.index("-p") + 1]
    prompt_work = prompt.split("Files in ", 1)[1].split(":\n", 1)[
        0
    ]  # not ":": a Windows drive has one
    assert (
        os.path.realpath(prompt_work) == os.path.realpath(work) and WORK_PLACEHOLDER not in prompt
    )
    assert second["args"][second["args"].index("--model") + 1] == "sonnet"
    assert second["args"][second["args"].index("--max-budget-usd") + 1] == "0.7500"
    assert result(mem_world)["model"] == "sonnet"


def test_a_long_extract_is_given_in_parts(mem_world):
    transcript(mem_world.transcript, [f"{i} " + "x" * 1900 for i in range(30)] + [OWNER])
    assert run(mem_world).returncode == 0
    call = mem_world.calls()[0]
    assert {"extract-1.txt", "extract-2.txt", "recorded.txt"} <= set(call["files"])
    assert result(mem_world)["extract"]["parts"] == EXTRACT_PARTS


def test_recorded_claims_reach_the_work_folder(mem_world):
    claim = "Always run the validator before a commit."
    done = mem_in(mem_world, "remember", "--kind", "lesson", "--claim", claim)
    assert done.returncode == 0, done.stderr
    copy = mem_world.tmp / "recorded-copy.txt"
    assert run(mem_world, env={"FAKE_COPY_RECORDED": str(copy)}).returncode == 0
    assert copy.read_text().splitlines()[0].split("\t")[1] == claim
    other = mem_world.tmp / "other"
    other.mkdir()
    mem_world.project = other
    assert run(mem_world, env={"FAKE_COPY_RECORDED": str(copy)}).returncode == 0
    assert not copy.read_text()


def test_a_short_session_is_not_sent(mem_world):
    transcript(mem_world.transcript, [OWNER, "go on"])
    done = run(mem_world, mode="never")
    assert done.returncode == 0, done.stderr
    r = result(mem_world)
    assert (
        r["reason"] == "too short"
        and r["candidates"] == []
        and r["cost"] is None
        and mem_world.calls() == []
    )


@pytest.mark.parametrize(("lines", "sent"), [(12, True), (3, False)])
def test_a_long_session_with_few_owner_lines_is_sent(mem_world, lines, sent):
    """A long autonomous stretch is read with fewer owner lines (ADR 0049 of Agent-Skills): 12 agent lines of
    1,000 characters pass MIN_TAIL_CHARS, 3 do not."""
    transcript(mem_world.transcript, [OWNER, "go on"])
    work = [
        entry("assistant", [{"type": "text", "text": f"{i} " + "x" * 1000}]) for i in range(lines)
    ]
    with mem_world.transcript.open("a", encoding="utf-8") as f:
        f.write("".join(json.dumps(item) + "\n" for item in work))
    done = run(mem_world)
    assert done.returncode == 0, done.stderr
    r = result(mem_world)
    assert (r["reason"] != "too short") is sent and bool(mem_world.calls()) is sent


@pytest.mark.parametrize("mode", ["nothing", "badjson", "exit1", "missing"])
def test_failures_write_a_reason(mem_world, mode):
    path = mem_world.tmp / "nope.jsonl" if mode == "missing" else None
    done = run(mem_world, mode="good" if mode == "missing" else mode, transcript_path=path)
    assert done.returncode == 1 and len(done.stderr.splitlines()) == 1 and not done.stdout
    r = result(mem_world)
    assert r["reason"] and r["candidates"] == [] and r["dropped"] == []
    assert_mode(mem_world.out, MODE_FILE)
    assert r["transcript"] == ("nope.jsonl" if mode == "missing" else "abc.jsonl")


def test_the_work_folder_is_removed(mem_world):
    assert run(mem_world).returncode == 0
    work = Path(mem_world.calls()[0]["cwd"])
    assert (
        not work.exists()
        and not work.parent.exists()
        and list((mem_world.tmp / "tmp").iterdir()) == []
    )
    assert run(mem_world, "--keep-work").returncode == 0
    kept = Path(mem_world.calls()[1]["cwd"])
    assert (kept / "candidates.json").is_file()
    assert_mode(kept, MODE_DIR)


def remember(w, *extra, claim):
    done = mem_in(w, "remember", "--kind", "lesson", "--claim", claim, *extra)
    assert done.returncode == 0, done.stderr
    return done.stdout


def test_retired_memories_are_not_recorded_and_global_ones_are(mem_world):
    live, gone, glob = (
        "Always run the validator before a commit.",
        "Never bump the version outside a release.",
        "Briefs for subagents must carry their own acceptance criteria.",
    )
    remember(mem_world, claim=live)
    out = remember(mem_world, claim=gone)
    handle = next(w for w in out.split() if w.startswith("m:")).strip(".,;:")
    done = mem_in(mem_world, "forget", handle, "--because", "no longer true")
    assert done.returncode == 0, done.stderr
    remember(mem_world, "--global", claim=glob)
    copy = mem_world.tmp / "recorded-copy.txt"
    assert run(mem_world, env={"FAKE_COPY_RECORDED": str(copy)}).returncode == 0
    rows = [l.split("\t") for l in copy.read_text().splitlines()]
    assert sorted(r[1] for r in rows) == sorted([live, glob])
    assert [r[0] for r in rows if r[1] == glob] == ["(general)"] and next(
        r[0] for r in rows if r[1] == live
    ).startswith("m:")
    assert all(not r[0].startswith("m:") or r[1] != gone for r in rows)


def test_a_symlinked_out_is_refused_and_its_target_untouched(mem_world):
    target = mem_world.tmp / "precious.txt"
    target.write_text("keep me")
    mem_world.out = mem_world.tmp / "link.json"
    mem_world.out.symlink_to(target)
    done = run(mem_world)
    assert done.returncode == 1 and len(done.stderr.splitlines()) == 1 and not done.stdout
    assert target.read_text() == "keep me" and mem_world.calls() == []


def test_an_existing_regular_out_is_replaced_with_mode_0600(mem_world):
    mem_world.out.parent.mkdir(parents=True)
    mem_world.out.write_text("old")
    mem_world.out.chmod(0o644)
    assert run(mem_world).returncode == 0
    assert_mode(mem_world.out, MODE_FILE)
    assert result(mem_world)["transcript"] == "abc.jsonl"


@pytest.mark.parametrize("claude", ["/nope/claude", "NOT-EXEC"])
def test_a_missing_or_non_executable_claude_writes_a_reason(mem_world, claude):
    if claude == "NOT-EXEC":
        claude = mem_world.tmp / "plain"
        claude.write_text("x")
        claude.chmod(0o644)
    mem_world.fake = claude
    done = run(mem_world)
    assert (
        done.returncode == 1
        and len(done.stderr.splitlines()) == 1
        and "Traceback" not in done.stderr
    )
    r = result(mem_world)
    assert r["reason"] and r["candidates"] == [] and r["cost"] is None


def test_out_inside_a_repository_is_refused(mem_world):
    (mem_world.tmp / "repo" / ".git").mkdir(parents=True)
    mem_world.out = mem_world.tmp / "repo" / "sub" / "out.json"
    done = run(mem_world)
    assert done.returncode == 1 and len(done.stderr.splitlines()) == 1 and not done.stdout
    assert (
        not mem_world.out.exists() and not mem_world.out.parent.exists() and mem_world.calls() == []
    )


def test_a_large_candidates_file_is_not_read(mem_world):
    mem_world.cands.write_text(json.dumps([{**GOOD, "context": "x" * 1_000_001}]))
    done = run(mem_world)
    assert done.returncode == 1 and len(done.stderr.splitlines()) == 1
    assert result(mem_world)["reason"] == "candidates file too large"


@pytest.mark.parametrize("value", ["nan", "inf", "0", "-1", "abc"])
def test_a_bad_budget_is_a_usage_error(mem_world, value):
    done = run(mem_world, "--budget", value, mode="never")
    assert done.returncode == USAGE_EXIT and mem_world.calls() == [] and not mem_world.out.exists()


def test_unprocessable_lines_are_counted(mem_world):
    with mem_world.transcript.open("a", encoding="utf-8") as f:
        f.write(
            "1" * 5000 + "\n"
        )  # json.loads raises a ValueError (int digit limit), not a JSONDecodeError
    assert run(mem_world).returncode == 0
    assert result(mem_world)["extract"]["skipped"] == 1


def lapsed_memory(w, claim, days_ago, origin="transcript"):
    today = datetime.date.today() - datetime.timedelta(days=days_ago + 30)
    return records.write_memory(
        records.project_dir(w.project),
        "project",
        kind="lesson",
        claim=claim,
        body="b\n",
        today=today,
        origin=origin,
        reach="project",
        weight="medium",
        sources=["session aaa"],
    )


def recorded_of(w, *extra, env=None):
    copy = w.tmp / "recorded-copy.txt"
    assert run(w, *extra, env={"FAKE_COPY_RECORDED": str(copy), **(env or {})}).returncode == 0
    return copy.read_text()


def test_recorded_lines_hold_handles_for_the_project_only(mem_world):
    handle = next(
        w
        for w in remember(mem_world, claim="Always run the validator before a commit.").split()
        if w.startswith("m:")
    ).strip(".,;:")
    remember(
        mem_world,
        "--global",
        claim="Briefs for subagents must carry their own acceptance criteria.",
    )
    lines = recorded_of(mem_world).splitlines()
    assert f"{handle}\tAlways run the validator before a commit." in lines
    assert "(general)\tBriefs for subagents must carry their own acceptance criteria." in lines


def test_a_lapsed_unconfirmed_transcript_memory_is_listed_and_an_old_one_is_not(mem_world):
    m = lapsed_memory(mem_world, "Pin the tool version in the lockfile before a release.", 10)
    old = lapsed_memory(mem_world, "Rotate the log files on the weekly schedule here.", 200)
    assert m.valid_until is not None and old.valid_until is not None
    text = recorded_of(mem_world)
    assert f"m:{m.handle}\tPin the tool version in the lockfile before a release." in text
    assert "Rotate the log files" not in text


def test_the_lapsed_lifetime_of_the_settings_decides_which_lapsed_memory_is_listed(mem_world):
    m = lapsed_memory(mem_world, "Pin the tool version in the lockfile before a release.", 10)
    (records.project_dir(mem_world.project) / "mem-project.yaml").write_text(
        "lifetimes: {lapsed: 5}\n"
    )
    assert f"m:{m.handle}" not in recorded_of(mem_world)


def test_the_lapsed_lifetime_of_the_store_decides_which_lapsed_memory_is_listed(mem_world):
    m = lapsed_memory(mem_world, "Pin the tool version in the lockfile before a release.", 10)
    store = mem_world.tmp / "store"
    store.mkdir()
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {lapsed: 5}\n")
    assert f"m:{m.handle}" in recorded_of(mem_world)
    assert f"m:{m.handle}" not in recorded_of(mem_world, env={"MEM_STORE": str(store)})


def test_a_refuted_memory_is_not_listed_and_the_lapse_window_is_60_days(mem_world):
    refuted = lapsed_memory(mem_world, "Pin the tool version in the lockfile before a release.", 10)
    refuted.path.write_text(refuted.path.read_text().replace("status: active", "status: refuted"))
    recent = lapsed_memory(mem_world, "Rotate the log files on the weekly schedule here.", 59)
    lapsed_memory(mem_world, "Name the feature flags after their owner team.", 61)
    text = recorded_of(mem_world)
    assert "Pin the tool version" not in text and "Name the feature flags" not in text
    assert f"m:{recent.handle}\tRotate the log files on the weekly schedule here." in text


def test_a_missing_project_folder_is_a_usage_error(mem_world):
    mem_world.project = mem_world.tmp / "nowhere"
    done = run(mem_world, mode="never")
    assert (
        done.returncode == USAGE_EXIT
        and mem_world.calls() == []
        and len(done.stderr.splitlines()) == 1
    )
    assert not mem_world.out.exists()


def test_the_project_flag_wins_over_mem_project_and_only_its_name_is_recorded(mem_world):
    other = mem_world.tmp / "other"
    other.mkdir()
    subprocess.run(["git", "init", "-q", str(other)], check=True)
    subprocess.run(["git", "init", "-q", str(mem_world.project)], check=True)
    remember(mem_world, claim="Always run the validator before a commit.")
    copy = mem_world.tmp / "recorded-copy.txt"
    done = run(mem_world, env={"MEM_PROJECT": str(other), "FAKE_COPY_RECORDED": str(copy)})
    assert done.returncode == 0, done.stderr
    assert "Always run the validator" in copy.read_text()
    assert result(mem_world)["project"] == "project"


def test_a_huge_instruction_file_is_read_only_up_to_the_cap(mem_world, monkeypatch):
    module = capture_prompt
    (mem_world.project / "CLAUDE.md").write_text("x" * 100_000)
    seen = []
    real = Path.open

    def spy(self, *a, **k):
        f = real(self, *a, **k)
        if self.name == "CLAUDE.md":
            inner = f.read
            f.read = lambda n=-1: seen.append(n) or inner(n)
        return f

    monkeypatch.setattr(Path, "open", spy)
    text, cut = module.rules_text(mem_world.project)
    assert cut and seen and all(0 < n <= module.RULES_LIMIT + 1 for n in seen)
    assert text.count("x") == module.RULES_LIMIT


def test_rules_hold_the_project_and_the_config_instruction_files(mem_world):
    (mem_world.project / "CLAUDE.md").write_text("Project rule: keep the changelog current.\n")
    (mem_world.tmp / "config").mkdir()
    (mem_world.tmp / "config" / "CLAUDE.md").write_text("Owner rule: answer in Spanish.\n")
    copy = mem_world.tmp / "rules-copy.txt"
    assert run(mem_world, env={"FAKE_COPY_RULES": str(copy)}).returncode == 0
    text = copy.read_text()
    assert text.index("## CLAUDE.md\nProject rule: keep the changelog current.") < text.index(
        "## CLAUDE.md\nOwner rule: answer in Spanish."
    )
    r = result(mem_world)["extract"]
    assert r["rules_chars"] == len(text) and r["rules_cut"] is False


def test_no_rules_leaves_the_file_empty_and_none_found_too(mem_world):
    (mem_world.project / "CLAUDE.md").write_text("Project rule: keep the changelog current.\n")
    copy = mem_world.tmp / "rules-copy.txt"
    assert run(mem_world, "--no-rules", env={"FAKE_COPY_RULES": str(copy)}).returncode == 0
    assert not copy.read_text() and result(mem_world)["extract"]["rules_chars"] == 0
    (mem_world.project / "CLAUDE.md").unlink()
    assert run(mem_world, env={"FAKE_COPY_RULES": str(copy)}).returncode == 0
    assert not copy.read_text()


def test_a_huge_rules_file_is_cut(mem_world):
    (mem_world.project / "CLAUDE.md").write_text("x" * 100_000)
    copy = mem_world.tmp / "rules-copy.txt"
    assert run(mem_world, env={"FAKE_COPY_RULES": str(copy)}).returncode == 0
    text = copy.read_text()
    assert text.startswith("## CLAUDE.md\n") and text.rstrip("\n").endswith("\n[...] cut")
    assert text.count("x") == RULES_CHARS
    r = result(mem_world)["extract"]
    assert r["rules_cut"] is True and r["rules_chars"] == len(text)


def test_a_subfolder_of_a_git_project_reads_that_projects_memories(mem_world):
    subprocess.run(["git", "init", "-q", str(mem_world.project)], check=True)
    sub = mem_world.project / "src" / "deep"
    sub.mkdir(parents=True)
    remember(mem_world, claim="Always run the validator before a commit.")
    mem_world.project = sub
    assert "Always run the validator" in recorded_of(mem_world)


def test_same_as_reaches_the_result_and_the_brief_names_the_files(mem_world):
    claim = "Do not mock the database in this project's tests: a mock hid a broken migration."
    handle = next(w for w in remember(mem_world, claim=claim).split() if w.startswith("m:")).strip(
        ".,;:"
    )
    mem_world.cands.write_text(json.dumps([{**GOOD, "same_as": handle}]))
    assert run(mem_world).returncode == 0
    assert result(mem_world)["candidates"][0]["same_as"] == handle
    prompt = mem_world.calls()[0]["args"][mem_world.calls()[0]["args"].index("-p") + 1]
    assert "rules.txt" in prompt and '"same_as"' in prompt


# --- --write: code applies the kept candidates to the project's memory through bin/mem ---

CLAIM2 = "Pin the tool version in the lockfile: in one session an unpinned update broke the build."
OWNER2 = (
    "Please pin the tool version in the lockfile, an unpinned update broke the build yesterday."
)
OWNER_LINES = (OWNER, OWNER2, "run the suite again")
SECOND = {
    **GOOD,
    "claim": CLAIM2,
    "evidence": "pin the tool version in the lockfile",
    "context": "before a release",
}
TOKEN = "ghp_" + "a" * 36  # built from parts: obviously fake


def go(w, cands, *extra, **kw):
    w.cands.write_text(json.dumps(cands))
    return run(w, "--write", *extra, **kw)


def mem(w, *args, stdin=None):
    return mem_in(w, *args, stdin=stdin)


def handle_of(out):
    return next(x for x in out.split() if x.startswith("m:")).strip(".,;:")


def written(w):
    return result(w)["written"]


def files(w):
    return sorted((w.project / ".memory").glob("*.md")) if (w.project / ".memory").is_dir() else []


def other_session(w, claim, origin=("--origin", "transcript"), weight="medium"):
    done = mem(
        w,
        "remember",
        "--kind=lesson",
        f"--claim={claim}",
        *origin,
        "--reach",
        "project",
        "--weight",
        weight,
        "--source",
        "session other",
        "--body-file",
        "-",
        stdin="Signal: x\n",
    )
    assert done.returncode == 0, done.stderr
    return handle_of(done.stdout)


def test_a_new_lesson_is_written_with_its_fields(mem_world):
    done = go(mem_world, [GOOD])
    assert done.returncode == 0, done.stderr
    w = written(mem_world)
    assert len(w) == 1 and w[0]["outcome"] == "remembered" and w[0]["reason"] is None
    assert w[0]["claim"] == GOOD["claim"][:80]
    listed = mem(mem_world, "memories").stdout
    assert (
        f"{w[0]['handle']}\t[memory:" in listed
        and "from transcript, unconfirmed" in listed
        and GOOD["claim"] in listed
    )
    (path,) = files(mem_world)
    text = path.read_text()
    assert "reach: project" in text and "weight: medium" in text and "session abc" in text
    assert (
        "Signal: owner_correction\nForm: recommendation\nEvidence: “never mock the database in these tests”"
        in text
    )
    assert (
        done.stdout
        == "mem-capture: 1 kept, 0 dropped, lines 1-6, cost 0.030, written 1 new, 0 sightings, 0 skipped\n"
    )


@needs_uv
@pytest.mark.slow
def test_write_works_as_a_process_calling_the_real_mem(mem_world):
    mem_world.cands.write_text(json.dumps([GOOD]))
    done = run_process(mem_world, "--write")
    assert done.returncode == 0, done.stderr
    assert done.stdout.endswith("written 1 new, 0 sightings, 0 skipped\n")
    assert [w["outcome"] for w in written(mem_world)] == ["remembered"] and len(
        files(mem_world)
    ) == 1


@pytest.mark.parametrize("own_day", [None, datetime.date(2024, 3, 5)], ids=["tomorrow", "older"])
def test_the_day_passed_to_mem_is_the_transcripts_never_past_today(mem_world, own_day):
    at = (
        time.time() + 86_400
        if own_day is None
        else datetime.datetime.combine(own_day, datetime.time(12)).timestamp()
    )
    os.utime(mem_world.transcript, (at, at))
    done = go(mem_world, [GOOD])
    assert done.returncode == 0, done.stderr
    assert [w["outcome"] for w in written(mem_world)] == ["remembered"]
    day = own_day or datetime.date.today()
    (record,) = files(mem_world)
    assert f"- {day.isoformat()} session abc " in record.read_text(encoding="utf-8")


def test_same_as_adds_this_session_and_establishes_a_medium_record(mem_world):
    handle = other_session(mem_world, GOOD["claim"])
    before = files(mem_world)
    done = go(mem_world, [{**GOOD, "same_as": handle}])
    assert done.returncode == 0, done.stderr
    assert written(mem_world) == [
        {"claim": GOOD["claim"][:80], "outcome": "sighting", "handle": handle, "reason": None}
    ]
    assert files(mem_world) == before
    text = before[0].read_text()
    assert (
        "session abc" in text
        and "session other" in text
        and "Seen again (owner_correction)" in text
    )
    listed = mem(mem_world, "memories").stdout
    assert ", from transcript]\t" in listed and "unconfirmed" not in listed  # listed, now confirmed
    assert "written 0 new, 1 sightings, 0 skipped" in done.stdout


def test_a_second_run_counts_nothing_twice(mem_world):
    first = go(
        mem_world,
        [GOOD, SECOND],
        transcript_path=transcript(mem_world.tmp / "sessions" / "abc.jsonl", OWNER_LINES),
    )
    assert first.returncode == 0, first.stderr
    handles = [x["handle"] for x in written(mem_world)]
    assert [x["outcome"] for x in written(mem_world)] == ["remembered", "remembered"]
    snapshot = {p.name: p.read_text() for p in files(mem_world)}
    same_as = [{**GOOD, "same_as": handles[0]}, {**SECOND, "same_as": handles[1]}]
    for cands in (same_as, [GOOD, SECOND]):
        again = go(mem_world, cands, transcript_path=mem_world.transcript)
        assert again.returncode == 0, again.stderr
        assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
            ("skipped", "this session already counted")
        ] * 2
        assert {p.name: p.read_text() for p in files(mem_world)} == snapshot
        assert "written 0 new, 0 sightings, 2 skipped" in again.stdout


def test_two_candidates_with_one_claim_count_once(mem_world):
    assert go(mem_world, [GOOD, {**GOOD}]).returncode == 0
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("remembered", None),
        ("skipped", "this session already counted"),
    ]
    assert len(files(mem_world)) == 1


def test_a_claim_the_owners_agent_wrote_by_hand_gains_this_session_once(mem_world):
    remember(mem_world, claim=GOOD["claim"])
    assert go(mem_world, [GOOD]).returncode == 0
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [("sighting", None)]
    after = files(mem_world)[0].read_text()
    assert after.count("session abc") == 1
    assert go(mem_world, [GOOD]).returncode == 0
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "this session already counted")
    ]
    assert files(mem_world)[0].read_text() == after


def test_the_same_claim_from_another_session_without_same_as_is_a_sighting(mem_world):
    handle = other_session(mem_world, GOOD["claim"], weight="strong")
    assert go(mem_world, [GOOD]).returncode == 0
    assert [(x["outcome"], x["handle"]) for x in written(mem_world)] == [("sighting", handle)]
    assert "session abc" in files(mem_world)[0].read_text() and len(files(mem_world)) == 1


def test_a_secret_is_refused_and_the_next_candidate_is_still_written(mem_world):
    secret = {
        **GOOD,
        "claim": f"Do not paste {TOKEN} into a test: it was leaked once in a log of this project.",
    }
    done = go(
        mem_world,
        [secret, SECOND],
        transcript_path=transcript(mem_world.tmp / "sessions" / "abc.jsonl", OWNER_LINES),
    )
    assert done.returncode == 0, done.stderr
    r = result(mem_world)
    if not r["candidates"] or r["candidates"][0]["claim"] != secret["claim"]:
        pytest.skip("capture.validate drops the token before it reaches --write")
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "refused: a secret"),
        ("remembered", None),
    ]
    assert len(files(mem_world)) == 1 and TOKEN not in files(mem_world)[0].read_text()


def test_a_claim_starting_with_a_dash_is_written(mem_world):
    dashed = {
        **GOOD,
        "claim": "- Do not mock the database in this project's tests: a mock hid a broken migration.",
    }
    assert go(mem_world, [dashed]).returncode == 0
    assert written(mem_world)[0]["outcome"] == "remembered", written(mem_world)


def test_a_subfolder_writes_into_the_project_roots_memory(mem_world):
    subprocess.run(["git", "init", "-q", str(mem_world.project)], check=True)
    sub = mem_world.project / "src" / "deep"
    sub.mkdir(parents=True)
    root = mem_world.project
    mem_world.project = sub
    assert go(mem_world, [GOOD]).returncode == 0
    assert written(mem_world)[0]["outcome"] == "remembered"
    assert len(list((root / ".memory").glob("*.md"))) == 1 and not (sub / ".memory").exists()


def test_without_write_nothing_is_stored(mem_world):
    done = run(mem_world)
    assert done.returncode == 0, done.stderr
    assert (
        "written" not in result(mem_world)
        and files(mem_world) == []
        and "written" not in done.stdout
    )


def test_a_failing_mem_is_a_skipped_outcome_and_not_a_failed_run(mem_world):
    (mem_world.project / ".memory").write_text("a file where the memory folder should be")
    done = go(
        mem_world,
        [GOOD, SECOND],
        transcript_path=transcript(mem_world.tmp / "sessions" / "abc.jsonl", OWNER_LINES),
    )
    assert done.returncode == 0, done.stderr
    assert [(x["outcome"], x["handle"]) for x in written(mem_world)] == [("skipped", None)] * 2
    assert all(x["reason"].startswith("mem failed (") for x in written(mem_world))
    assert "written 0 new, 0 sightings, 2 skipped" in done.stdout


def test_a_sighting_never_lands_on_a_global_record(mem_world):
    remember(mem_world, claim=GOOD["claim"])
    (project_file,) = files(mem_world)
    gmem = Path(os.environ["MEM_MEMORIES"])
    g = records.write_memory(
        gmem, "global", kind="lesson", claim=GOOD["claim"], body="", today=datetime.date.today()
    )
    assert g.handle == project_file.stem
    before = g.path.read_text()
    done = go(
        mem_world, [GOOD], env={"FAKE_DELETE": str(project_file)}
    )  # the record leaves the project after validation
    assert done.returncode == 0, done.stderr
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "not a memory of this project any more")
    ]
    assert g.path.read_text() == before and files(mem_world) == []


def global_lesson(
    claim=None, origin: str | None = "transcript", sources=("session s1 project 0123456789ab",)
):
    return records.write_memory(
        Path(os.environ["MEM_MEMORIES"]),
        "global",
        kind="lesson",
        claim=claim or GOOD["claim"],
        body="b\n",
        today=datetime.date.today(),
        origin=origin,
        weight="medium",
        sources=list(sources) if origin else [],
    )


def test_the_list_names_global_transcript_records_and_keeps_the_others_general(mem_world):
    quarantined = global_lesson()
    plain = global_lesson(
        "Briefs for subagents must carry their own acceptance criteria.", origin=None
    )
    assert records.quarantined(quarantined)
    lines = recorded_of(mem_world).splitlines()
    assert f"g:{quarantined.handle}\t{GOOD['claim']}" in lines
    assert "(general)\tBriefs for subagents must carry their own acceptance criteria." in lines
    assert not any(l.startswith(f"g:{plain.handle}") for l in lines)


def test_a_sighting_is_added_to_a_global_record_with_the_project_key_and_no_evidence(mem_world):
    g = global_lesson()
    env = {"MEM_COUNT_TEMP_PROJECTS": "1"}
    done = go(mem_world, [{**GOOD, "same_as": f"g:{g.handle}"}], env=env)
    assert done.returncode == 0, done.stderr
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [("sighting", None)]
    text = g.path.read_text()
    assert f"session abc project {records.project_key(mem_world.project)}" in text
    assert "Seen again (owner_correction)." in text
    assert GOOD["evidence"] not in text and "OWNER" not in text
    again = go(mem_world, [{**GOOD, "same_as": f"g:{g.handle}"}], env=env)
    assert again.returncode == 0, again.stderr
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "this session already counted")
    ]


def test_a_sighting_from_a_child_of_the_recorded_project_adds_the_edge_and_no_project(mem_world):
    parent = mem_world.tmp / "home" / "ws"
    child = parent / "child"
    for folder in (parent, child):
        (folder / ".memory").mkdir(parents=True)
    mem_world.project = child
    data = Path(os.environ["MEM_DATA"])
    data.mkdir(parents=True, exist_ok=True)
    (data / "projects.json").write_text(
        json.dumps({"ws": {"path": str(parent), "seen": "2026-12-02"}})
    )
    g = global_lesson(sources=(f"session s1 project {records.project_key(parent)}",))
    done = go(
        mem_world,
        [{**GOOD, "same_as": f"g:{g.handle}"}],
        env={"MEM_COUNT_TEMP_PROJECTS": "1"},
    )
    assert done.returncode == 0, done.stderr
    after = records.load_memories(Path(os.environ["MEM_MEMORIES"]), "global")[0]
    assert f"session abc project {records.project_key(child)}" in after.sources
    assert (
        f"project {records.project_key(child)} under {records.project_key(parent)}" in after.sources
    )
    assert len(records.projects(after)) == 1 and records.standing(after) == "unconfirmed"


@process_temp_roots
def test_a_temporary_project_adds_no_sighting_to_a_global_record(mem_world, monkeypatch):
    monkeypatch.delenv("MEM_COUNT_TEMP_PROJECTS", raising=False)
    g = global_lesson()
    before = g.path.read_text()
    done = go(mem_world, [{**GOOD, "same_as": f"g:{g.handle}"}])
    assert done.returncode == 0, done.stderr
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "a temporary project")
    ]
    assert g.path.read_text() == before


def test_under_temp(tmp_path, monkeypatch):
    monkeypatch.delenv("MEM_COUNT_TEMP_PROJECTS", raising=False)
    assert records.under_temp(tmp_path) and records.under_temp(Path("/tmp/x/../y"))
    assert not records.under_temp(Path("/"))
    monkeypatch.setenv("MEM_COUNT_TEMP_PROJECTS", "1")
    assert not records.under_temp(tmp_path)


def lapsed_global(claim, days_ago, status="active"):
    today = datetime.date.today()
    return records.write_memory(
        Path(os.environ["MEM_MEMORIES"]),
        "global",
        kind="lesson",
        claim=claim,
        body="b\n",
        today=today - datetime.timedelta(days=days_ago + 30),
        origin="transcript",
        weight="medium",
        valid_until=today - datetime.timedelta(days=days_ago),
        sources=["session s1 project 0123456789ab"],
    )


def test_global_transcript_records_are_listed_by_their_lapse_and_state(mem_world):
    near = lapsed_global("Pin the tool version in the lockfile before a release.", 10)
    lapsed_global("Rotate the log files on the weekly schedule here.", 61)
    gone = lapsed_global("Name the feature flags after their owner team.", 10)
    gone.path.write_text(gone.path.read_text().replace("status: active", "status: superseded"))
    forgotten = lapsed_global("Keep the fixture files small for the suite.", 10)
    forgotten.path.write_text(
        forgotten.path.read_text().replace("status: active", "status: forgotten")
    )
    broken = lapsed_global("Write the release notes before the tag is cut.", 10)
    broken.path.write_text(
        broken.path.read_text().replace("created:", "created: not-a-date\ncreated_was:", 1)
    )
    assert records.load_memories(
        Path(os.environ["MEM_MEMORIES"]), "global"
    )  # the broken file is read, with an error
    text = recorded_of(mem_world)
    assert f"g:{near.handle}\tPin the tool version in the lockfile before a release." in text
    for claim in (
        "Rotate the log files",
        "Name the feature flags",
        "Keep the fixture files",
        "Write the release notes",
    ):
        assert claim not in text, claim


def apply_direct(mem_world, monkeypatch, handle, mem=None):
    mod = capture_apply
    if mem is not None:
        monkeypatch.setattr(mod, "MEM", [str(mem)])
    monkeypatch.setenv("MEM_COUNT_TEMP_PROJECTS", "1")
    item = {**GOOD, "same_as": f"g:{handle}"}
    return mod.apply_one(item, "session abc", {**os.environ, "MEM_PROJECT": str(mem_world.project)})


def script(mem_world, body):
    return write_fake(
        mem_world.tmp, "fake-mem", "import sys\nfrom pathlib import Path\n" + body + "\n"
    )


def test_a_global_record_removed_after_the_list_is_skipped_without_calling_mem(
    mem_world, monkeypatch
):
    g = global_lesson()
    g.path.unlink()
    marker = mem_world.tmp / "called"
    fake = script(mem_world, f"Path({str(marker)!r}).touch()")
    assert apply_direct(mem_world, monkeypatch, g.handle, fake) == (
        "skipped",
        None,
        "not a global memory any more",
    )
    assert not marker.exists()


def test_a_superseded_global_record_is_skipped_without_calling_mem(mem_world, monkeypatch):
    g = global_lesson()
    records.update(g, datetime.date.today(), status="superseded")
    marker = mem_world.tmp / "called"
    fake = script(mem_world, f"Path({str(marker)!r}).touch()")
    assert apply_direct(mem_world, monkeypatch, g.handle, fake) == (
        "skipped",
        None,
        "not a global memory any more",
    )
    assert not marker.exists()


def test_the_brief_keeps_its_leave_out_rule(mem_world, monkeypatch):
    brief = capture_prompt.BRIEF
    assert "what the code, the git history or the project's documents already state" in brief
    assert "Only what a (general) line" not in brief


def test_a_global_sighting_reports_the_exit_code_of_a_failing_mem(mem_world, monkeypatch):
    g = global_lesson()
    for code in (2, 4):
        fake = script(mem_world, f"sys.exit({code})")
        assert apply_direct(mem_world, monkeypatch, g.handle, fake) == (
            "skipped",
            None,
            f"mem failed ({code})",
        )
    assert apply_direct(mem_world, monkeypatch, g.handle, script(mem_world, "sys.exit(3)")) == (
        "skipped",
        None,
        "this session already counted",
    )


def test_a_global_sighting_with_a_mem_that_cannot_run_is_skipped(mem_world, monkeypatch):
    g = global_lesson()
    result_ = apply_direct(mem_world, monkeypatch, g.handle, mem_world.tmp / "no-such-mem")
    assert result_ == ("skipped", None, "mem could not run")


def test_a_vanished_global_record_is_skipped(mem_world):
    g = global_lesson()
    g.path.unlink()
    done = go(
        mem_world, [{**GOOD, "same_as": "g:" + g.handle}], env={"MEM_COUNT_TEMP_PROJECTS": "1"}
    )
    assert done.returncode == 0, done.stderr
    # the candidate is dropped by validation (not in the list) or skipped at apply time: never written anywhere
    assert [x["outcome"] for x in written(mem_world)] in ([], ["skipped"]) and files(
        mem_world
    ) == []


def test_an_m_handle_never_reaches_a_global_record(mem_world):
    g = global_lesson()
    before = g.path.read_text()
    done = go(
        mem_world, [{**GOOD, "same_as": f"m:{g.handle}"}], env={"MEM_COUNT_TEMP_PROJECTS": "1"}
    )
    assert done.returncode == 0, done.stderr
    assert g.path.read_text() == before and files(mem_world) == []


def test_one_odd_candidate_does_not_stop_the_run(mem_world):
    third = {
        **GOOD,
        "claim": "Keep the fixtures small: a huge one made the suite crawl for a week.",
        "evidence": "keep the fixtures small, they were slow",
        "context": "slow suite",
    }
    odd = {**SECOND, "claim": CLAIM2 + " \ud800"}
    owners = (OWNER, OWNER2, "Also keep the fixtures small, they were slow last week.")
    done = go(
        mem_world,
        [GOOD, odd, third],
        transcript_path=transcript(mem_world.tmp / "sessions" / "abc.jsonl", owners),
    )
    assert done.returncode == 0, done.stderr
    assert [x["outcome"] for x in written(mem_world)] == ["remembered", "remembered", "remembered"]
    assert len(files(mem_world)) == WRITTEN_THREE


def test_run_forward_reports_more(mem_world):
    transcript(mem_world.transcript, [f"{i} " + "x" * 1900 for i in range(100)] + [OWNER])
    total = len(mem_world.transcript.read_text().splitlines())
    assert run(mem_world, "--forward").returncode == 0
    r = result(mem_world)
    assert r["lines"][1] < total and r["extract"]["more"] is True
    assert run(mem_world).returncode == 0
    assert result(mem_world)["extract"]["more"] is False


def test_run_window_is_importable_and_quiet(mem_world, capsys, monkeypatch):
    mod = capture_window
    transcript(mem_world.transcript, [OWNER, "go on"])
    result_dict, code = mod.run_window(
        mem_world.transcript,
        mem_world.out,
        mem_world.project,
        0,
        "haiku",
        0.25,
        None,
        False,
        False,
        quiet=True,
    )
    assert code == 0 and result_dict["reason"] == "too short"
    assert not capsys.readouterr().out and result(mem_world)["reason"] == "too short"


def test_run_window_allow_out_in_repo_only_skips_the_repository_refusal(mem_world, monkeypatch):
    mod = capture_window
    transcript(mem_world.transcript, [OWNER, "go on"])
    repo = mem_world.tmp / "repo"
    (repo / ".git").mkdir(parents=True)
    out = repo / "deep" / "out.json"
    refused, code = mod.run_window(
        mem_world.transcript,
        out,
        mem_world.project,
        0,
        "haiku",
        0.25,
        None,
        False,
        False,
        quiet=True,
    )
    assert code == 1 and "inside a repository" in refused["reason"] and not out.exists()
    allowed, code = mod.run_window(
        mem_world.transcript,
        out,
        mem_world.project,
        0,
        "haiku",
        0.25,
        None,
        False,
        False,
        allow_out_in_repo=True,
        quiet=True,
    )
    assert (
        code == 0
        and allowed["reason"] == "too short"
        and json.loads(out.read_text())["reason"] == "too short"
    )


def test_run_window_refuses_a_symlinked_out_even_when_allowed(mem_world, monkeypatch):
    mod = capture_window
    transcript(mem_world.transcript, [OWNER, "go on"])
    target = mem_world.tmp / "target.json"
    link = mem_world.tmp / "link.json"
    link.symlink_to(target)
    refused, code = mod.run_window(
        mem_world.transcript,
        link,
        mem_world.project,
        0,
        "haiku",
        0.25,
        None,
        False,
        False,
        allow_out_in_repo=True,
        quiet=True,
    )
    assert code == 1 and refused["reason"] == "--out is a symlink; refusing to write through it"
    assert not target.exists()


def test_run_window_early_refusal_carries_the_printed_text(mem_world, capsys, monkeypatch):
    mod = capture_window
    refused, code = mod.run_window(
        mem_world.transcript,
        mem_world.out,
        mem_world.tmp / "missing",
        0,
        "haiku",
        0.25,
        None,
        False,
        False,
        quiet=True,
    )
    assert code == USAGE_EXIT and refused["reason"] == "--project is not a folder: missing"
    assert capsys.readouterr().err == f"mem-capture: {refused['reason']}\n"


def test_capture_passes_signal_and_transcript_day(mem_world):
    old = (datetime.datetime.now() - datetime.timedelta(days=3)).timestamp()
    os.utime(mem_world.transcript, (old, old))
    day = datetime.date.fromtimestamp(old)
    known = other_session(mem_world, "Always run the linter before the tests.")
    cands = [
        {
            **GOOD,
            "signal": "rework",
            "claim": "Always run the linter before the tests.",
            "same_as": known,
        },
        {**GOOD, "signal": "effective_practice", "claim": "Pin the tool version in the lockfile."},
    ]
    done = go(mem_world, cands)
    assert done.returncode == 0, done.stderr
    assert [x["outcome"] for x in written(mem_world)] == ["sighting", "remembered"]
    by_claim = {
        m.claim: m for m in records.load_memories(records.project_dir(mem_world.project), "project")
    }
    assert by_claim["Always run the linter before the tests."].log == [
        f"{day.isoformat()} session abc failed"
    ]
    assert by_claim["Pin the tool version in the lockfile."].log == [
        f"{day.isoformat()} session abc worked"
    ]


@pytest.mark.parametrize("by_handle", [False, True])
def test_capture_reports_a_new_case_of_a_counted_session(mem_world, by_handle):
    rework = {**GOOD, "signal": "rework"}
    assert go(mem_world, [rework]).returncode == 0
    [first] = written(mem_world)
    assert first["outcome"] == "remembered"
    again = {
        **GOOD,
        "signal": "effective_practice",
        "same_as": first["handle"] if by_handle else None,
    }
    done = go(mem_world, [again], transcript_path=mem_world.transcript)
    assert done.returncode == 0, done.stderr
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [("sighting", None)]
    assert "written 0 new, 1 sightings, 0 skipped" in done.stdout
    [m] = records.load_memories(mem_world.project / ".memory", "project")
    assert len(m.sources) == 1 and [c.outcome for c in records.cases(m)] == ["failed", "worked"]
    go(mem_world, [again], transcript_path=mem_world.transcript)
    assert [(x["outcome"], x["reason"]) for x in written(mem_world)] == [
        ("skipped", "this session already counted")
    ]


def test_capture_records_a_case_on_a_general_lesson(mem_world):
    g = global_lesson()
    os.utime(mem_world.transcript, (0, datetime.datetime(2026, 11, 20, 12).timestamp()))
    done = go(
        mem_world,
        [{**GOOD, "signal": "effective_practice", "same_as": f"g:{g.handle}"}],
        env={"MEM_COUNT_TEMP_PROJECTS": "1"},
    )
    assert done.returncode == 0, done.stderr
    [got] = records.load_memories(records.global_memories_root(os.environ), "global")
    assert records.cases(got)[-1].outcome == "worked"
    assert got.log == ["2026-11-20 session abc worked"] and "session abc" in " ".join(got.sources)


# --- parents: a claim a folder above the project already holds is known, not a finding ---

PARENT_ECHO = "Do not mock the database in this project's tests: a mock hid a broken migration."
PARENT_PARAPHRASE = "Never mock the database in tests, because a mock hid a broken migration."
PARENT_OTHER = "Pin the tool version in the lockfile before a release."


@pytest.fixture
def parented(mem_world):
    """The world's project moved below a parent that holds a `.memory/` (both under HOME)."""
    parent = mem_world.tmp / "home" / "ws"
    mem_world.parent = parent
    mem_world.project = parent / "project"
    mem_world.project.mkdir(parents=True)
    (mem_world.project / ".git").mkdir()
    records.project_dir(parent).mkdir(mode=0o700)
    return mem_world


def parent_remember(w, claim):
    done = mem_run(
        "remember",
        "--kind",
        "lesson",
        "--claim",
        claim,
        env={**os.environ, "MEM_PROJECT": str(w.parent)},
        cwd=w.parent,
    )
    assert done.returncode == 0, done.stderr
    return next(x for x in done.stdout.split() if x.startswith("m:")).strip(".,;:")


def project_files(w):
    return sorted(records.project_dir(w.project).glob("*.md"))


def test_a_verbatim_echo_of_a_parent_claim_is_dropped_and_writes_nothing(parented):
    parent_remember(parented, GOOD["claim"])
    assert run(parented, "--write").returncode == 0
    r = result(parented)
    assert r["candidates"] == [] and r["written"] == []
    assert r["dropped"][0]["reason"] == "echo of a parent record"
    assert project_files(parented) == []


def test_a_paraphrase_that_overlaps_a_parent_claim_is_dropped_and_counts_no_sighting(parented):
    handle = parent_remember(parented, PARENT_PARAPHRASE)
    parent_file = next(records.project_dir(parented.parent).glob("*.md"))
    before = parent_file.read_bytes()
    assert run(parented, "--write").returncode == 0
    r = result(parented)
    assert r["candidates"] == [] and r["written"] == []
    assert r["dropped"][0]["reason"] == "echo of a parent record"
    assert project_files(parented) == [] and parent_file.read_bytes() == before, handle


def test_a_claim_on_another_topic_is_kept_beside_a_parent_claim(parented):
    parent_remember(parented, PARENT_OTHER)
    assert run(parented).returncode == 0
    assert result(parented)["candidates"] == [GOOD]


def test_parent_lines_carry_no_handle_and_come_after_the_others(parented):
    parent_remember(parented, PARENT_OTHER)
    remember(parented, claim="Always run the validator before a commit.")
    lines = recorded_of(parented).splitlines()
    assert lines[-1] == f"(parent)\t{PARENT_OTHER}"
    assert lines[0].startswith("m:") and len(lines) == 2


def test_a_parent_handle_as_same_as_is_refused(parented):
    handle = parent_remember(parented, PARENT_OTHER)
    parented.cands.write_text(json.dumps([{**GOOD, "same_as": handle}]))
    assert run(parented, "--write").returncode == 0
    r = result(parented)
    assert r["candidates"] == [] and r["dropped"][0]["reason"] == "same_as"
    assert project_files(parented) == []


def test_without_parents_or_with_the_opt_out_the_recorded_lines_are_unchanged(parented):
    remember(parented, claim="Always run the validator before a commit.")
    base = recorded_of(parented)
    parent_remember(parented, PARENT_OTHER)
    assert recorded_of(parented) == base + f"(parent)\t{PARENT_OTHER}\n"
    (records.project_dir(parented.project) / "workspace.toml").write_text("parents = false\n")
    assert recorded_of(parented) == base
    (records.project_dir(parented.project) / "workspace.toml").unlink()
    assert recorded_of(parented, env={"MEM_SANDBOX": "1"}) == base
    lone = parented.tmp / "home" / "lone"
    (lone / ".git").mkdir(parents=True)
    parented.project = lone
    assert not recorded_of(parented)


def test_a_retired_parent_record_is_not_listed(parented):
    parent_remember(parented, PARENT_OTHER)
    gone = parent_remember(parented, PARENT_ECHO)
    done = mem_run(
        "forget",
        gone,
        env={**os.environ, "MEM_PROJECT": str(parented.parent)},
        cwd=parented.parent,
    )
    assert done.returncode == 0, done.stderr
    text = recorded_of(parented)
    assert PARENT_OTHER in text and PARENT_ECHO not in text


@pytest.mark.skipif(running_as_root(), reason="root reads any file")
@posix_permissions
def test_an_unreadable_parent_record_is_skipped_silently(parented):
    parent_remember(parented, PARENT_OTHER)
    file = next(records.project_dir(parented.parent).glob("*.md"))
    file.chmod(0)
    try:
        assert run(parented).returncode == 0
        assert not recorded_of(parented)
        assert result(parented)["candidates"] == [GOOD]
    finally:
        file.chmod(0o600)


@pytest.mark.inprocess_only
def test_recorded_txt_lists_at_most_100_parent_lines_and_counts_the_rest(parented, monkeypatch):
    monkeypatch.setattr(capture_prompt, "MAX_PARENT_LINES", 2)
    for claim in (PARENT_OTHER, PARENT_ECHO, PARENT_PARAPHRASE):
        parent_remember(parented, claim)
    parent_lines = [x for x in recorded_of(parented).splitlines() if x.startswith("(parent)")]
    assert len(parent_lines) == 3
    assert parent_lines[-1] == "(parent)\t... 1 more parent claims are known"
    assert capture_prompt.BRIEF.count("more parent claims are known") == 2


def test_the_drop_checks_every_parent_claim_beyond_the_listed_ones(parented, monkeypatch):
    monkeypatch.setattr(capture_prompt, "MAX_PARENT_LINES", 0)
    parent_remember(parented, GOOD["claim"])
    assert run(parented).returncode == 0
    r = result(parented)
    assert r["candidates"] == [] and r["dropped"][0]["reason"] == "echo of a parent record"


def test_a_mem_child_busy_on_the_write_lock_is_retried_then_skipped_with_its_reason(monkeypatch):
    monkeypatch.setattr(write_lock, "BUSY_PAUSE", 0)
    answers = [6, 6, 6]
    runs: list[int] = []

    def fake_run(cmd, **kwargs):
        runs.append(1)
        return subprocess.CompletedProcess(cmd, answers[len(runs) - 1], "", "busy")

    monkeypatch.setattr(mem_child.subprocess, "run", fake_run)
    done = capture_apply._run_mem(["mem", "confirm"], {})
    assert done is not None
    assert len(runs) == 1 + write_lock.BUSY_RETRIES
    outcome, handle, reason = capture_apply._mem_result({"same_as": None}, done)
    assert (outcome, handle) == ("skipped", None)
    assert reason is not None and "write lock" in reason
