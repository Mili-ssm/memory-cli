# Changelog

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

- `mem history commit --hook` takes `--point start|end` (default `end`): at `start` the commit message reads `session start ...` and the hook log names it `session-start`, so a plugin can run the commit and the sync at a session start; like the end run, it exits at once while an automatic run holds the store.
- The session start now says when a listed store and its remote changed the same text (merge by hand, then `mem history commit`), rewords the line for a store that is not in step with its remote, and counts the files a history commit held back as "files" (memory files can be held back too).
- A store listed in the `push` file now syncs both ways at each commit point: it fetches its upstream, merges what is new without touching the working tree until the result is known (memory files changed on both machines are merged by the driver; a conflict the driver cannot resolve leaves everything as it was and marks the store diverged), then pushes. A push that used to be rejected because the other machine pushed first now succeeds after the merge. New outcome words: `diverged`, `busy` (local changes in the way: retried at the next commit point). Never for a store that is not listed or under `MEM_SANDBOX=1`.
- Internal: `mem history merge-file` (hidden) is git's merge driver for memory files, and a store's `.git/config` and `.git/info/attributes` can now register it for `memories/*.md` (`store_git.ensure_merge_driver`). Nothing registers it yet. `.merge_file_*` joins the store's ignore lines.
- Internal: a three-way merge of one memory file (`memories/merge3.py`), the rule set a store's git merge driver will apply: counters add, sources and logs join, dates take the earlier or later one, and free text changed differently on both sides is a conflict. Nothing calls it yet.
- `mem check` now reports a text file that holds conflict markers (`<<<<<<< ` then `>>>>>>> `, also inside a code fence: reword the note) and a memory file in `memories/` that does not parse, and the history commit holds both back like any invalid note.
- `mem history commit` and the push after it now do nothing while a merge or rebase is stopped in the store (it prints `a merge or rebase is in progress: finish or abort it, then run mem history commit`), so a conflicted state is never committed. Git's text is read in English whatever the locale.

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
