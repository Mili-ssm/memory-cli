"""`mem hook <event>`: the plugin hooks as engine commands, so they run on native Windows (no bash).

`registry`: the handlers by event name (the plugin's hook name, not the host's event name) and the list `mem protocol` prints
`input`: what a handler receives: the host, the stdin JSON read under a deadline, the project folder
`store_env`: which store and memories folder a hook hands to `mem` (the option, the `store` config file, a marked default store)
`codex_options`: on Codex, the plugin options read from one config file each
`options`: what handlers share: the plugin option names, apply the host's options, start the capture
`hook_record`: the `.hook` record of a config file the session-start hook wrote, so a hand-written one stays
`offload_policy`: the session-start hook that prints the plugin's offload table
`subagent_start`: the subagent-start hook, a fixed text for every subagent but the plugin's own
`post_compact`: the post-compact hook, the handoff check of a compaction summary, bounded to 4 s
`session_end`: the session-end hook that starts the capture and one detached tail (store commit, then the automatic curation and settle runs); silent
`session_env`: the session-start hook that exports the plugin options to `CLAUDE_ENV_FILE` and the config files, makes the default store, starts the settle log; silent
`env_file`: the `CLAUDE_ENV_FILE` lines, quoted as bash `printf %q` does
`session_index`: the session-start hook that prints the CLI status line and the session text, bounded to 4 s; starts the capture sweep
`session_start_sync`: the session-start hook that starts the store commit and sync detached; silent
`pre_compact`: the pre-compact hook, the handoff instruction for the summary, then the detached capture
`detached`: the detached start of `mem` or `mem-capture` the hooks share (output discarded, input closed or a temporary file the child reads)
`find_claude`: the path of the `claude` binary that runs the session
`dispatch`: runs one event; it never breaks the host session (exit 0 and one stderr line on any failure)

Light on purpose: `mem hook` must start without the heavy command modules (`memory_cli.launcher` routes it before `mem` loads).
Imports stdlib, `core` and `session` at the top; `session_index` loads `commands` on its worker thread.
"""
