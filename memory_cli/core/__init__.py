"""Infrastructure of the background jobs: config, safe writes, the `claude -p` launcher, job lifecycle and state.

`auto_state`: `mem-auto` state, run lock, failure line
`config`: store resolution for every entry point
`conflict_markers`: spotting the lines a failed merge leaves in a file
`frontmatter`: split and join of the YAML block at the start of a note, memory or synthesis; the one grammar of every reader
`headless`: spec and runner of `claude -p` sessions, and the parse of a stream-json session
`protocol`: the protocol revisions a host plugin may require (`MEM_REQUIRE_PROTOCOL`) and the check that refuses an unsupported one
`resources`: package data, the plugin folder when there is one, and the command that starts a child entry point
`runner`: the `claude` or `codex` runner of a pass: resolution, Codex argv and environment, one `Outcome`
`codex_pass`: one Codex session of a pass in the shape the builders read, the token cap, the refusal text
`file_journal`: private rollback journals for file operations
`mem_child`: running `mem` from a job: the command, a child call with retry, the session environment, the default store, the history commit
`hook_log`: the hook log, one JSON line per hook run in the data folder
`jobs`: generic job pieces: status and lock files, run lock, private JSON
`store_limits`: the folder names and the file size a store keeps out of git
`safe_io`: writes into memory folders that never follow a symlink
`write_lock`: the lock that serializes every load, apply and write of memory files; the busy exit code and the retry of a `mem` child
`yaml_load`: the engine's YAML parser and plain `safe_load`
`today`: `MEM_TODAY`, the test-only override of the day the engine reads as today

The `store_history/` package holds a store that is a git repository: commits at curation points, sync with a remote.

Imports stdlib and `core` only.
"""
