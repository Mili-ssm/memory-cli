"""A store that is a git repository: `mem` commits at the end of a curation pass, at session end and by hand
(plan 2026-11-17-memory-store-git); a store its user listed in the `push` config file also syncs with its upstream
(ADR 0048 of Agent-Skills). A git failure never fails a command. Each module imports only the ones listed before it.

`git_run`: the environment, `_git`, the errors, the timeouts and the sync deadline every git call honors
`merge_apply`: the `mem-merging` marker, applying a merge in two steps, the rollback and the recovery of a cut one
`commit`: the commit lock, staging, files held back, `commit_if_changed`, `init`, `log` and the trim of the curation logs
`sync`: the `push` list, the pending and diverged markers, push, fetch, the merge computation, `sync` and the merge driver
"""
