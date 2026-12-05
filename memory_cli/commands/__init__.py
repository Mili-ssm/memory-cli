"""The `mem` command handlers (A5, ADR 0028), a top layer like `entry`: it may import every package but `hooks` (`hooks` imports `commands` for the session start text, so the reverse edge would be a cycle; `protocol.HOOK_EVENTS` is the shared list), and only `mem` and the session-index hook import it.

Modules:

`common`: helpers shared by the handlers and the dispatch (store resolution, logs, note resolution, guards, `UsageError`)
`admin`: `terms`, `init`, `history` (it registers `projects` with the others)
`projects`: `projects` (list, add, remove, link, unlink) and the automatic link of a first write
`lifetimes`: `lifetimes` (the lifetimes in force, where each value comes from, the problems in the settings files)
`read`: `check`, `index`, `find`, `topics`, `show`, `search`, `passages`, `related`, `search-eval`, `stats`, `review`
`edit`: `new`, `note` (edit and marks), `rename`, `unify`; `new_note` and the attach-to-section helpers
`import_recovery`: write-ahead rollback journal for interrupted imports
`sources`: `fetch-sources` and `import`; download, HTML and PDF text extraction, and the store import
`parser_args`: argument helpers shared by the parsers of the memory commands (`date_arg`, `memory_command`, the shared help texts)
`memory`: package with one module per command family (`remember`, `confirm` and `observe`, `refute`, `forget`, `triage`, `supersede`, `merge`, `distinct`, `restore`, `promote`, `memories`, `rules`, `memory` edit, `settle`); its docstring maps them
`curate`: `curate`, and the session-start curation decisions (passes, marks, pair and note queues)
`hooks`: `session-index`, `compact-log` and `signal`, with the session start text and the logic only they use
`diagnostics`: `diagnostics` (read-only report of local plugin, store, roles and hooks) and `protocol` (version and protocol revisions a host plugin probes)
`install`: `install-command --remove` (removes the launchers an older plugin wrote) and the plugin-root record they followed
`synthesis`: `synthesis` (list, new, add, append, edit, attach, rename, remove, detach, topics, refs) and `project-synthesis`, with the logic only they use
`split`: CLI for split proposals, preview, apply, status, recovery and undo
`split_plan`: read-only synthesis split proposals and previews
`split_transaction`: recoverable split groups and exact undo
`integrate`: `synthesis integrate`, which joins knowledge notes to parts of a synthesis (registered by `mem`, not by the synthesis dispatch, because it imports `synthesis`)
"""
