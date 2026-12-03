# memory-cli

[![CI](https://github.com/Mili-ssm/memory-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/Mili-ssm/memory-cli/actions/workflows/ci.yml)

The `mem` memory engine: a store of notes and lessons you search, curate and keep in git, plus the background commands that
settle, capture, corroborate, integrate, research and synthesize it. It is the engine of the
[Agent-Skills](https://github.com/Mili-ssm/Agent-Skills) `memory` plugin for Claude Code and Codex, and works from a terminal on its own.

## Status

Alpha, on [PyPI](https://pypi.org/project/memory-cli/). The Agent-Skills memory plugin (0.24.0 and later) requires this package.

## Requirements

| Need | Detail |
|---|---|
| [uv](https://docs.astral.sh/uv/) | installs the commands in an isolated environment |
| Python | 3.12 to 3.15 |
| OS | Linux or macOS (Windows is not supported yet) |
| git | the store keeps its history in git |

## Install

| From | Command |
|---|---|
| PyPI | `uv tool install memory-cli` |
| A checkout | `uv tool install .` |

If `uv tool install` refuses because `~/.local/bin/mem*` already exists, those files are launchers an older plugin wrote.
Remove them (files with another second line are kept) and install again:

```
uvx --from memory-cli mem install-command --remove && uv tool install memory-cli
```

## Commands

| Command | Does |
|---|---|
| `mem` | memory engine: search and read a store of notes, and write, curate and check it |
| `mem-auto` | one bounded curation run in the background |
| `mem-capture` | memory capture from session transcripts: `run`, `auto`, `sweep`, `exclude`, `ack` |
| `mem-corroborate` | a background pass that matches lessons by meaning and keeps one general record of each |
| `mem-integrate` | joins loose knowledge notes to the parts of syntheses with two cheap read-only sessions each |
| `mem-research` | answer a question from memory, then (by depth) check notes and the question against the web |
| `mem-settle` | one bounded settling run in the background |
| `mem-synthesize` | write syntheses for topics that have none, quietly, one headless session per step |

`<command> --help` lists the options. The background commands run a headless `claude` or `codex` session (`--runner`).

## Memories of parent folders

A project is the git root (or `MEM_PROJECT`). `mem search` and `mem show` also read the `.memory/` of the folders above it, nearest
first, up to but not including the home folder: a repository nested in another sees the outer one's memories. Writing is never done
on a parent. To opt out, put `parents = false` in the project's `.memory/workspace.toml`; a parent's own `parents = false` ends the
walk there. A file that cannot be read fails closed. Session start does not load parents yet.

## Lifetimes and end dates

A memory can carry an end date (`valid_until`). A lifetime is a number of days; the end date is today plus the lifetime of the
memory's kind, written when the memory is written or renewed. By default only `finding` (90 days) and `state` (30 days) get one.

### Settings

Three files hold a top-level `lifetimes:` mapping, the same shape in each:

```yaml
lifetimes:
  finding: 180
  decision: none
  forget_after: 120
```

| Key | Value |
|---|---|
| `decision`, `constraint`, `pitfall`, `lesson`, `finding`, `document`, `state` | days (whole number, 1 to 36500) or `none` (no end date) |
| `unconfirmed` | days an unconfirmed transcript memory lasts from its last sighting (a number only) |
| `lapsed` | days after its end date that capture and corroboration still read an unconfirmed transcript memory (a number only) |
| `forget_after` | days a memory stays cold after its end date; `none` keeps it cold for ever |

| File | Path | Applies to |
|---|---|---|
| Project | `<project>/.memory/mem-project.yaml` | that project's memories only |
| User | `~/.config/agent-memory/settings.yaml` (`$XDG_CONFIG_HOME/agent-memory/settings.yaml`) | this machine |
| Store | `mem-store.yaml` in the store root (synced with it) | every machine of the store |

Each key is decided on its own, highest file first, then the built-in value:

| Memory | Order |
|---|---|
| Project | project file, user file, store file, built-in |
| Global | user file, store file, built-in (a project file never applies) |

Built-in table (`mem lifetimes` prints the effective one, with the file each value comes from, for the current project and for global
memories):

| Key | Days |
|---|---|
| `finding` | 90 |
| `state` | 30 |
| `decision`, `constraint`, `pitfall`, `lesson`, `document` | `none` |
| `unconfirmed` | 30 |
| `lapsed` | 60 |
| `forget_after` | 60 |

- A setting decides a date only when one is written. Changing it never recalculates a stored date: that date holds until a
  renewal or a manual date replaces it.
- A file of more than 4 KiB, one that is not a regular file or valid YAML, an unknown key, or a value out of range (a bool, a float,
  a string other than `none`, or `none` for `unconfirmed` or `lapsed`) is skipped: only that key falls through to the next file, and `mem lifetimes`
  lists the problem. A write is never blocked. `mem lifetimes` also warns when `forget_after` is below `lapsed`.

### Manual dates

| Command | Sets the end date |
|---|---|
| `mem remember`, `mem observe`, `mem confirm` with `--until YYYY-MM-DD` | that date (`mem remember --valid-until` is the same flag) |
| the same with `--for <N>d` | N days from today |
| the same with `--for none` | no end date |
| the same with `--for default` | the date the settings give the kind, and the mark is removed |

`--until` and `--for` together are refused; `mem remember` also refuses an end date on a record from a transcript (its life follows `unconfirmed`).
A date or a "no date" set this way carries `valid_until_set: manual` in the front matter, and no automatic rule overwrites it, on
write or on a merge between machines (a side with the mark wins over one without).

### Renewal

`mem observe` (also with `--source`, a new sighting) and `mem confirm` move the end date to the later of the current one and today
plus the lifetime of the kind. A memory without a date gains one when its kind has a lifetime. A manual date is not renewed.
A transcript memory keeps its own rule: an unconfirmed one ends `unconfirmed` days after its last sighting, an established one
has no date.

### Stages

The stage is computed whenever a memory is read, from its end date, today and the settings. Nothing is written when a memory
changes stage, so a settings change moves it at once.

| Stage | Memory | Search | Session start | `mem memories --dead` | `mem curate` |
|---|---|---|---|---|---|
| live | active; no end date, or not past | listed first | loaded | listed (the flag adds the dead ones) | handled as before |
| cold | active; ended at most `forget_after` days ago | listed after the live matches, within the limit, as `cold, ended <date>` | not loaded | listed with its stage | counted in one summary line |
| forgotten by date | active; ended more than `forget_after` days ago | hidden; one line `N forgotten memories match: add --all-memories` (`1 forgotten memory matches: add --all-memories` for one) | not loaded | listed with its stage | counted in the same summary line |

- `mem search --all-memories` also matches cold and forgotten memories (and refuted and superseded ones).
- `mem curate` prints one line (`1 cold and 2 forgotten by date: mem memories --dead --all shows them with their stage, mem observe <handle> renews one`; the `--all` suffix follows the scope of the run) instead of one item per ended memory, and they no longer make
  curation due. A memory forgotten by an explicit act (`mem forget`, status `forgotten`) is hidden too, is not counted in the search line or the curate line, and shows only with `--all-memories` or `--dead`.
- Bring one back with `mem observe m:<handle>` or `mem confirm m:<handle>`, which renew the end date. When the date is manual,
  those commands change nothing and say so: set a new one with `--for` or `--until`.
- Nothing is deleted and no status is set to `forgotten` automatically; `mem forget` and `mem restore` stay explicit acts.

Every machine that syncs a store should run this version: an older one does not know the mark and renews nothing.

<a id="push-the-history-to-a-remote"></a>

## Sync the history with a remote

Off by default. The store's history stays local until you list the store: put its absolute path on its own line in
`~/.config/agent-memory/push` (`$XDG_CONFIG_HOME/agent-memory/push`), and give its branch an upstream
(`git push -u <remote> <branch>` once, by hand). A listed store then syncs both ways at each commit point
(`mem history commit`, the session-end hook, `mem curate --done`, the background passes, and a session-start run when the
host plugin starts one with `mem history commit --hook --point start`), also when there was nothing to commit:
it fetches the upstream, merges what is new, and pushes.

- A line counts only if it is absolute and equals the store's resolved path, so a blank, relative or `~` line, a copy of the store
  and a symlink that was re-pointed do not match. `MEM_SANDBOX=1` never fetches or pushes.
- The merge is computed away from the working tree and applied in one short step, so a conflict leaves the files as they were;
  a merge cut while it is applied is finished, or undone, before the next commit. Never a rebase, never a forced push.
- Two machines that changed the same memory are merged by field: `observed` adds both increments; `sources` and logs are joined;
  `created` keeps the earlier date and the other dates the later one; `valid_until` takes the side that changed it, and when both
  did, no end date wins over a date and the later date over the earlier, except that a side carrying the manual mark
  (see "Lifetimes and end dates") wins over one that does not; notes that both appended to the body are both kept.
  Text reworded differently on both machines, a memory retired on one and changed on the other, a deleted file changed
  elsewhere, and the same lines of a note changed twice are conflicts (`diverged`): nothing is applied, your commits stay, and
  session start shows `History: this store and its remote changed the same file in ways mem cannot merge: merge by hand in the store folder (git merge), then run mem history commit.`
- The field merge is a git merge driver that each sync of a listed store registers in the clone (`.git/config`,
  `.git/info/attributes`). A merge by hand in a clone that never synced uses git's text merge.
- Check it: `mem history commit` prints `mem: history: pushed` on stderr after a push. A sync that fails leaves the commit and the
  exit code alone and prints one word (`rejected`, `diverged`, `busy`, `timeout`, `auth`, `network`, `no-upstream`, `other`; also in
  the usage log, never git's text). `busy` means the merge could not be applied now: a file changed locally is in its way (a file
  held back from the commit is named), another commit landed meanwhile, or the commit lock was taken; the next commit point tries
  again. After a sync that failed for another reason than a conflict, until a commit point finds the store in step (and a minute after the attempt), session start shows
  `History: the store is not in step with its remote since the last attempt: run mem history commit, it prints the cause.`
- While a merge or rebase is stopped in the store, `mem history commit` commits and pushes nothing, and session start shows
  `History: a merge or rebase is stopped in the store: finish or abort it there (git status), then run mem history commit.`
  A file with conflict markers and a memory file that does not parse are held back from the commit, like any file `mem check`
  rejects, and `mem check` reports them. With `--hook`, nothing is committed or synced while an automatic run holds the store.
- Limits: a commit point gives its sync what is left of 25 seconds from its own start (fetch 8, merge 15 and push 15 seconds at
  most each; a step with under 2 seconds left is skipped and reported as `timeout`); only the short step that applies a merge is
  never cut. So a commit can take that much longer without a network. A memory written at the exact moment a merge is applied or undone can be lost: writers
  take no lock. What the remote holds enters your sessions: whoever can push there can add a memory. It does not prompt for a
  password, run git hooks (no `pre-push` secret scan), or honour `GIT_SSH_COMMAND` (use `core.sshCommand`). A SIGKILL of `mem` can
  leave a push running. A mistyped path in the file gives no signal. Notes and memories leave the machine at each commit point. A
  project's `.memory/` is outside the store and is not synced.

## Use from a host plugin

A plugin adapter starts the installed CLI and can pin what it needs:

| Variable or command | Meaning |
|---|---|
| `mem protocol` | one JSON line `{"version": "0.2.0", "protocols": [1]}`; no store access, no writes; 0.1.0 lacks it |
| `MEM_REQUIRE_PROTOCOL=N` | every entry point exits 78 with one stderr line unless it speaks revision N; unset or empty skips the check |
| `MEM_PLUGIN_ROOT=DIR` | the plugin folder (must hold `hooks/`) for the synthesize skill, diagnostics and hooks; else the source tree, else the folder in `<state dir>/plugin-root` |

## Development

```sh
uv sync --group dev                       # pinned Ruff and basedpyright, pytest
uv tool install pre-commit && pre-commit install   # once per clone: commit checks lint and types, push runs the suite
uv run pytest tests -q -n auto            # full suite; `-m "not slow"` skips the tests that spawn processes
uv run ruff check . && uv run ruff format --check .
uv run basedpyright
uv build                                  # sdist, then the wheel from it
```

The repository carries its own tool configuration (`ruff.toml`, `pyrightconfig.json`, `tests/pytest.ini`, `.pre-commit-config.yaml`), so it works the same nested in an Agent-Skills checkout or on its own. The package is flat (`memory_cli/` at the root) so a fix ports one to one between this repository and the plugin's copy.

## Release

Maintainers. The workflow `.github/workflows/release.yml` builds once, tests that wheel on Linux and macOS, rehearses an
install, and publishes through PyPI Trusted Publishing (environments `pypi` and `testpypi`; no tokens).

1. Rehearse: set `version` in `pyproject.toml` to a pre-release (`X.Y.ZrcN` or `X.Y.Z.devN`; an index accepts a version
   only once), merge to `main`, then run the workflow from `main` with `workflow_dispatch` (`target: testpypi`).
2. Release: set `version` to `X.Y.Z` and the `CHANGELOG.md` heading to `## [X.Y.Z] - YYYY-MM-DD`; merge to `main`.
3. Tag `vX.Y.Z` on that `main` commit (it must equal the `pyproject.toml` version) and push the tag. After the tests the
   `publish-pypi` job waits for the owner's approval of the `pypi` environment, then publishes. PyPI is reachable only
   from a `v*` tag.

A pull request that touches the workflow, `pyproject.toml` or `tests/packaging/` runs everything except publishing.

## License

MIT, see [LICENSE](LICENSE).
