"""Differential test of the native `mem fetch-sources` against the Python launcher (Task FS1 of the Rust port plan).

The binary answers the runs that download nothing (a download is covered by `test_fetch_sources_download_cli.py`);
every other run is handed to `mem-py` before anything is written. Native cases run the lone binary (no `mem-py` beside it, so a deferral fails)
and Python on separate copies of the same hub, then compare exit code, stdout, stderr, every file and folder
below the hub and what a fake `pdftotext` was called with. Deferral cases show the lone binary writes nothing and
names the missing launcher; a run that Python would download is never given to Python (no network in a test).
The fake `pdftotext` is a POSIX shell script: the conversions run on Unix only, and Windows hands them over.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from typing import TYPE_CHECKING

import pytest
from parity.fetch_sources_world import (
    A_FOLDER,
    B_FOLDER,
    LAUNCHER,
    LONG_PAGE,
    NO_TOOL,
    PDF,
    POSIX_ONLY,
    SHIFT_JIS_PAGE,
    SHORT_PAGE,
    SOURCES,
    A,
    B,
    fake_log,
    fake_tool,
    hub,
    literature,
    put,
    tree,
)
from parity.usage_parity import assert_same_outcome
from parity.usage_parity import handed_over as lone_handed_over
from parity.write_cli_world import place_launcher

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

C = "literature/computing/2021-kim-c.md"
KNOWLEDGE = "knowledge/computing/attention-replaces-recurrence.md"
C_FOLDER = f"{SOURCES}/2021-kim-c"
NO_LINKS = pytest.mark.skipif(
    sys.platform == "win32", reason="symlinks need a privilege on Windows"
)


def offline(root: Path) -> None:
    """Python would download nothing: both notes name a url that is not http(s), and the fixture's own is replaced."""
    literature(root, A, "ftp://a.example/doc")
    literature(root, B, "ftp://b.example/doc")


def with_folders(*folders: str) -> Callable[[Path], None]:
    """`offline`, then a file in each of the source folders (named as `.sources/<stem>`)."""

    def build(root: Path) -> None:
        offline(root)
        for folder in folders:
            put(root, f"{folder}/source.pdf", PDF)

    return build


def with_files(files: dict[str, bytes | str]) -> Callable[[Path], None]:
    def build(root: Path) -> None:
        offline(root)
        for rel, data in files.items():
            put(root, rel, data)

    return build


def link(root: Path, rel: str, target: str) -> None:
    """A symlink at `rel` to `base/<target>` (made on demand, a folder), the base being the hub's folder."""
    destination = root.parent / target
    destination.mkdir(parents=True, exist_ok=True)
    (destination / "source.html").write_bytes(b"<p>x</p>")
    (root / rel).parent.mkdir(parents=True, exist_ok=True)
    (root / rel).symlink_to(destination, target_is_directory=True)


def symlinked_folder(root: Path) -> None:
    offline(root)
    link(root, A_FOLDER, "elsewhere")


def symlinked_copy_only(root: Path) -> None:
    offline(root)
    (root.parent / "x.pdf").write_bytes(PDF)
    (root / A_FOLDER).mkdir(parents=True)
    (root / A_FOLDER / "source.pdf").symlink_to(root.parent / "x.pdf")


def a_file_as_folder(root: Path) -> None:
    offline(root)
    put(root, A_FOLDER, b"a file where the folder would be")


def three_notes(root: Path) -> None:
    offline(root)
    literature(root, C, "mailto:c@example.org")


def odd_urls(root: Path) -> None:
    offline(root)
    literature(root, B, "[a, b]")
    literature(root, C, "''")
    literature(root, "literature/computing/2022-n.md", "12345")
    literature(root, "literature/computing/2023-o.md", None)
    put(root, "literature/computing/2024-p.md", "no frontmatter at all\n")


def two_with_one_stem(root: Path) -> None:
    offline(root)
    literature(root, "literature/other/2017-vaswani-attention.md", "ftp://c.example/doc")
    put(root, f"{A_FOLDER}/source.pdf", PDF)


def without_marker(root: Path) -> None:
    offline(root)
    (root / "mem-store.yaml").unlink()


# name -> (mutation of a fresh copy of the valid hub, arguments); every one of these runs natively.
NATIVE: dict[str, tuple[Callable[[Path], object], list[str]]] = {
    "abbreviated-flag": (offline, [A, "--text"]),
    "no-notes-to-fetch": (lambda r: None, [KNOWLEDGE]),
    "not-literature-and-unknown-and-empty": (offline, [KNOWLEDGE, "nope.md", "", A]),
    "non-http-urls": (offline, []),
    "non-http-url-one-path": (offline, [B]),
    "duplicate-path": (offline, [A, A]),
    "odd-urls": (odd_urls, []),
    "three-notes": (three_notes, []),
    "cached-folders-skipped": (with_folders(A_FOLDER, B_FOLDER), []),
    "cached-by-a-folder-entry": (
        lambda r: (offline(r), (r / A_FOLDER / "sub").mkdir(parents=True)),
        [],
    ),
    "empty-folder-is-not-cached": (lambda r: (offline(r), (r / A_FOLDER).mkdir(parents=True)), []),
    "force-skips-nothing": (with_folders(A_FOLDER), ["--force"]),
    "force-over-a-non-http-url": (with_folders(A_FOLDER, B_FOLDER), ["--force", "--force"]),
    "a-file-where-the-folder-is": (a_file_as_folder, []),
    "two-notes-share-a-folder-name": (two_with_one_stem, []),
    "flags-after-the-path": (with_folders(A_FOLDER), [A, "--force"]),
    "text-only-nothing-to-do": (offline, ["--text-only"]),
    "text-only-had-a-text": (with_files({f"{A_FOLDER}/notes.TXT": "by hand"}), ["--text-only"]),
    "text-only-a-folder-named-txt": (
        lambda r: (offline(r), (r / A_FOLDER / "d.txt").mkdir(parents=True)),
        ["--text-only"],
    ),
    "text-only-a-bare-dot-txt-is-no-text": (
        with_files({f"{A_FOLDER}/.txt": "x", f"{B_FOLDER}/a.": "x"}),
        ["--text-only"],
    ),
    "text-only-no-source": (
        with_files({f"{A_FOLDER}/page.md": "x", f"{B_FOLDER}/a.PDF": PDF}),
        ["--text-only"],
    ),
    "text-only-empty-folder": (
        lambda r: (offline(r), (r / A_FOLDER).mkdir(parents=True)),
        ["--text-only", "--force"],
    ),
    "text-only-folders-named-like-pages": (
        lambda r: (offline(r), (r / A_FOLDER / "x.html").mkdir(parents=True)),
        ["--text-only"],
    ),
    "text-only-bad-paths": (offline, [KNOWLEDGE, A, "--text-only"]),
    "text-only-one-path": (with_files({f"{B_FOLDER}/n.txt": "t"}), [A, "--text-only"]),
    "text-only-an-absent-folder-is-silent": (offline, [B, "--text-only"]),
    "text-only-the-file-where-the-folder-is": (a_file_as_folder, ["--text-only"]),
    "a-store-without-its-marker": (without_marker, []),
    "text-only-a-short-page": (
        with_files({f"{A_FOLDER}/source.html": SHORT_PAGE}),
        ["--text-only"],
    ),
    "text-only-a-short-htm-and-a-hand-made-text": (
        with_files({f"{B_FOLDER}/x.htm": SHORT_PAGE, f"{A_FOLDER}/n.TXT": "t"}),
        ["--text-only"],
    ),
    "text-only-a-long-page": (
        with_files({f"{A_FOLDER}/source.html": LONG_PAGE}),
        ["--text-only"],
    ),
    "text-only-the-largest-page-wins": (
        with_files({f"{A_FOLDER}/a.html": SHORT_PAGE, f"{A_FOLDER}/b.htm": LONG_PAGE}),
        ["--text-only"],
    ),
    "text-only-two-folders-with-pages": (
        with_files({f"{A_FOLDER}/source.html": LONG_PAGE, f"{B_FOLDER}/source.html": SHORT_PAGE}),
        ["--text-only"],
    ),
}
NATIVE_LINKS: dict[str, tuple[Callable[[Path], object], list[str]]] = {
    "symlinked-folder-fetch": (symlinked_folder, []),
    "symlinked-folder-fetch-forced": (symlinked_folder, [A, "--force"]),
    "symlinked-copy-is-not-cached": (symlinked_copy_only, []),
    "symlinked-folder-text-only": (symlinked_folder, ["--text-only"]),
    "symlinked-copy-text-only": (symlinked_copy_only, ["--text-only"]),
}


def pdfs(*names: str) -> Callable[[Path], None]:
    def build(root: Path) -> None:
        offline(root)
        for name in names:
            put(root, name, PDF + name.encode())

    return build


def two_sizes(root: Path) -> None:
    offline(root)
    put(root, f"{A_FOLDER}/small.pdf", PDF)
    put(root, f"{A_FOLDER}/big.pdf", PDF * 3)
    put(root, f"{A_FOLDER}/zzz.pdf", PDF * 3)
    put(root, f"{A_FOLDER}/notes.md", "ignored")
    (root / A_FOLDER / "dir.pdf").mkdir()


# name -> (fake tool, mutation, arguments): `pdftotext` is on PATH as the fake
CONVERT: dict[str, tuple[str, Callable[[Path], object], list[str]]] = {
    "one-pdf": ("ok", pdfs(f"{A_FOLDER}/source.pdf"), ["--text-only"]),
    "the-largest-pdf-and-the-last-name-on-a-tie": ("names-its-pdf", two_sizes, ["--text-only"]),
    "two-notes": (
        "ok",
        pdfs(f"{A_FOLDER}/a.pdf", f"{B_FOLDER}/b.pdf", f"{B_FOLDER}/c.pdf"),
        ["--text-only"],
    ),
    "one-path": ("ok", pdfs(f"{A_FOLDER}/a.pdf", f"{B_FOLDER}/b.pdf"), [B, "--text-only"]),
    "a-bad-path-and-a-conversion": ("ok", pdfs(f"{A_FOLDER}/a.pdf"), [KNOWLEDGE, A, "--text-only"]),
    "an-empty-text": ("empty-text", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "exit-3-removes-the-partial-text": ("exit-3", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "exit-1": ("exit-1-without-a-file", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "killed-by-a-signal": ("killed", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "exit-0-and-no-text": ("writes-nothing", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "a-program-the-system-cannot-start": (
        "bad-shebang",
        pdfs(f"{A_FOLDER}/a.pdf"),
        ["--text-only"],
    ),
    "the-text-is-a-folder": ("text-is-a-folder", pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"]),
    "a-failure-over-a-folder": (
        "folder-where-it-fails",
        pdfs(f"{A_FOLDER}/a.pdf"),
        ["--text-only"],
    ),
    "a-short-page-then-its-pdf": (
        "ok",
        with_files({f"{A_FOLDER}/source.html": SHORT_PAGE, f"{A_FOLDER}/source.pdf": PDF}),
        ["--text-only"],
    ),
    "a-long-page-beats-its-pdf": (
        "ok",
        with_files({f"{A_FOLDER}/source.html": LONG_PAGE, f"{A_FOLDER}/source.pdf": PDF}),
        ["--text-only"],
    ),
    "a-pdf-folder-then-a-page-folder": (
        "ok",
        with_files({f"{A_FOLDER}/source.pdf": PDF, f"{B_FOLDER}/source.html": LONG_PAGE}),
        ["--text-only"],
    ),
    "a-short-page-and-a-pdf-without-the-tool": (
        NO_TOOL,
        with_files({f"{A_FOLDER}/source.html": SHORT_PAGE, f"{A_FOLDER}/source.pdf": PDF}),
        ["--text-only"],
    ),
    "a-text-already-there": (
        "ok",
        lambda r: (pdfs(f"{A_FOLDER}/a.pdf")(r), put(r, f"{A_FOLDER}/b.TXT", "t")),
        ["--text-only"],
    ),
}

# name -> (mutation, arguments, environment); each one holds something the binary leaves to Python, and
# neither Python nor the binary downloads anything in it.
DEFERRED: dict[str, tuple[Callable[[Path], object], list[str], dict[str, str]]] = {
    "help": (offline, ["--help"], {}),
    "short-help": (offline, ["-h"], {}),
    "unknown-option": (offline, ["--bogus"], {}),
    "equals-form": (offline, [A, "--text-only=1"], {}),
    "dash-led-path": (offline, ["-x", "--text-only"], {}),
    "text-only-a-page-in-a-charset-the-port-does-not-decode": (
        with_files({f"{A_FOLDER}/source.html": SHIFT_JIS_PAGE}),
        ["--text-only"],
        {},
    ),
    "text-only-the-second-folder-has-such-a-page": (
        with_files({f"{A_FOLDER}/n.txt": "t", f"{B_FOLDER}/source.html": SHIFT_JIS_PAGE}),
        ["--text-only"],
        {},
    ),
}


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    lone_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, lone_dir / "mem")
    return {
        "python": [str(LAUNCHER)],
        "rust": [str(bin_dir / "mem")],
        "lone": [str(lone_dir / "mem")],
    }


@dataclass(frozen=True)
class Case:
    """One call: how the hub is built, the arguments, extra environment, the fake tool and a relative `--root`."""

    mutate: Callable[[Path], object]
    args: list[str]
    env: dict[str, str] = field(default_factory=dict)
    tool: str | None = None  # a key of FAKES, `NO_TOOL`, or None to leave PATH alone
    root_arg: str | None = None


def run(command, base: Path, args, env, *, root_arg: str | None = None):
    root = base / "hub"
    done = subprocess.run(
        [*command, "--root", root_arg or str(root), "fetch-sources", *args],
        capture_output=True,
        env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
        | {"MEM_DATA": str(base / "data"), "PYTHONUTF8": "1"}
        | env,
        cwd=base if root_arg else root,
        check=False,
        timeout=120,
    )
    return (
        done.returncode,
        done.stdout.decode("utf-8", "surrogateescape").replace(str(base), "<base>"),
        done.stderr.decode("utf-8", "surrogateescape").replace(str(base), "<base>"),
    )


def same(commands, tmp_path, case: Case):
    """Python and the lone binary on two copies of one hub: the same answer, files and fake-tool calls."""
    seen = {}
    for name in ("python", "lone"):
        base = tmp_path / name
        hub(base, case.mutate)
        extra = case.env | (fake_tool(base, case.tool) if case.tool else {})
        outcome = run(commands[name], base, case.args, extra, root_arg=case.root_arg)
        seen[name] = (outcome, tree(base / "hub"), fake_log(base))
    assert_same_outcome(["fetch-sources", *case.args], seen["lone"][0], seen["python"][0])
    assert seen["lone"][1:] == seen["python"][1:]
    return seen["python"]


# These convert a PDF, which Windows hands over (see the module doc): there they are hand-over checks.
CONVERTS_A_PDF = ("text-only-no-source",)
WINDOWS_HANDS_OVER = (
    {name: NATIVE.pop(name) for name in CONVERTS_A_PDF} if sys.platform == "win32" else {}
)


@pytest.mark.parametrize("name", list(WINDOWS_HANDS_OVER))
def test_a_pdf_conversion_is_handed_over_on_windows(name, commands, tmp_path):
    mutate, args = WINDOWS_HANDS_OVER[name]
    handed_over(commands, tmp_path, Case(mutate, args), python=False)


NATIVE["flag-before-the-path"] = (offline, ["--text-only", A])
NATIVE["double-dash"] = (offline, ["--text-only", "--", A])


@pytest.mark.parametrize("name", list(NATIVE))
def test_native_fetch_sources_prints_what_python_prints(name, commands, tmp_path):
    mutate, args = NATIVE[name]
    same(commands, tmp_path, Case(mutate, args))


@NO_LINKS
@pytest.mark.parametrize("name", list(NATIVE_LINKS))
def test_native_fetch_sources_over_symlinks(name, commands, tmp_path):
    mutate, args = NATIVE_LINKS[name]
    same(commands, tmp_path, Case(mutate, args))


@POSIX_ONLY
@pytest.mark.parametrize("name", list(CONVERT))
def test_native_text_only_converts_a_pdf_as_python_does(name, commands, tmp_path):
    kind, mutate, args = CONVERT[name]
    same(commands, tmp_path, Case(mutate, args, tool=kind))


@POSIX_ONLY
def test_the_tool_is_called_with_pythons_arguments(commands, tmp_path):
    kind, mutate, args = CONVERT["one-pdf"]
    (code, out, _), _, log = same(commands, tmp_path, Case(mutate, args, tool=kind))
    assert code == 0
    assert out.splitlines() == [
        "text literature/computing/2017-vaswani-attention.md (4 words)",
        "text written 1, without text 0, already had text 0",
    ]
    assert log.splitlines() == [
        "-q",
        "-enc",
        "UTF-8",
        f"<base>/hub/{A_FOLDER}/source.pdf",
        f"<base>/hub/{A_FOLDER}/source.txt",
    ]


@POSIX_ONLY
def test_a_relative_store_reaches_the_tool_as_pythons_path_text(commands, tmp_path):
    _, mutate, args = CONVERT["one-pdf"]
    seen = same(commands, tmp_path, Case(mutate, args, tool="ok", root_arg="./hub/"))
    assert seen[2].splitlines()[3:] == [f"hub/{A_FOLDER}/source.pdf", f"hub/{A_FOLDER}/source.txt"]


@POSIX_ONLY
def test_without_pdftotext_a_pdf_has_no_text(commands, tmp_path):
    mutate = pdfs(f"{A_FOLDER}/a.pdf", f"{B_FOLDER}/b.txt")
    (code, out, _), *_ = same(commands, tmp_path, Case(mutate, ["--text-only"], tool=NO_TOOL))
    assert code == 0
    assert (
        "no text literature/computing/2017-vaswani-attention.md: pdftotext is not installed" in out
    )


@pytest.mark.parametrize(
    "env", [{"MEM_SANDBOX": "1"}, {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2020-01-01"}]
)
def test_the_sandbox_and_the_clock_are_the_same_in_both(env, commands, tmp_path):
    same(commands, tmp_path, Case(offline, [], env))


def environment(base: Path, case: Case) -> dict[str, str]:
    return case.env | (fake_tool(base, case.tool) if case.tool else {})


def handed_over(commands, tmp_path, case: Case, *, python: bool):
    """The lone binary writes nothing and names the missing launcher; `python` also checks Python's answer."""
    lone = tmp_path / "lone"
    hub(lone, case.mutate)
    before = tree(lone / "hub")
    code, out, err = run(commands["lone"], lone, case.args, environment(lone, case))
    assert tree(lone / "hub") == before, "the binary wrote before it deferred"
    assert lone_handed_over(["fetch-sources", *case.args], code, err)
    assert code == 0 or not out
    if python:
        beside, reference = tmp_path / "beside", tmp_path / "python"
        for base in (beside, reference):
            hub(base, case.mutate)
        seen = run(commands["rust"], beside, case.args, environment(beside, case))
        said = run(commands["python"], reference, case.args, environment(reference, case))
        assert_same_outcome(["fetch-sources", *case.args], seen, said)
        assert tree(beside / "hub") == tree(reference / "hub")
        assert fake_log(beside) == fake_log(reference)


@pytest.mark.parametrize("name", list(DEFERRED))
def test_a_call_python_judges_is_handed_over_and_writes_nothing(name, commands, tmp_path):
    mutate, args, env = DEFERRED[name]
    handed_over(commands, tmp_path, Case(mutate, args, env), python=True)


def test_a_path_on_each_side_of_a_flag_is_refused(commands, tmp_path):
    case = Case(offline, [A, "--text-only", B])
    lone = tmp_path / "lone"
    hub(lone, case.mutate)
    before = tree(lone / "hub")
    code, out, err = run(commands["lone"], lone, case.args, environment(lone, case))
    assert code == 2 and not out and "mem-py" not in str(err)
    assert tree(lone / "hub") == before


# `urlparse` raises on these and Python ends with a traceback: the binary hands the call over before any effect.
REFUSED_BY_URLPARSE = {
    "unclosed-bracket": (lambda r: literature(r, A, '"ftp://[::1"'), []),
    "no-scheme-netloc-by-path": (lambda r: literature(r, A, '"//[x"'), [A]),
}


@pytest.mark.parametrize("name", list(REFUSED_BY_URLPARSE))
def test_a_url_urlparse_refuses_is_handed_over_and_python_raises_as_before(
    name, commands, tmp_path
):
    mutate, args = REFUSED_BY_URLPARSE[name]
    handed_over(commands, tmp_path, Case(mutate, args), python=False)
    beside, reference = tmp_path / "beside", tmp_path / "python"
    for base in (beside, reference):
        hub(base, mutate)
    seen = run(commands["rust"], beside, args, environment(beside, Case(mutate, args)))
    expected = run(commands["python"], reference, args, environment(reference, Case(mutate, args)))
    # The traceback names the launcher that ran, so only its last line is compared.
    assert (seen[0], seen[1], seen[2].splitlines()[-1]) == (
        expected[0],
        expected[1],
        expected[2].splitlines()[-1],
    )
    assert "Invalid IPv6 URL" in seen[2]
    assert tree(beside / "hub") == tree(reference / "hub")


@POSIX_ONLY
def test_two_conversions_of_one_text_are_handed_over_and_write_nothing(commands, tmp_path):
    case = Case(two_with_one_stem, ["--text-only"], tool="ok")
    handed_over(commands, tmp_path, case, python=True)


@pytest.mark.skipif(sys.platform != "win32", reason="Windows hands a conversion over")
def test_windows_hands_a_conversion_over(commands, tmp_path):
    case = Case(pdfs(f"{A_FOLDER}/a.pdf"), ["--text-only"])
    handed_over(commands, tmp_path, case, python=True)


@pytest.mark.skipif(sys.platform == "win32", reason="argv and environment are text on Windows")
def test_an_argument_that_is_not_text_is_refused_and_such_a_variable_is_ignored(commands, tmp_path):
    cases = (([os.fsdecode(b"\xff.md")], {}), ([], {"MEM_ODD": os.fsdecode(b"\xff")}))
    for index, (extra_args, extra_env) in enumerate(cases):
        outcomes = []
        for name in ("python", "rust", "lone"):
            base = tmp_path / f"{name}-{index}"
            hub(base, offline)
            env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
            env |= {"MEM_DATA": str(base / "data"), "PYTHONUTF8": "1"} | extra_env
            done = subprocess.run(
                [*commands[name], "--root", str(base / "hub"), "fetch-sources", *extra_args],
                capture_output=True,
                env=env,
                check=False,
                timeout=120,
            )
            outcomes.append((
                done.returncode,
                done.stdout.replace(str(base).encode(), b""),
                done.stderr.replace(str(base).encode(), b""),
            ))
        assert outcomes[1] == outcomes[2]
        if extra_env:  # a variable no command needs is ignored
            assert outcomes[2] == outcomes[0]
        else:
            assert outcomes[2][:2] == (2, b"")
            assert b"mem-py" not in outcomes[2][2]


def test_a_missing_store_is_handed_over(commands, tmp_path):
    results = {
        name: subprocess.run(
            [*commands[name], "--root", str(tmp_path / "none"), "fetch-sources"],
            capture_output=True,
            text=True,
            env={k: v for k, v in os.environ.items() if not k.startswith("MEM_")},
            check=False,
            timeout=120,
        )
        for name in ("python", "rust", "lone")
    }
    assert results["rust"].returncode == results["python"].returncode == 2
    assert results["rust"].stderr == results["python"].stderr
    assert results["lone"].returncode == 2
    assert results["lone"].stderr == results["python"].stderr
