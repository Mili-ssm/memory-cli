"""Differential test of the downloads of the native `mem fetch-sources` (Task FS4 of the Rust port plan).

The binary under test is a build with the `loopback-seam` feature of `mem-core` (never a release): with
`MEM_TEST_FETCH_LOOPBACK=1` its address guard accepts loopback, so the pages come from a local HTTP server. Python's
guard refuses loopback, so Python runs in a child process through `PYTHON_DRIVER`: the real `cmd_fetch_sources` with
only the address check relaxed (`web._resolve` called with `allow=True`, on every hop) and `time.sleep` recording
instead of sleeping. Both sides run on separate copies of one hub against one server and must print the same lines
and leave the same files. Where Python's answer cannot be the oracle (a page charset the port does not decode, the
driver's own limits) the expected files and lines are written out. The binary runs lone (no `mem-py` beside it), so a
hand-over fails.

The real binary pauses a second before every request after the first, so only one case downloads twice; the pause
itself is checked by the Rust unit test of the flow (a fake pause that records) and, here, by the driver's record.
"""

from __future__ import annotations

import contextlib
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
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
    A,
    B,
    fake_log,
    fake_tool,
    hub,
    literature,
    put,
    tree,
)
from support.paths import ENGINE

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

pytestmark = pytest.mark.slow

SEAM_TARGET = ENGINE / "rust" / "target" / "seam"
OVER_THE_LIMIT = 50 * 1024 * 1024 + 1
# Python's `cmd_fetch_sources` with the address check relaxed and the pause recorded; arguments: root, flags, paths.
PYTHON_DRIVER = """
import argparse, json, sys, time
from pathlib import Path
from memory_cli.commands import sources
from memory_cli.research import web

root, force, paths = Path(sys.argv[1]), sys.argv[2] == "force", sys.argv[3:]
checked = web._resolve
web._resolve = lambda host, port, allow: checked(host, port, True)
slept = []
time.sleep = slept.append
code = sources.cmd_fetch_sources(
    argparse.Namespace(root=root, paths=paths, force=force, text_only=False)
)
print(json.dumps(slept), file=sys.stderr)
sys.exit(code)
"""


class Page:
    """What the local server answers for one path."""

    def __init__(
        self,
        body: bytes | str = b"",
        content_type: str | None = "text/html",
        status: int = 200,
        location: str | None = None,
    ) -> None:
        self.body = body if isinstance(body, bytes) else body.encode("utf-8")
        self.content_type = content_type
        self.status = status
        self.location = location


class Server:
    def __init__(self, pages: dict[str, Page]) -> None:
        self.pages = pages
        self.hits: list[str] = []
        self.hit_times: list[float] = []  # time.monotonic() of each hit, beside `hits`
        pages_, hits, hit_times = pages, self.hits, self.hit_times

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                hit_times.append(time.monotonic())
                hits.append(self.path)
                page = pages_.get(self.path.split("?")[0], Page(status=404))
                self.send_response(page.status)
                if page.content_type:
                    self.send_header("Content-Type", page.content_type)
                if page.location:
                    self.send_header("Location", page.location)
                self.send_header("Content-Length", str(len(page.body)))
                self.end_headers()
                with contextlib.suppress(
                    OSError
                ):  # the client left early (a response over the limit)
                    self.wfile.write(page.body)

            def log_message(self, format: str, *args: object) -> None:  # ruff: ignore[builtin-argument-shadowing]
                pass

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, path: str) -> str:
        return f"http://127.0.0.1:{self.port}{path}"


@pytest.fixture
def served() -> Iterator[Callable[[dict[str, Page]], Server]]:
    servers: list[Server] = []

    def start(pages: dict[str, Page]) -> Server:
        servers.append(Server(pages))
        return servers[-1]

    yield start
    for server in servers:
        server.httpd.shutdown()
        server.httpd.server_close()


@pytest.fixture(scope="module")
def seam_mem(tmp_path_factory) -> Path:
    """A lone copy of `mem` built with the `loopback-seam` feature into its own target folder."""
    built = subprocess.run(
        [
            "cargo",
            "build",
            "--profile",
            "fast",
            "--locked",
            "-p",
            "mem",
            "--bin",
            "mem",
            "--features",
            "mem-core/loopback-seam",
            "--target-dir",
            str(SEAM_TARGET),
            "--message-format=json-render-diagnostics",
        ],
        cwd=ENGINE / "rust",
        capture_output=True,
        text=True,
        check=False,
    )
    if built.returncode != 0:
        pytest.skip(f"the seam build failed: {built.stderr[-300:]}")
    executable = None
    for line in built.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if (
            message.get("reason") == "compiler-artifact"
            and message.get("executable")
            and message["target"]["name"] == "mem"
        ):
            executable = Path(message["executable"])
    assert executable is not None, "cargo built no `mem`"
    lone = tmp_path_factory.mktemp("seam-bin") / executable.name
    shutil.copy2(executable, lone)
    return lone


def environment(base: Path, extra: dict[str, str]) -> dict[str, str]:
    """The runner's environment with a PATH that holds no `pdftotext` (the runner may have one: Windows hands a
    download over when one is installed), unless `extra` sets its own."""
    return (
        {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
        | {
            "MEM_DATA": str(base / "data"),
            "PYTHONUTF8": "1",
            "PATH": str(base / "no-tools"),
        }
        | extra
    )


def clean(text: str, base: Path) -> str:
    return text.replace(str(base), "<base>")


def run_rust(binary: Path, base: Path, flags: list[str], extra: dict[str, str]):
    done = subprocess.run(
        [str(binary), "--root", str(base / "hub"), "fetch-sources", *flags],
        capture_output=True,
        env=environment(base, extra),
        cwd=base / "hub",
        check=False,
        timeout=180,
    )
    return done.returncode, clean(done.stdout.decode(), base), clean(done.stderr.decode(), base)


def run_python(base: Path, flags: list[str], extra: dict[str, str]):
    force = "force" if "--force" in flags else "no"
    paths = [flag for flag in flags if not flag.startswith("--")]
    done = subprocess.run(
        [sys.executable, "-c", PYTHON_DRIVER, str(base / "hub"), force, *paths],
        capture_output=True,
        env=environment(base, extra),
        cwd=base / "hub",
        check=False,
        timeout=180,
    )
    *rest, slept = done.stderr.decode().splitlines()
    return (
        (done.returncode, clean(done.stdout.decode(), base), "\n".join(rest)),
        json.loads(slept),
    )


def notes(server: Server, **paths: str) -> Callable[[Path], None]:
    """A hub whose notes A, B, C... (in the order given) name the url `path` on the server."""

    def build(root: Path) -> None:
        for rel, path in zip((A, B), paths.values(), strict=False):
            literature(root, rel, server.url(path))

    return build


def both_timed(
    seam_mem: Path,
    tmp_path: Path,
    mutate: Callable[[Path], object],
    flags: list[str] | None = None,
    tool: str | None = None,
):
    """Python (driver) and the seam binary on two copies of a hub: the same answer, files and tool calls, and
    the wall time of the real binary's run, so a test can observe its pause."""
    flags = flags or []
    seen = {}
    seconds = 0.0
    for name in ("python", "rust"):
        base = tmp_path / name
        hub(base, mutate)
        extra = {"MEM_TEST_FETCH_LOOPBACK": "1"} | (fake_tool(base, tool) if tool else {})
        if name == "python":
            outcome, slept = run_python(base, flags, extra)
        else:
            started = time.monotonic()
            outcome, slept = run_rust(seam_mem, base, flags, extra), None
            seconds = time.monotonic() - started
        seen[name] = (outcome, tree(base / "hub"), fake_log(base))
        seen[name + "-slept"] = slept
    assert seen["rust"] == seen["python"]
    return seen["python"], seen["python-slept"], seconds


def both(
    seam_mem: Path,
    tmp_path: Path,
    mutate: Callable[[Path], object],
    flags: list[str] | None = None,
    tool: str | None = None,
):
    """`both_timed` without the wall time."""
    result, slept, _ = both_timed(seam_mem, tmp_path, mutate, flags, tool)
    return result, slept


def files_of(result) -> dict[str, bytes]:
    return {rel: bytes(data or b"") for rel, kind, data in result[1] if kind == "file"}


def lines_of(result) -> list[str]:
    return result[0][1].splitlines()


PAUSE_SECONDS = 1.0


def test_an_html_page_is_saved_and_converted_to_text(seam_mem, tmp_path, served):
    server = served({"/page": Page(LONG_PAGE)})
    result, slept = both(seam_mem, tmp_path, notes(server, a="/page"))
    assert lines_of(result) == [f"fetched {A}", "fetched 1, skipped 0, failed 0"]
    assert result[0][0] == 0
    saved = files_of(result)
    assert saved[f"{A_FOLDER}/source.html"] == LONG_PAGE.encode()
    assert saved[f"{A_FOLDER}/source.txt"].split() == [b"word"] * 250
    assert slept == []


def test_a_short_page_keeps_its_html_and_says_why(seam_mem, tmp_path, served):
    server = served({"/page": Page(SHORT_PAGE)})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/page"))
    assert lines_of(result)[0] == f"fetched {A} (no text: page has under 200 words of text)"
    assert f"{A_FOLDER}/source.txt" not in files_of(result)
    assert f"{A_FOLDER}/source.html" in files_of(result)


@pytest.mark.skipif(sys.platform != "win32", reason="only Windows hands a download over")
def test_windows_hands_a_download_over_when_pdftotext_is_installed(seam_mem, tmp_path, served):
    """The download might be a PDF and Windows hands PDF conversions over: nothing is requested or written."""
    server = served({"/page": Page(LONG_PAGE)})
    base = tmp_path / "lone"
    hub(base, notes(server, a="/page"))
    tools = base / "tools"
    tools.mkdir(parents=True)
    (tools / "pdftotext.exe").write_bytes(b"")
    before = tree(base / "hub")
    code, out, err = run_rust(
        seam_mem, base, [], {"MEM_TEST_FETCH_LOOPBACK": "1", "PATH": str(tools)}
    )
    assert code != 0
    assert not out
    assert "mem-py" in err
    assert tree(base / "hub") == before
    assert server.hits == []


@POSIX_ONLY
def test_a_pdf_is_converted_by_pdftotext_when_it_is_installed(seam_mem, tmp_path, served):
    server = served({"/paper": Page(PDF, "application/pdf")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/paper"), tool="ok")
    assert lines_of(result)[0] == f"fetched {A}"
    saved = files_of(result)
    assert saved[f"{A_FOLDER}/source.pdf"] == PDF
    assert saved[f"{A_FOLDER}/source.txt"] == b"alpha beta gamma delta\n"
    assert result[2].splitlines()[:3] == ["-q", "-enc", "UTF-8"]


@POSIX_ONLY
def test_a_pdf_without_the_tool_has_no_text_and_no_complaint(seam_mem, tmp_path, served):
    server = served({"/paper": Page(PDF, "application/pdf")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/paper"), tool=NO_TOOL)
    assert lines_of(result)[0] == f"fetched {A}"
    assert set(files_of(result)) >= {f"{A_FOLDER}/source.pdf"}
    assert f"{A_FOLDER}/source.txt" not in files_of(result)


@POSIX_ONLY
def test_a_failing_pdftotext_leaves_the_fetch_a_success(seam_mem, tmp_path, served):
    server = served({"/paper": Page(PDF, "application/pdf")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/paper"), tool="exit-3")
    assert lines_of(result)[0] == f"fetched {A}"
    assert result[0][0] == 0


def test_a_plain_text_page_is_the_source_text(seam_mem, tmp_path, served):
    server = served({"/page": Page("just text\n", "text/plain; charset=utf-8")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/page"))
    assert files_of(result)[f"{A_FOLDER}/source.txt"] == b"just text\n"
    assert f"{A_FOLDER}/source.html" not in files_of(result)


# (url path, Content-Type, the copy's name)
SUFFIX_ROWS = [
    ("/paper.PDF", "application/octet-stream", "source.pdf"),
    ("/notes.txt?download=1", None, "source.txt"),
    ("/page.htm", "application/octet-stream", "source.html"),
    ("/no-suffix", "application/octet-stream", "source.html"),
    ("/dir.pdf/", "application/octet-stream", "source.pdf"),
    ("/paper.pdf;v=1", "application/octet-stream", "source.pdf"),
]


@pytest.mark.parametrize("row", SUFFIX_ROWS)
def test_the_extension_comes_from_the_content_type_then_the_url_suffix(
    row, seam_mem, tmp_path, served
):
    path, content_type, name = row
    server = served({path.split("?")[0]: Page("some words here", content_type)})
    result, _ = both(seam_mem, tmp_path, notes(server, a=path), tool=NO_TOOL)
    assert f"{A_FOLDER}/{name}" in files_of(result)


def test_a_cached_folder_is_skipped_without_a_request(seam_mem, tmp_path, served):
    server = served({"/page": Page(LONG_PAGE)})

    def cached(root: Path) -> None:
        notes(server, a="/page")(root)
        put(root, f"{A_FOLDER}/old.md", "kept")

    result, _ = both(seam_mem, tmp_path, cached)
    assert lines_of(result) == [f"skipped {A} (already cached)", "fetched 0, skipped 1, failed 0"]
    assert server.hits == []


def test_force_replaces_the_copies_of_another_type_and_a_stale_text(seam_mem, tmp_path, served):
    server = served({"/page": Page(LONG_PAGE)})

    def stale(root: Path) -> None:
        notes(server, a="/page")(root)
        put(root, f"{A_FOLDER}/source.pdf", PDF)
        put(root, f"{A_FOLDER}/source.txt", "stale")
        put(root, f"{A_FOLDER}/other.md", "kept")

    result, _ = both(seam_mem, tmp_path, stale, ["--force"])
    saved = files_of(result)
    assert f"{A_FOLDER}/source.pdf" not in saved
    assert saved[f"{A_FOLDER}/other.md"] == b"kept"
    assert saved[f"{A_FOLDER}/source.txt"].split() == [b"word"] * 250


def test_a_hand_made_text_blocks_a_text_page(seam_mem, tmp_path, served):
    server = served({"/page": Page("words", "text/plain")})

    def held(root: Path) -> None:
        notes(server, a="/page")(root)
        put(root, f"{A_FOLDER}/mine.TXT", "by hand")

    result, _ = both(seam_mem, tmp_path, held, ["--force"])
    assert lines_of(result) == [
        f"failed {A}: the folder already holds a .txt",
        "fetched 0, skipped 0, failed 1",
    ]
    assert result[0][0] == 1


def test_a_redirect_is_followed(seam_mem, tmp_path, served):
    server = served({"/r": Page(status=302, location="/final"), "/final": Page(LONG_PAGE)})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/r"))
    assert lines_of(result)[0] == f"fetched {A}"
    assert server.hits.count("/final") == 2


@pytest.mark.parametrize(
    ("page", "line"),
    [
        (Page(status=404), "HTTP 404"),
        (Page(status=500), "HTTP 500"),
        (Page(status=302), "redirect without a location (302)"),
        (Page(status=302, location="/loop"), "too many redirects"),
        (Page(status=302, location="ftp://example.org/x"), "only http and https URLs are fetched"),
    ],
)
def test_a_failed_download_is_the_notes_failed_line(page, line, seam_mem, tmp_path, served):
    server = served({"/page": page, "/loop": Page(status=302, location="/loop")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/page"))
    assert lines_of(result) == [f"failed {A}: {line}", "fetched 0, skipped 0, failed 1"]
    assert result[0][0] == 1
    assert not any(rel.startswith(A_FOLDER) for rel in files_of(result))


def test_a_source_over_the_limit_is_refused(seam_mem, tmp_path, served):
    server = served({"/big": Page(b"x" * OVER_THE_LIMIT, "application/pdf")})
    result, _ = both(seam_mem, tmp_path, notes(server, a="/big"))
    assert lines_of(result)[0] == f"failed {A}: response larger than 50 MB"


def test_loopback_is_refused_without_the_seam_variable(seam_mem, tmp_path, served):
    """The guard is Python's own outside the test seam: the same refusal, in both."""
    server = served({"/page": Page(LONG_PAGE)})
    seen = {}
    for name in ("python", "rust"):
        base = tmp_path / name
        hub(base, notes(server, a="/page"))
        if name == "python":
            command = [str(LAUNCHER), "--root", str(base / "hub"), "fetch-sources"]
        else:
            command = [str(seam_mem), "--root", str(base / "hub"), "fetch-sources"]
        done = subprocess.run(
            command, capture_output=True, env=environment(base, {}), check=False, timeout=120
        )
        seen[name] = (done.returncode, clean(done.stdout.decode(), base), tree(base / "hub"))
    assert seen["rust"] == seen["python"]
    assert (
        seen["rust"][1].splitlines()[0] == f"failed {A}: 127.0.0.1 resolves to a non-public address"
    )
    assert server.hits == []


def test_the_sandbox_refuses_before_any_request(seam_mem, tmp_path, served):
    server = served({"/page": Page(LONG_PAGE)})
    seen = {}
    for name in ("python", "rust"):
        base = tmp_path / name
        hub(base, notes(server, a="/page"))
        command = [str(LAUNCHER if name == "python" else seam_mem)]
        done = subprocess.run(
            [*command, "--root", str(base / "hub"), "fetch-sources"],
            capture_output=True,
            env=environment(base, {"MEM_SANDBOX": "1", "MEM_TEST_FETCH_LOOPBACK": "1"}),
            check=False,
            timeout=120,
        )
        seen[name] = (done.returncode, done.stdout, clean(done.stderr.decode(), base))
    assert seen["rust"] == seen["python"]
    assert seen["rust"][0] != 0
    assert server.hits == []


def test_notes_are_fetched_in_order_with_the_pause_between_requests(seam_mem, tmp_path, served):
    server = served({"/a": Page(LONG_PAGE), "/b": Page(status=404)})

    def three(root: Path) -> None:
        notes(server, a="/a", b="/b")(root)
        literature(root, "literature/computing/2021-kim-c.md", "ftp://c.example/doc")

    result, slept, seconds = both_timed(seam_mem, tmp_path, three)
    assert lines_of(result) == [
        f"fetched {A}",
        f"failed {B}: HTTP 404",
        "failed literature/computing/2021-kim-c.md: url must start with http:// or https://",
        "fetched 1, skipped 0, failed 2",
    ]
    assert slept == [1.0]  # asked for once, before the second request, never before the third note
    assert server.hits == ["/a", "/b", "/a", "/b"]
    assert B_FOLDER not in {rel for rel, kind, _ in result[1] if kind == "folder"}
    assert seconds >= PAUSE_SECONDS  # the real binary sleeps once, between the two requests


def test_a_cached_skip_between_two_downloads_still_gives_one_pause(seam_mem, tmp_path, served):
    server = served({"/a": Page(LONG_PAGE), "/c": Page(LONG_PAGE)})

    def middle_cached(root: Path) -> None:
        notes(server, a="/a")(root)
        literature(root, B, server.url("/b"))
        put(root, f"{B_FOLDER}/old.md", "kept")
        literature(root, "literature/computing/2021-kim-c.md", server.url("/c"))

    result, slept, _ = both_timed(seam_mem, tmp_path, middle_cached)
    assert lines_of(result)[1] == f"skipped {B} (already cached)"
    assert slept == [1.0]
    assert server.hits == ["/a", "/c", "/a", "/c"]
    # The gap between the binary's two requests, not its wall time: process start on a loaded Windows runner
    # took over a second (2026-12-16), which hid the difference between one pause and two.
    gap = server.hit_times[3] - server.hit_times[2]
    assert PAUSE_SECONDS <= gap < 2 * PAUSE_SECONDS  # one pause, not two


def test_a_page_in_a_charset_the_port_does_not_decode_keeps_its_html_and_says_so(
    seam_mem, tmp_path, served
):
    """Python converts it, so only the expected files and lines are the oracle."""
    server = served({"/page": Page(SHIFT_JIS_PAGE, "text/html")})
    base = tmp_path / "rust"
    hub(base, notes(server, a="/page"))
    code, out, _ = run_rust(seam_mem, base, [], {"MEM_TEST_FETCH_LOOPBACK": "1"})
    assert code == 0
    assert out.splitlines() == [
        (
            f"fetched {A} (no text: the page charset shift_jis is not supported here; "
            f"run mem fetch-sources --text-only {A} to convert it)"
        ),
        "fetched 1, skipped 0, failed 0",
    ]
    saved = {rel for rel, kind, _ in tree(base / "hub") if rel.startswith(A_FOLDER)}
    assert saved == {A_FOLDER, f"{A_FOLDER}/source.html"}


def test_a_download_is_never_handed_over_after_it_started(seam_mem, tmp_path, served):
    """An odd url in a later note hands the whole run over before the first request."""
    server = served({"/a": Page(LONG_PAGE)})

    def odd(root: Path) -> None:
        notes(server, a="/a")(root)
        literature(root, B, '"ftp://[::1"')

    base = tmp_path / "rust"
    hub(base, odd)
    before = tree(base / "hub")
    code, out, err = run_rust(seam_mem, base, [], {"MEM_TEST_FETCH_LOOPBACK": "1"})
    assert code != 0
    assert not out
    assert "mem-py" in err
    assert tree(base / "hub") == before
    assert server.hits == []
