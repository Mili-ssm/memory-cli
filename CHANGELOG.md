# Changelog

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Changed

- Rust port, step 1: the wheel ships a native `mem` binary, built with Rust 1.99 when you build from source. It runs every command through the Python engine of the same installation, so behavior is unchanged. The Python entry point is also installed as `mem-py`. The wheel is now platform-specific (one per OS and architecture).
- Rust port: `mem-settle` is now a native binary (a console script before) that runs the Python `mem-settle` of the same installation; behavior is unchanged. `python -m memory_cli --bin mem-settle` hands over to the binary beside its interpreter, and `MEM_IMPL=python` runs the Python entry directly. An editable install has no binary and keeps running Python.
- Rust port: on Windows the binary now finds the installation of a venv (the `mem-py` launcher sits in the venv's `Scripts` folder, next to `pyvenv.cfg`) and answers natively the hooks `session-start-sync`, `session-end`, `pre-compact` and `session-index` and the `mem-settle` plan, which Python ran there before. It still hands over when it cannot learn the installation exactly: a non-venv Python, a venv with `include-system-site-packages = true`, or a launcher copied out of its venv (as a `uv tool install` does into its bin folder). `init` still runs in Python on Windows.

### Added

- Rust port, shared guards G0 and G1: the binary now answers a clock pin that is not a day (`MEM_TEST_CLOCK=1` with a bad `MEM_TODAY`, exit 2) and a `MEM_REQUIRE_PROTOCOL` that `int()` does not read as a served revision (exit 78) itself, before any command and with Python's exact stderr line and order (the pin first). A valid pin and a served revision no longer hand any command to `mem-py` (commands that handed over on any set `MEM_REQUIRE_PROTOCOL`, and `mem-settle` on any pin, now run natively). Spellings only Python judges exactly (`MEM_TODAY=20261207` or an ISO week, digits of other scripts or over 4000 digits in the protocol, a value that is not UTF-8) still go to Python. A sandboxed session still goes to Python.
- Rust port, shared guard G2a: a sandboxed session (`MEM_SANDBOX=1`) is now answered by the binary, with Python's refusals (`import`, `fetch-sources`, `--url`, `--all-projects`, `--project`, a `--*-file` outside the working folder), for `check`, `index`, `find`, `topics`, `review`, `protocol`, `diagnostics`, `terms`, `init`, `history commit`, `compact-log`, `rename`, `new`, `synthesis new`, `synthesis add`, `synthesis append`, `synthesis attach`, `synthesis integrate`, `synthesis split` and `projects link`/`unlink`. Commands that read memory folders (`show`, `stats`, `search`, `confirm`, `curate`, `memories`, `rules`, `remember`, `mark`, `move`, `settle`, `pairs`, `triage`, `memory-edit`, `project-synthesis`, `lifetimes`, `hook`, `session-index`) still handed a sandboxed session to `mem-py` at that step (G2b changed that for the read commands, see below). Output, exit codes and files are unchanged.
- Rust port, shared guard G2b (read scope): `mem memories`, `rules`, `show`, `stats`, `search` and `lifetimes` are now answered by the binary in a sandboxed session (`MEM_SANDBOX=1`; `stats` where the binary finds the installation, so on Windows only once it does), reading only the project's own `.memory/`: no linked store folder, no parents, no children, as Python does (`memories --project` refuses with Python's line). The location resolution takes the sandbox as a parameter. So are the handle commands that write: `confirm`, `observe`, `refute`, `forget`, `restore`, `move` (a sandboxed `move` refuses with Python's "no parent" lines), `distinct`, `supersede`, `merge`, `triage` and `memory edit`, which also leave the project registry untouched as Python does. `curate`, `remember`, `settle`, `project-synthesis`, `hook` and `session-index` still hand a sandboxed session to `mem-py`. Output, exit codes and files are unchanged.
- Rust port, step 12rn: `mem rename NOTE NEW_STEM` runs natively in the binary, with Python's output, refusals, rewritten links, moved `.sources` folder, index and curation-log group. The binary hands the call to `mem-py` before any write for: help, options and dash-led words, a sandboxed session, a bad clock pin or `MEM_REQUIRE_PROTOCOL`, any symlink among the notes, sources, new names or log, a new name with a `/`, a literature note whose first author is not ASCII, an index or topics file Python words itself, and a `distinct_from` list Python cannot sort.
- Rust port, step 12rv: `mem review [--today DATE]` runs natively in the binary, with Python's output and exit code. It only reads. The binary hands the call to `mem-py` before it prints anything for: `--help`, any option shape but `--today DATE` or `--today=DATE`, a date that is not a real `YYYY-MM-DD`, a sandboxed session, a bad clock pin, `MEM_REQUIRE_PROTOCOL`, a missing store, a topics file Python words itself, a `topics.yaml` or `docs/requirements.md` whose `stat` fails, an argument or environment that is not UTF-8, and a note path with bytes that are not UTF-8.
- Rust port, step 12st: `mem stats` and `mem stats --orphans [PATH...]` run natively in the binary, with Python's output and exit code. The binary hands the call to `mem-py` before it prints anything for: Windows, `--help`, `PATH` without `--orphans`, abbreviations, `=` forms and any other option shape, a refused `MEM_REQUIRE_PROTOCOL`, a bad clock pin, a store that is not a folder or whose path pathlib would write differently, a synthesis or topics file Python words an error for, and an installation whose `mem.py` the binary cannot find.
- Rust port, step 12tp: `mem topics [ID]` runs natively in the binary, with Python's tree, counts, warnings and errors; it only reads. The binary hands the call to `mem-py` before it prints anything for: a sandboxed session, a bad clock pin, a `MEM_REQUIRE_PROTOCOL`, an environment or argument that is not UTF-8, a store that does not exist, a topics file or note whose YAML error Python words, an `ID` with a character outside ASCII that is not a topic, and every option shape but `-h` (its help is the binary's own text).
- Rust port, step 12lt: `mem lifetimes` runs natively in the binary, with Python's table, problems, stderr and exit code. It only reads. The binary hands the call to `mem-py` before it prints anything for: a sandboxed session, a bad clock pin, a refused `MEM_REQUIRE_PROTOCOL`, an environment or working folder that is not text, a project or settings file Python resolves by writing or words with an exception only it can name (invalid YAML, a key that is not text, a settings file with CR line ends, an unreadable file other than not-UTF-8), and every option shape but the exact `-h`/`--help` and `--root`.
- Rust port, step 12dg: `mem protocol` and `mem diagnostics [--host claude|codex]` run natively in the binary, with Python's JSON, stderr and exit code. They only read. The binary hands the call to `mem-py` before it prints anything for: Windows, a sandboxed session, a bad clock pin, a refused `MEM_REQUIRE_PROTOCOL`, a `~user` store path, a path or file `stat` Python raises on, JSON only Python reads, a hook-log time that is not `YYYY-MM-DDTHH:MM:SS` with `Z`, an offset or none, Codex extensions installed under `~/.vscode*`, a missing `HOME`, and every option shape but the exact `--host claude|codex` and `-h`. The version `mem protocol` prints is the binary's own (CI keeps it equal to `pyproject.toml`).
- Rust port, step 12cl: `mem compact-log` and `mem compact-log --hook` run natively in the binary, with Python's output and hook log line (the check is the one `mem hook post-compact` runs). Without `--hook` it reads nothing and prints nothing. The binary decides before it reads standard input: Windows, a current folder that was deleted, a sandboxed session, a refused `MEM_REQUIRE_PROTOCOL`, a terminal on standard input, a store path with `~user` and every option shape but `--hook` and `-h` run through Python; input that is not UTF-8 as Python reads it, JSON only Python reads or a character class only Python knows is read, then handed to `mem-py compact-log --hook` as a child with those bytes.
- Rust port, step 12l: `mem project-synthesis add NAME HEADING --paths A,B --body-file PATH|-` runs natively in the binary, with Python's output, file and git freshness warning. `list`, `confirm`, a symlink on the path of the file, a secret, a path or text Python refuses, a file that does not load and every other option shape run through Python.
- Rust port, step 12j: `mem synthesis split --status` and `--candidate PART TOPIC` run natively in the binary, with Python's output; they write nothing. A store with split receipts to check, a held lock, a link on a path they read and every refusal of Python's run through Python, as do `--preview`, `--apply`, `--undo`, `--recover` and `--group`.
- Rust port, step 11c: `mem hook subagent-start` (the fixed memory text the plugin gives every subagent but its own) runs natively in the binary on Linux and macOS, byte-identical to Python; it reads and writes nothing else. The binary decides before it reads standard input: the Codex host, a bad `--host`, Windows and a current folder that was deleted run through Python; an input with 200 or more opening brackets (which Python's JSON reader may refuse as too deep) is read, then handed to `mem-py hook subagent-start` as a child with those bytes.
- Rust port, step 10f: `mem search --scope memories` runs natively when no store folder exists (none set, missing, or a file), as the Python engine allows.
- Rust port, step 11b: `mem hook session-index` (the plugin's session start: status line, rules and notices, the detached `mem-capture sweep` when `auto_capture` is on, the hook log) runs natively in the binary on Linux and macOS, with Python's output and files. The text is native when the engine's reads answer it; otherwise the binary runs `mem-py session-index --hook` itself and waits for it as long as is left of the 4 s limit (then it prints the fixed rules, as before). The binary decides before it reads standard input: the Codex host, a bad `--host`, Windows, an auto-capture sweep whose interpreter or `memory_cli` folder it cannot learn from the `mem-py` launcher (an editable install), a default store folder spelled in a way Python prints differently and a current folder that was deleted run through Python.
- Rust port, step 7b: `mem hook session-env` (the plugin's session start that hands the options to the session's shell commands) runs natively in the binary, byte-identical to Python: the exports in `CLAUDE_ENV_FILE`, the `store` and `memories` config files and their `.hook` records, the runner, the `claude` binary, the research depth and the rules layout. It never reads standard input. The binary decides before it writes anything: the option `auto_settle` on (`settle log`), a default store that does not exist yet (`mem init`), a default store folder spelled in a way Python would print differently, a current folder that was deleted, and (on Windows) the default store path run through Python.
- Rust port, step 9: `mem remember` in a project (with `--context`, `--topic`, `--reach`, `--weight`, `--body-file PATH`, `--force`, `--owner-approved`) runs natively in the binary with Python's output and the same writes: the new memory file (named after the claim, `-2`, `-3` ... when taken), the `.memory/` line in `.git/info/exclude`, the project registry, the usage line, the same-claim refusal and the related memories on stderr; 3.8 ms against 124 ms (p50 of 15, `perf` profile, Linux). Calls with `--global`, `--source`, `--origin`, `--outcome`, `--seen-on`, `--short`, `--until`, `--valid-until`, `--for`, `--body-file` on standard input or any file that is not a regular one, a text the secret scan may refuse, a claim or memory with characters outside the scripts whose Unicode tables were compared one by one, a non-empty `link-remotes` file (every call in that setup), one live memory in the folder with such characters (every project write in that folder), a linked project or parse errors still run through Python.
- Rust port, step 8: `mem confirm` and `mem observe` with a handle (and `--global`) run natively in the binary, with Python's output and the same writes: the record rewritten under the write lock (`observed`, `last_observed` and a renewed `valid_until`, in the key order Python writes), the line in `.curation-log`, the usage line and the project registry (`projects.json` is created or refreshed byte for byte), 7 ms against 140 ms (p50 of 15, `perf` profile, Linux). A concurrent Python `confirm` loses no increment: the binary takes the same lock file. The binary decides before it writes anything: `--until`, `--for`, `--source`, `--note`, `--outcome`, `--seen-on`, `--by-owner`, a parse error, a handle that is not in the chosen scope (parents and children are read by Python), an unreadable record, settings with problems, a registry it cannot write back and sandboxed or protocol-pinned sessions run through Python.
- Rust port, step 7: two hook events run natively in the binary, byte-identical to Python: `mem hook offload-policy` (the plugin's offload table at session start) and `mem hook session-index status` (the status line of a resumed session), 1.1 ms against 33.5 ms (p50 of 15, `perf` profile, Linux). The binary chooses before reading standard input: the other hook events, an unknown event, a bad `--host` and a `MEM_REQUIRE_PROTOCOL` value Python would refuse run through Python. The plugin's `MEM_REQUIRE_PROTOCOL=2` no longer sends these two events to Python.
- Rust port, step 6: the direct command `mem session-index` (without `--hook`) runs natively in the binary: counts, rules, notices, due lines and the project's newest memories, cut to 1,500 characters, byte-identical to Python; about 3 times faster on a store of 1,150 notes (91 ms against 307 ms, p50 of 15, native on a same-day second run). The plugin's session start hook (`mem hook session-index`) still runs through Python until a later step, so plugin users see no change yet. The native command never writes: the first start of a day (the due-note count cache), a new project or an older `seen` date in the project registry, `--hook`, `MEM_HOST=codex` without a `mem` command on PATH (the Codex text itself is native), sandboxed sessions, parse errors and abbreviated options still run through Python. `mem session-index --help` now uses the Rust parser's help layout.
- Rust port, step 5: `mem search` runs natively in the binary for notes and memories (BM25 ranking, cut-off, `--also`, paging, `--scope`, every `--detail`, `--all-notes`, `--all-memories`, `--children`, `--links`, note filters, `[options] -- QUERY`), including projects linked into the store; about 3 times faster on a store of 1,150 notes (104 ms against 342 ms). `--project`, `--all-projects`, `--deep`, parse errors, a query with no searchable words, unreadable records and resolutions where Python would write or print a notice still run through Python.
- Rust port, step 4: `mem index` runs natively in the binary and writes byte-identical READMEs; a store without `mem-store.yaml`, a refused `topics.yaml`, parse errors and sandboxed sessions still run through Python. `mem index --help` now uses the Rust parser's help layout.
- Rust port, step 3: `mem find` runs natively in the binary (all filters, `--topic`, `--handles`, every `--detail`, paging); calls it does not print by itself (parse errors, a missing store, a note with a YAML syntax error other than a duplicate key, an odd `topics.yaml`) still run through Python. `mem find --help` now uses the Rust parser's help layout.
- Rust port, step 2: `mem show` of notes (paths, handles and prefixes, with `--section`, `--outline` and `--ranges`) runs natively in the binary, about 60 times faster to start (2 ms against 120 ms). Calls it does not print by itself (memory, synthesis and project handles, `--project`, a missing store) still run through Python. `mem show --help` now uses the Rust parser's help layout and its usage errors read `error: ...` with a `Usage:` line.
- `MEM_IMPL=python` makes the `mem` binary run the Python engine for every command. Nothing is ported yet, so it changes nothing today; it will force the fallback once commands are ported.
- `MEM_TEST_NOW=<epoch seconds>` with `MEM_TEST_CLOCK=1` also sets the `t` of the curation log and usage log lines, in Python and in the binary; for tests only, nothing changes without both. The binary has the write core (record update, frontmatter join, curation log, write lock) behind hidden test entries; no command uses it yet.
- `MEM_TODAY=YYYY-MM-DD` with `MEM_TEST_CLOCK=1` sets the day the engine reads as today; for tests only, nothing changes without both.

### Fixed

- Rust port: a file name or path that is not valid UTF-8 is now written to the curate state files, the settle state and the jobs state as one `\udcXX` escape, as Python writes it, instead of two surrogates that Python read back as a different text.

## [0.9.1] - 2026-12-05

### Security

- Background runs on Windows (synthesize, backfill, integrate, settle, auto, capture windows) start their Claude Code and `mem` children with `NoDefaultCurrentDirectoryInExePath=1`, so an npm `claude.cmd` launcher can no longer run a `node.cmd` left in the session's work folder.
- Lock files and the private copies a Codex run makes refuse to open through a symbolic link.

### Fixed

- A headless session that reaches its timeout, or a run interrupted with Ctrl+C, now stops with all its processes; before, a `claude.cmd`-launched session on Windows kept running and held the job past its timeout.
- The engine's `mem` children (capture apply, corroborate, background passes) share one runner: each retries a busy store the same way, honors a timeout and reports a child that could not start instead of crashing; output that is not valid UTF-8 no longer fails the call.
- `mem search` and `mem show` give the parent projects 250 ms again (1 s since 0.9.0): measured loading 2,000 records takes about 80 ms, so 0.9.0's 1 s only slowed a session start when a parent was too large.
- The session start text counts its 4 s limit from the start of the hook, including the wait for standard input, as the plugin's bash hook did.
- The hook log's `error` field holds only the exception type; it could carry a path before.

### Changed

- Commands other than `mem hook` no longer load the hook modules at start-up.

## [0.9.0] - 2026-12-05

### Security

- Programs are resolved from absolute `PATH` entries only; a project folder can no longer provide `git`, `claude` or `codex` (`.exe`, `.cmd`, `.bat`) on Windows. Hook input that names a UNC or device path (`\\server\share`, `\\?\`) as the project folder or transcript is ignored. Only `claude` and `codex` may be a `.cmd` or `.bat` launcher (an install whose only `git` is a `.cmd` loses store history: install Git for Windows); relative or root-relative `PATH` entries and the `/\srv`, `//srv` and `\??\` forms of a UNC path are ignored too, and children on Windows run with `NoDefaultCurrentDirectoryInExePath=1`. A Windows open that truncates a file can no longer be redirected through a link swapped in meanwhile.

### Fixed

- `mem search` and `mem show` give the parent projects 1 s in all to load, up from 250 ms, so a slow machine (seen on Windows) no longer drops a parent's memories; a parent over the limit is still skipped whole with one line on stderr.
- A hook input over 64 KiB (a long transcript, a large session-end payload) reached the background capture cut at 64 KiB when the hook exited first; the input now goes to the background process through a temporary file that is removed when the process closes it.

### Added

- Native Windows support: `mem` and the background commands (`mem-auto`, `mem-settle`, ...) run on Windows with `uv tool install memory-cli`, with the same behavior as on Linux and macOS. Without `MEM_*` or `XDG_*` variables, config, state and the default store live under `%LOCALAPPDATA%\agent-memory`. The suite runs on Windows in CI.
- Background runs that start Claude Code on Windows: a `claude.cmd` launcher (the npm install) gets the prompt on standard input and refuses arguments that contain `cmd.exe` metacharacters; the native `claude.exe` has no such limit.
- `mem hook <event> [--host claude|codex]`: the entry the plugin hooks will run so they work on native Windows. It reads the host's JSON from standard input for at most 2 s (an open pipe never hangs a session), always exits 0, and starts without loading the other commands. `mem protocol` now prints `"protocols": [1, 2]` and a `hook_events` list of the events handled, so a plugin keeps its own hook for any event not listed. `MEM_REQUIRE_PROTOCOL=2` is accepted.
- `mem hook` now handles every plugin hook event (`offload-policy`, `subagent-start`, `post-compact`, `session-index [status]`, `session-start-sync`, `pre-compact`, `session-env`, `session-end`) with the same output and side effects as the plugin's bash hooks, Codex included; each accepts input that is not JSON, keeps within the host's time limits (4 s for the session start text, Claude Code's 1.5 s for SessionEnd) and starts background work (capture, store commit, auto and settle runs) detached, so the session never waits for it.

### Changed

- Store git calls force `core.autocrlf=false` and `core.eol=lf`, text read from a child process is decoded as UTF-8, and paths on different Windows drives print as absolute paths, so the engine behaves the same on every system. Linux and macOS are unchanged.

## [0.8.0] - 2026-12-04

### Added

- `mem search --all-notes` lists the notes the cut-off hides (see Changed). `--also` applies the cut-off to each query.
- `mem memories --limit N` and `--offset N` page any list (`--limit 0` prints everything); `--full` prints the previous long form, a heading and the whole text of each memory.
- Exit code 6: another `mem` command was writing memories for more than 2 s and nothing was written. Run the command again. The engine's background passes retry such a child twice and log a final 6 as a failure of the pass.
- `mem search --scope memories --limit N` raises the cap of memories shown per scope from 3 to N.
- `mem diagnostics` adds a `hint` field when the host is unknown (outside a plugin hook): host, trust and manifest are known only inside a hook. No key changed.
- The session start text says `History: the last automatic commit failed (...)` until a commit succeeds. The reason is capped and carries no path or `user@host`. When the session start text itself fails, the hook log record carries an `error` field.
- `mem-capture auto` and `sweep` started with unusable hook input (malformed JSON, missing `transcript_path` or `cwd`) leave one `skipped` line in `capture/log.jsonl`.

### Changed

- `mem search` hides notes scoring under half the top note's score, so unrelated notes no longer follow the relevant ones. Run it with `--all-notes` to see them. The footer `-- 1-10 of N` counts only the notes above the cut-off.
- A line on stderr says how many notes the cut-off hid. It names a note that alone holds a query term only when that note is among the hidden ones. Another line names query terms no note holds, when some term is held.
- The cut-off covers what `mem search` prints (`--deep` and `--also` included). `--links` never lists a note the cut hides. `mem-research`, `related` and `search-eval` keep the uncut list.
- `mem search` shows at most 3 memories per scope, as before, and now says when more match: `-- 2 more memories match in global; show them with: mem search ...`. The line ends with the command that shows them.
- `mem memories` prints one line per memory: handle, `[memory: kind, observed, created date]` and the claim. Before it printed a heading and the whole text (about 50k tokens on 480 memories). Pass `--full` to restore the long form. `topic: none` is no longer printed.
- `mem memories` without `--limit`, `--kind` or `--names` prints the first 50 memories (state memories first, then newest). A final line gives the count that remains, and the command for the next page with the call's filters.
- That `mem memories` continuation line also points to `--names` (all handles), but only when neither `--limit` nor `--names` was given. `--names` and `--kind` print everything unless `--limit N` is given. A quarantined memory is marked `quarantine`.
- Scripts that read the old `mem memories` headings must pass `--full`, and `--limit 0` to read every memory.
- The memory line (`mem search`, `mem memories`) labels its date `created <date>` and adds `until <date>` when an end date is still ahead. A script that parses the bracket must expect the `created ` prefix.
- `mem curate` prints about half as much: a reason shared by several items is printed once as a heading with the items under it. Claims are cut to about 160 characters (`mem show` prints them whole).
- In `mem curate`, a memory pair's `differ in:` line leaves out numbers the cut claims still show; it is omitted when nothing is left (`wording only` stays). Handles, `p:` ids and action hints are unchanged, and `mem curate --notes` keeps its format.
- `mem stats` counts live memories per scope (`memories: 700 live project, 327 live global (12 dead)`), the live global count the session start text prints as `Global memories`. Before it printed the stored global count beside a live total of both scopes.
- The session start text spends its characters on content. A lesson the user vouched for has no mark; another carries its evidence and last-seen date (`(held in 2 projects, last 2026-11-28)`). `mem rules --more` rows use the same marks.
- In the session start text, the lessons left out are one line, `More lessons (mem rules --more <topic>): process 4, docs 2, ...`. The curation line states its count once (`Curation due: 4 items (...)`, `1+ item` when partial). The 3,200-character lesson budget is unchanged, so more lessons fit.
- The settled notice in the session start text counts every settling that changed a record (merged, superseded) and was not undone, from the oldest one's date until `mem settle ack`; there is no time window. Kept-distinct settlings stay in `mem settle log`.
- `mem show m:<prefix>` resolves a unique prefix of a memory handle and lists the candidates of an ambiguous one. `mem confirm`, `forget` and the other writers still need the exact handle.
- A missing memory prints one line on stderr, `mem: no memory m:x; find it with: mem search "<words>"`, instead of the `== m:x` / `(not found)` block on stdout; a missing note prints the same kind of line. The exit code is 1 as before.
- `mem search --detail snippet` skips a body line equal to the note's title and prints the first different line.
- `mem related m:<handle>` says that `related` works on notes only and points to `mem search --scope memories`.
- The stored source text (`mem fetch-sources`, `--text-only`) and the research quote check read a page with one rule set. Hidden text (`hidden`, `aria-hidden="true"`, `display:none`, `visibility:hidden`, `template`) no longer counts, and elements whose end tag is implied (`<p>`, `<li>`, `<td>`, ...) stop hiding at the next sibling.
- Stored source text keeps line breaks inside `<pre>` and `<textarea>`, and table cells and list items keep their word breaks. Every `pdftotext` call asks for UTF-8, so PDF text no longer depends on the locale. Source texts already stored are not rewritten.

### Fixed

- Parallel `mem confirm`, `mem remember` and other commands that rewrite a memory no longer lose updates (20 parallel confirms left `observed: 16`). They take a write lock in the state folder around load, apply and write, and wait up to 2 s; a busy lock exits with code 6 (see README, Commands).
- The write lock is never held across linking, the history commit or a push. `mem projects link` and `unlink` hold it only while files move, so a parallel `confirm` cannot write into the folder being emptied. `mem settle due`, `log`, `pending` and `ack` take no lock. The sync merge takes it around each write of memory files.
- History commits no longer fail on a machine with no git identity: when git has no `user.name` or `user.email` for the store, `mem` commits as `mem <mem@localhost>`. A configured name or email is never replaced.
- Notes and memories with CRLF line endings or a BOM are read and edited by every command. Before, `mem check` accepted such a note while commands that set a field (`mem edit` and others) refused it.
- An edit of one field (a note, a memory or a synthesis, `mem attach` and `updated:` included) keeps the file's line endings, BOM, blank lines and closing fence.
- `mem ... | head` no longer prints a `BrokenPipeError` traceback: `mem` exits quietly with status 141 when the reader closes the pipe.
- Counts read right in singular: `1 file` in history and `mem curate` commit messages, `rewrote 1 link in 1 file`, `flagged: 1 file`, `check: 1 problem`.
- `mem search --detail paths` printed `no matches` and exited 0 when only memories matched. It now prints their handles (`m:<handle>`, as `mem show` takes them) after the note paths, and `no matches` only when nothing matched.
- `--budget 1e999`, `inf` and `nan` (the CLI flag and the plugin option of automatic passes) are no longer passed to the session as an infinite budget: a budget must be finite and above 0, else the default applies.

## [0.7.0] - 2026-12-03

### Added

- Linked projects: a project's memories can live in the store, in `projects/<slug>/`, so one project follows the store across machines and dev containers. The link is a `link:` mapping (`remotes`, `aliases`, `name`, `unlinked`) in that folder's `mem-project.yaml`. Identity: `MEM_PROJECT_ID` (only when the repository has no remote or shares one with the link), the registry flag of the machine, then the repository's remotes, `origin` first, in a normalized `host/path` form with no credentials. A project that is not linked keeps `.memory/`.
- `mem projects link [--name SLUG] [--alias ALIAS] [--add-remote URL]` moves `.memory/` into the store (identical files skipped, a differing memory kept as `-2`, other differing files left behind and listed, `mem-project.yaml` merged with the store's keys winning); `mem projects unlink` copies it back and marks the link unlinked without deleting anything in the store; `mem projects unlink --drop SLUG` deletes the folder of an unlinked link. `mem projects list` now shows the link and remotes of each project and the files left in `.memory/` of a linked one.
- Automatic linking: the new file `~/.config/agent-memory/link-remotes` (patterns over the normalized remote, `!` excludes) lets the first foreground `mem remember` in a project link it when every remote matches and nothing doubtful applies; it prints `mem: linked this project to the store as <slug> ...` on stderr. Without the file nothing links by itself.
- `--project` on `mem search`, `mem show` and `mem memories` accepts the slug or an alias of a linked project besides the registry name, also on a machine with no folder for it.
- Session start names files left behind in a linked project's `.memory/` (a fresh machine writes there before the store is cloned).
- Lifetimes settings: a `lifetimes:` mapping in `mem-store.yaml` (store, synced), `~/.config/agent-memory/settings.yaml` (user) and `<project>/.memory/mem-project.yaml` (that project's memories only). Keys: the seven kinds, `unconfirmed`, `lapsed`, `forget_after`; values 1 to 36500 days or `none`. Each key is decided on its own: project, user, store, built-in (global memories skip the project file). A bad entry is skipped, never blocks a write, and is listed by the new `mem lifetimes`, which prints the effective table and the file of each value. Defaults are unchanged: `finding` 90, `state` 30, `unconfirmed` 30, `lapsed` 60, `forget_after` 60. A setting never recalculates a stored date.
- `--until YYYY-MM-DD` on `mem remember` (same as `--valid-until`), and `--for <N>d | none | default` on `mem remember`, `mem observe` and `mem confirm`. `mem remember` refuses `--until` and `--for` (as it did `--valid-until`) on an unconfirmed record from a transcript. A date set by hand carries `valid_until_set: manual`, and no automatic rule or merge between machines overwrites it; `--for default` takes the date from the settings and removes the mark.
- Stages computed when a memory is read, never written: live, cold (ended at most `forget_after` days ago) and forgotten by date. `mem memories --dead` names the stage.

- Session start names the parent projects of the project (`Parent projects: <name> (<N> memories); mem search includes them.`) and its child projects (up to 5 by name, else a count), and registers the project so its parents find it; `parents = false` still turns the parents off.
- `mem projects children` lists the registered projects inside the current one that have memories: path, live/cold/forgotten counts, link, newest file date.
- `mem search --children` also searches the memories of those child projects, labelled `(child: <name>)`; writers refuse a child's memory like a parent's.
- `mem move m:<handle> --to parent|<child path>` moves one live project memory to the nearest parent or a registered child, under the same handle. The copy carries `moved_from` and `moved_on`; the source stays superseded with `moved_to`, and a write to it refuses and names the live place. It refuses a taken name, a symlink, a target outside the parent and child set, and a linked project moving into a local folder.
- `mem restore m:<handle>` from either side undoes the last move; it refuses after a chain of moves or a reworded copy and says what to undo first. A move and its undo are never replayed from the log.
- `mem curate` lists a moved copy as `moved from <path>, not reviewed since <date>` until `mem confirm`, a reworded `mem supersede`, or an undo.
- `mem compact-log --hook` (PostCompact) first prints `The summary lists N items marked "not yet recorded": record each with mem remember before you continue.` when the summary lists such items.

### Fixed

- Undo (`mem restore`) keeps working when `.curation-log` is larger than 1 MiB: the last 4 MiB of the log are read.
- Undo markers in `.curation-log` name the entry by a key of its text, not by its line number, so an undo still finds its entry when the log grows past the 4 MiB read or older lines are cut. Markers written by older versions (a line number) are still read, best effort.
- Counts say `1 memory` and `1 child`, not `1 memories` and `1 children`.
- A "not yet recorded" line that says `none (...)` or `none — ...` is no longer counted as an unrecorded item.
- The refusal to write to a parent or a child names where to run the command and `mem move`.

### Security

- A registry link flag fits only a repository that shares the link's remotes, so it cannot point another repository at a linked folder.
- Settings, workspace and project files from a repository are read only as small regular files, and memory files are capped at 1 MiB.
- Moving a project into the store takes only known small files.
- The project settings file can never grow past its limit in the store.

### Changed

- `mem observe`, a new sighting and `mem confirm` now move the end date to the later of the current one and today plus the lifetime of the kind (a manual date is left alone), so a finding seen again lives on. A memory without a date gains one when its kind has a lifetime.
- A memory past its end date shows in `mem search` as `cold, ended <date>`, after the live matches, for `forget_after` days (60 by default); then it is hidden behind one line, `N forgotten memories match: add --all-memories` (`1 forgotten memory matches: add --all-memories` for one). Session start still loads live memories only. Nothing is deleted and no status is changed: `mem observe` or `mem confirm` brings one back (a manual date needs `--for` or `--until`).
- `mem curate` shows one summary line for ended memories instead of an item for each (`1 cold and 2 forgotten by date: mem memories --dead --all shows them with their stage, mem observe <handle> renews one`), and they no longer make curation due. The wording "expired" is replaced by cold and forgotten.
- The merge between machines keeps a side that carries the manual mark over one that does not.

### Migration

- Upgrade every machine that syncs the store to this version before you link a project: an older version does not know `projects/` and would not merge its memories by field. Linking refuses until the store's clone routes `projects/*/*.md` to the merge driver (`mem history sync`).
- Dates set by hand before this version carry no mark, so a renewal may extend them: set them again with `--until` to mark them.
- Upgrade every machine that syncs the store: an older version does not know the mark and renews nothing.

## [0.6.0] - 2026-12-03

- A store listed in the `push` file now syncs both ways, where it only pushed: at each commit point it fetches its upstream, merges what is new and pushes. If your store is listed, it starts to fetch and merge with this version; remove its line from the file to stop. The merge is computed away from the working tree and applied in one short step; a merge cut while it is applied is finished, or undone, before the next commit. A commit point and its sync share 25 seconds; the short step that applies a merge is never cut. Details and limits: README, "Sync the history with a remote".
- Two machines that changed the same memory are merged by field through a git merge driver (`observed` adds both increments, sources and logs are joined, dates follow their field); text reworded differently on both sides is a conflict: nothing is applied, your commits stay, and session start says so. each sync of a listed store registers the driver in the clone (`.git/config`, `.git/info/attributes`), so a merge by hand in a clone that never synced uses git's text merge; `.merge_file_*` joins the store's ignore lines.
- `mem history commit --hook` takes `--point start|end` (default `end`): at `start` the commit message reads `session start ...` and the hook log names it `session-start`, so a plugin can sync at a session start; `mem diagnostics` reads those records.
- Session start lines: a listed store that diverged shows `History: this store and its remote changed the same file in ways mem cannot merge: ...`; the line for unpushed commits now reads `History: the store is not in step with its remote since the last attempt: run mem history commit, it prints the cause.`; held-back files are counted as "files" (memory files can be held back too). Any store with a history shows `History: a merge or rebase is stopped in the store: finish or abort it there (git status), then run mem history commit.` while one is stopped there, instead of the two lines above.
- New outcome words after a sync: `diverged` and `busy`, beside the push words. A refusal by the remote (a hook, a protected branch) is now `other`, not `rejected`.
- `mem check` now reports a text file that holds conflict markers (`<<<<<<< ` then `>>>>>>> `, also inside a code fence: reword the note) and a memory file in `memories/` that does not parse, and the history commit holds both back like any invalid note.
- `mem history commit` commits and pushes nothing while a merge or rebase is stopped in the store (it prints `a merge or rebase is in progress: finish or abort it, then run mem history commit`), so a conflicted state is never committed. Git's text is read in English whatever the locale.

## [0.5.0] - 2026-12-03

- Capture now reads a window of 10,000 characters or more even when it holds fewer than 3 owner lines, so long stretches of autonomous work (one prompt, hours of agent work) are no longer skipped at session end or by the sweep. Shorter windows still need 3 owner lines. Such windows now start a model session (Haiku), about 0.12 USD each in a trial of 17 tails; turn `auto_capture` off to avoid it.

## [0.4.0] - 2026-12-02

- Opt-in push of a store's git history. List the store's absolute path, one per line, in `~/.config/agent-memory/push` (`$XDG_CONFIG_HOME/agent-memory/push`): after each commit point (`mem history commit`, the session-end hook, `mem curate --done`, and so the background passes) a listed store whose branch is ahead of its upstream is pushed, also when there was nothing to commit, so a push that failed offline is retried. No file, no push; a blank, relative or `~` line, a copy of the store elsewhere, a symlink that was re-pointed and `MEM_SANDBOX=1` never match. The push is never forced and never fetches, prompts or reads a password; it takes 15 seconds at most and is killed with its children on the timeout or on SIGTERM, SIGINT or SIGHUP to `mem`. A failure changes no exit code: stderr (silent in the hook) and the usage log get one word (`rejected`, `timeout`, `auth`, `network`, `no-upstream`, `other`), never git's text. `mem history commit` prints `mem: history: pushed` on stderr after a push; session start prints `History: commits not pushed since the last attempt: run mem history commit.` while a listed store has commits not pushed for over 60 seconds. Git hooks do not run, so use `core.sshCommand` (not `GIT_SSH_COMMAND`) for a custom ssh. Nothing changes for a store that is not listed.

## [0.3.0] - 2026-12-02

- `mem search` and `mem show m:<handle>` now read the `.memory/` of the folders above the project (nearest first, after the project's own and before the global ones), printed under `-- memories (parent: <folder>) --`; `show` labels such a record `(parent: <folder>)`. A record git tracks in a parent is marked `from repository` in every detail level (`--detail paths` adds a tab-separated `from repository` column for those rows only); a failing git check counts as tracked. A parent with more than 2,000 `*.md` files, or one that does not load within 250 ms for all parents together, is skipped whole with one line on stderr. Background runs (`MEM_SANDBOX=1`), `parents = false` and projects without parents change nothing. Results asked with `--project` or `--all-projects` are not repeated as parents.
- A write command (`confirm`, `observe`, `refute`, `forget`, `triage`, `supersede`, `merge`, `distinct`, `restore`, `promote`, `memory edit`, `rules --read`, `curate apply`) given a handle that exists only in a parent folder now stops with `mem: m:<handle> belongs to the parent <folder>: change it from there` and exit 2, instead of "no memory named"; a global record the parent also holds needs `--global`, and the message says so for the commands that take it. Nothing changes without parents or with `parents = false`.
- `mem-capture` no longer records as new a claim that a parent folder's `.memory/` already holds (a session that read it there would count as independent evidence): the model sees the parents' live claims as `(parent)` lines without a handle, and a candidate is dropped with the reason `echo of a parent record` when at least 60% of its terms are in a parent claim, or when it holds at least 60% of the terms of a parent claim of 10 terms or more (a new finding that merely mentions a short parent claim is kept). The model sees at most 100 parent lines (nearest folder first, newest first), then `(parent)\t... N more parent claims are known`; the drop checks every parent claim. Nothing changes without parents, in a sandbox or with `parents = false`.
- A project and the project above it (a parent folder with its own `.memory/`) now count as one when a general lesson needs two projects to be established; siblings still count as two. The engine records the relation as an extra `project <child> under <parent>` source entry; older engines ignore it, and the session entries keep their format.
- Every `mem search` entry of the usage log gains `parents` (how many parent memories it printed, 0 included) and, beside `memories`, `scopes` (`project`, `parent` or `global` per handle; never a folder name). `mem show` lists a parent handle in `memories`. Local log only; older entries keep their shape and readers that ignore unknown keys are unaffected.
- The usage log of `mem show` records the memories it opened (`memories`, as `mem search` does), not only notes. Local log only; older entries keep their shape.

## [0.2.1] - 2026-11-30

- Faster session start and duplicate detection: an inverted index skips scoring the memory pairs that cannot reach the similarity floor (same output; the pair loop still counts every pair for the budget). Measured on a copy of a 1,132-note, 406-memory store: `session-index --hook` p50 264 to 198 ms.
- Faster search: ASCII text skips the Unicode normalization when tokenizing (same tokens); `search` p50 303 to 255 ms on the same store.

## [0.2.0] - 2026-11-30

Host contract for plugin adapters.

- `MEM_PLUGIN_ROOT`: a plugin adapter names its folder (it must hold `hooks/`) for an installed `mem`; without it, `mem` falls back to its source tree, then to the folder the session-start hook recorded in `<state dir>/plugin-root`.
- `mem protocol` prints one JSON line `{"version": ..., "protocols": [1]}`; it reads no store and writes nothing. Protocol revision 1 starts here: 0.1.0 has no such command, which is how an adapter rejects it.
- `MEM_REQUIRE_PROTOCOL=<N>`: every entry point (`mem`, the seven `mem-*`, `python -m memory_cli`) exits 78 with one stderr line when it does not speak revision N. Unset or empty: no check.
- Breaking: `mem install-command` no longer creates launchers and exits 2; install the CLI with `uv tool install memory-cli`. `--remove` still deletes launchers an older plugin wrote, keeps files it does not own with a note on stderr, and exits 0. Migration: `uvx --from memory-cli mem install-command --remove && uv tool install memory-cli`.

## [0.1.0] - 2026-11-29

First release on PyPI: `uv tool install memory-cli`.

- Python 3.12 to 3.15 on Linux and macOS (CI tests 3.12, 3.14 and 3.15).
- Release workflow: build once, test that wheel on Linux and macOS, install rehearsal, PyPI Trusted Publishing on a `v*` tag.
- Initial import from Agent-Skills@675ce579 (`plugins/memory/engine`).
