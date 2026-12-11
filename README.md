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
| OS | Linux, macOS or Windows, native (no WSL needed); one pure-Python wheel serves all three. Pull requests run the affected tests on Linux and macOS (Python 3.12, 3.14, 3.15) and on Windows (3.12); pushes to `main`, the nightly run (which adds Windows on 3.14 and 3.15) and the release workflow run the full suite |
| git | the store keeps its history in git |

## Install

| From | Command |
|---|---|
| PyPI | `uv tool install memory-cli` |
| A checkout | `uv tool install .` |

On Windows `uv tool install memory-cli` puts `mem.exe` and the other commands in `%USERPROFILE%\.local\bin`; add that folder
to `PATH` (`uv tool update-shell`). The engine resolves programs (`git`, `claude`, `codex`) from absolute `PATH` entries only,
never from the current folder, so a cloned repository cannot plant one.

If `uv tool install` refuses because `~/.local/bin/mem*` already exists, those files are launchers an older plugin wrote.
Remove them (files with another second line are kept) and install again:

```
uvx --from memory-cli mem install-command --remove && uv tool install memory-cli
```

## Default folders

Where the engine keeps its data when nothing overrides it. Within a row, the first source that is set wins.

| Folder | Sources, first set wins | Linux and macOS fallback | Windows fallback |
|---|---|---|---|
| Config (`settings.yaml`, `link-remotes`, `push`) | `$XDG_CONFIG_HOME/agent-memory` | `~/.config/agent-memory` | `%LOCALAPPDATA%\agent-memory\config` |
| State (registry, locks, logs) | `$MEM_DATA`, then `$XDG_STATE_HOME/agent-memory` | `~/.local/state/agent-memory` | `%LOCALAPPDATA%\agent-memory\state` |
| Default store | `--root`/`--store`, `$MEM_STORE`, the first line of the `store` file in the config folder, then `$XDG_DATA_HOME/agent-memory/store` | `~/.local/share/agent-memory/store` | `%LOCALAPPDATA%\agent-memory\data\store` |

Windows uses `%LOCALAPPDATA%` only when the matching `XDG_*` variable is unset; with neither it nor `HOME` set there is no
default. Later sections write the Linux and macOS paths; on Windows read them with this table.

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

`mem search` lists the notes scoring at least half the top note's score; a line on stderr after the results says how many lower-scoring notes it hid (and names a note that is the only one holding a query term, when that note is among the hidden ones), and `--all-notes` lists them. Another line names the query terms no note holds. The paging footer counts only the notes shown. The engine's own research pass asks for the uncut list.

`mem memories` prints one line per memory (the line `mem search` prints); `--full` prints each memory's whole text under a `### m:<handle>` heading, `--names` only the handles. Without `--limit` and `--kind` a listing prints the first 50 memories (state first, then newest first); a line under it says how many remain, names `--names` and ends with the whole command that prints the next page (every filter and form flag repeated, plus `--offset`). `--names` and `--kind` print everything unless `--limit N` is given; `--limit N` and `--offset N` page any list, `--limit 0` prints everything.

`mem search` shows at most 3 memories per scope (project, each parent, global). When more match, a line under that scope's memories says how many and gives the command that shows them; `--scope memories --limit N` raises the cap to N per scope (without `--scope memories`, `--limit` counts notes only). With `--detail paths`, each query's matching memories follow its note paths as `m:<handle>` lines. `mem show m:<prefix>` takes a unique prefix of a memory handle; the writers (`confirm`, `forget`, ...) need the exact handle. `mem related` is for notes only.

Exit code 6 of `mem`: another `mem` command was writing memories for more than 2 s (the write lock in the state folder); nothing was written, run the command again. The engine's own background passes retry a child that exits 6 twice, one second apart, and log a final 6 as a failure of that pass; they never count it as a refusal.

## Memories of parent and child projects

A project is the git root (or `MEM_PROJECT`). `mem search` and `mem show` also read the `.memory/` of the folders above it, nearest
first, up to but not including the home folder: a repository nested in another sees the outer one's memories. Writing is never done
on a parent. To opt out, put `parents = false` in the project's `.memory/workspace.toml`; a parent's own `parents = false` ends the
walk there. A file that cannot be read fails closed.

Session start names the parents, never loading them: `Parent projects: <name> (<N> memories), ...; mem search includes them.`

A child is another project in the machine registry (`projects.json`) whose folder lies strictly inside this project's root and that has a
memory folder (local `.memory/` or linked in the store); a grandchild is a child too. No folder is walked, and a project becomes known
when a session starts in it (or a memory is written there). Children are never searched unasked:

- `mem search --children <query>` reads their memories, labelled `(child: <name>)`; a child whose link cannot be reached is skipped with one line on stderr.
- `mem projects children` lists each child: name, path from the root, `live`/`cold`/`forgotten` counts, `local` or `linked <slug>`, and `modified <date>` (the newest file's modification time), then a totals line.
- Session start names up to 5 children with their counts and `mem search --children <query> reads them.`; with more, one line with the number of children and memories points to `mem projects children`.
- A memory of a parent or a child is never changed from this project: `mem observe` and the other writers refuse its handle.

### Move a memory to a parent or a child

`mem move m:<handle> --to parent|<child path>` moves one live project memory to the nearest parent or to a registered child
(`mem projects children` lists them; the path is relative to this project). Use it when the memory holds for that project, not here.

| Command | Does |
|---|---|
| `mem move m:<handle> --to parent` | copies the memory to the parent under the same handle, then marks this one as moved |
| `mem move m:<handle> --to <child path>` | the same, to that child |
| `mem restore m:<handle>` | from either side, undoes the last move: the source is live again and the copy is forgotten |

- The copy carries `moved_from` and `moved_on`; the source stays as a superseded record with `moved_to`, so a search still finds where it went. Writes to a moved source refuse and name the live place.
- Refused: a name the target already uses, a symlink in either memory folder, a target outside the parent and child set, and a linked project moving into a local folder (the copy would not reach the other machines).
- `mem restore` refuses after a chain of moves or when the copy was reworded, and says what to undo first. A move and its undo are never replayed from `.curation-log`.
- `mem curate` lists the copy as `moved from <path>, not reviewed since <date>` (one heading line when several share it, the handles under it) until `mem confirm` (it holds as is), a reworded `mem supersede`, or an undo.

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
| Project | `<project>/.memory/mem-project.yaml` (`<store>/projects/<slug>/mem-project.yaml` for a linked project, see "Keep a project's memories in the store") | that project's memories only |
| User | `settings.yaml` in the config folder (see "Default folders") | this machine |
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

<a id="keep-a-projects-memories-in-the-store"></a>

## Keep a project's memories in the store

A project's memories live in `<project>/.memory/`, next to nothing else and on one machine. A **linked project** keeps them in the
store instead, in `projects/<slug>/`, so they follow the store: one project on several machines and in dev containers, where the
path changes and the git remote does not. The **link** is a `link:` mapping in `projects/<slug>/mem-project.yaml`
(`remotes`, `aliases`, `name`, and `unlinked` once undone). A project that is not linked works as before.

### Commands

| Command | Does |
|---|---|
| `mem projects link [--name SLUG] [--alias ALIAS]... [--add-remote URL]...` | moves this project's `.memory/` into `projects/<slug>/` and links it by its remotes; run again to add aliases or remotes |
| `mem projects unlink` | copies the memories back to `.memory/` and marks the link `unlinked <date>`; nothing is deleted in the store |
| `mem projects unlink --drop SLUG` | deletes the store folder of a link that is marked unlinked |
| `mem projects list` | one line per project: name, live memories, path, `linked <slug>` or `unlinked <date>`, remotes; the projects the store links that have no folder on this machine; `leftovers: N files in .memory/` for a linked project; a remote two live links claim |

Flags: `--name` sets the slug when the link is created (default: `<owner>-<repo>` of the first remote, else the folder name, lower
case, `[a-z0-9-]`, at most 60 characters; a taken slug gets `-2`, `-3`); on a project that is already linked it changes only the
stored display name, never the slug. `--alias` adds a name `--project` accepts (repeatable, case ignored), `--add-remote`
links one more git remote besides the repository's own (repeatable).

`link` moves each file of `.memory/` with a copy that is verified before the source goes, so an interrupted run leaves every file
in at least one place and running it again finishes (it prints which file stopped it). The link is written last. When the store
already holds a file of the same name:

| Case | Result |
|---|---|
| identical bytes | skipped (counted as identical) |
| a memory (`*.md` in the top folder) that differs | stored as `<name>-2.md` (`-3`, ...); printed as `renamed` |
| another file that differs | the store's stays, yours stays in `.memory/`; listed as `left behind` |
| `mem-project.yaml` | merged: the store's keys win, keys only yours has are added, and the repository's own `link:` is never copied; printed as `merged` with each dropped value |

`link` refuses, changing nothing, when: `MEM_SANDBOX=1` is set; there is no git repository (and no `MEM_PROJECT`); the store does not
exist or is not writable; a capture or curation run holds the store; `.memory/` holds a symlink, a special file or any file the
repository tracks (untrack it first; git unable to say also refuses); the store's link files cannot be read (a damaged one could
hide an unlinked mark); git cannot report the remotes; `--add-remote` is not a URL with a host and path; or the store's clone does
not yet route `projects/*/*.md` to the merge driver (run `mem history sync`). `unlink` copies back with the same rules for files
(identical skipped, a differing memory stored as `-2`, another differing file left in the store's version and listed as left behind)
except `mem-project.yaml`: it is never merged, it is written to `.memory/` only when none exists there (the store's settings
without `link:`), and an existing local one is left as it is. It keeps the store's folder and has the same refusals for the
sandbox, the store and a running run. Both commands end with a summary line, `moved N, identical N, renamed N, left behind N` for
`link` and `copied back N, identical N, renamed N, left behind N` for `unlink`; a `mem-project.yaml` that cannot be read as YAML
is counted as left behind and stays in `.memory/`.

### Identity

A project is the store folder its **slug** names. `mem` finds it in this order, the first that decides:

1. `MEM_SANDBOX=1`: none, the project is not linked (background runs never touch the store's projects).
2. `MEM_PROJECT_ID=<slug>`: honoured only when the repository has no remote, or one of its remotes is in that link; against any
   other remote it is ignored.
3. The registry flag: `mem projects link` records the slug on this machine's registry entry for the path (the state folder, see "Default folders").
4. The repository's remotes against the `remotes` of the store's live links, `origin` first.

A remote is reduced to `host/path` in lower case, with no scheme, user, password, token, port, `.git` or trailing slash:
`git@GitHub.com:Owner/Repo.git` and `https://token@github.com/owner/repo` are both `github.com/owner/repo`. A remote that does not
reduce to a dotted host (or `localhost`) and plain path segments (a local path, `file://`) is ignored. The folder name never identifies a project on
its own. Nothing inside the repository can declare a link: a repository's `mem-project.yaml` never carries one.

### Automatic linking

The file `link-remotes` in the config folder (see "Default folders") lists the remotes you consent to
link without asking: one `fnmatch` pattern per line over the normalized form (`github.com/my-org/*`), case ignored, `#` comments
and blank lines skipped, a line starting with `!` excludes (`!github.com/my-org/client-*` wins over any plain line). With no file,
nothing links by itself.

The first `mem remember` in a project links it when all of these hold; any doubt means it does not:

1. `mem remember` runs in the foreground, writing to the project (not `--global`), with no `--origin` and `MEM_PROJECT` unset.
2. `MEM_SANDBOX` is not `1`, the store exists, and the project is not already linked.
3. The repository has at least one remote and every remote normalizes and matches `link-remotes` (none excluded by a `!` line).
4. The store's link files can all be read, and none of them (live or marked unlinked) names one of the remotes: an undone link is
   never revived by itself.
5. The repository is not a submodule (or git cannot say).
6. No file under `.memory/` is tracked by the repository.
7. The store has no project folder with the slug the link would get (`<owner>-<repo>`); then use `mem projects link --name <other>`.
8. The link itself succeeds (the same refusals as `mem projects link`).

It prints `mem: linked this project to the store as <slug> (its remote matches link-remotes); undo with mem projects unlink` on
stderr; the summary and the other lines of `link` are not printed. Condition 7 means the link always goes into a new store folder,
so no memory is renamed, merged or left behind. A refused automatic link writes in `.memory/` as before.

> ⚠️ A repository whose every remote matches `link-remotes` is linked even if it holds work data, for example a fork of a work
> repository under your own account with no upstream remote. Exclude such repositories with a `!` line, and undo a link with
> `mem projects unlink`.

### What is read where

| Where | Sees |
|---|---|
| Inside the project, no flag | the linked project's memories (and the global ones) |
| `--project <name>` on `mem search`, `mem show`, `mem memories` | the project's folder by registry name, else slug, else alias; a linked project needs no folder on this machine |
| A search of the global memories, or from another project, without `--project` | never a project other than the current one |
| `--all-projects` on `mem search` | the projects in this machine's registry, a linked one through its store folder; a link no folder of this machine registers needs `--project` |
| `MEM_SANDBOX=1` | the local `.memory/` only |

A project that is not linked, such as a work repository, stays in `.memory/` and never reaches the store. Only a remote you listed
in `link-remotes`, or a project you linked by hand, does.

### Failing closed, and the fresh machine

When `mem` cannot tell where a linked project's memories are, it stops with a message instead of writing in `.memory/`: the
registry names a slug whose folder is missing from the store, the registry or the remotes cannot be read while the store holds a
live link, or the store cannot be found. One case is not covered: a fresh machine (or dev container) that has not yet cloned the
store and has no registry flag, where the first run cannot know the project is linked and writes in `.memory/`. Those memories show
up as leftovers once the store arrives: session start names them (`N files are left behind in this project's .memory/; mem projects
link brings them in.`) and `mem projects list` counts them. `mem projects link` there brings them in.

If another machine unlinked the project, the first resolution on this one prints `mem: <slug> was unlinked on another machine; run
"mem projects unlink" in this project to copy its memories back to .memory/.` and uses `.memory/`.

### Syncing and privacy

- Upgrade every machine that syncs the store to this version before you link a project: an older one does not know `projects/`.
- The merge driver of "Sync the history with a remote" covers `projects/*/*.md`; `mem projects link` refuses until the clone is set up.
- The per-project curation log stays local, like the global one.
- The slug, the aliases and the normalized remotes enter the store's history and so reach its remote. A credential in a remote URL
  is never stored or printed.

### Limits

- One linked project per repository: a slug and a repository's remotes name one link.
- `mem-project.yaml` is rewritten when a link is written, moved or undone: values are kept, comments are lost.
- Two live links that claim one remote are not merged: the first by slug wins, and `mem projects list` names the clash.

<a id="push-the-history-to-a-remote"></a>

## Sync the history with a remote

Off by default. The store's history stays local until you list the store: put its absolute path on its own line in
`push` in the config folder (see "Default folders"), and give its branch an upstream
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
  project's `.memory/` is outside the store and is not synced; a linked project's memories are in the store and are
  (see "Keep a project's memories in the store").

## Use from a host plugin

A plugin adapter starts the installed CLI and can pin what it needs:

| Variable or command | Meaning |
|---|---|
| `mem protocol` | one JSON line, for example `{"version": "<installed version>", "protocols": [1, 2], "hook_events": ["session-end", "subagent-start"]}`; no store access, no writes; 0.1.0 lacks it. `hook_events` lists the events `mem hook` handles (the two shown are examples). Revision 2 means `mem hook` exists; a plugin runs its own hook for any event not listed |
| `mem hook <event> [--host claude\|codex]` | runs one plugin hook (`<event>` is the plugin's hook name) with the host's JSON on standard input, read for at most 2 s; the host defaults to `$MEM_HOST`, else `claude`. It always exits 0 (2 blocks in Claude Code): an unknown event, a bad `--host` (`--host V` or `--host=V`), bad JSON, a failing handler or a non-zero handler code gives one `memory:` line on stderr, and a failing handler prints nothing on stdout. Output is UTF-8 bytes on every OS. It starts without loading the other commands. The memory plugin's launchers call it: `hooks/run` (POSIX shell) and `hooks/run.cmd` (Windows, no Git Bash needed) |
| `MEM_REQUIRE_PROTOCOL=N` | every entry point exits 78 with one stderr line unless it speaks revision N; unset or empty skips the check |
| `MEM_PLUGIN_ROOT=DIR` | the plugin folder (must hold `hooks/`) for the synthesize skill, diagnostics and hooks; else the source tree, else the folder in `<state dir>/plugin-root` |
| `MEM_TODAY=YYYY-MM-DD` | test-only, honored only with `MEM_TEST_CLOCK=1`: the day the engine reads as today (the suite's clock pin for a `mem` started as a process); otherwise the real date; a bad value exits 2 |
| `MEM_IMPL=python` | the `mem` binary runs the Python engine for every command, also the ported ones (none yet) |

## Development

```sh
uv sync --group dev                       # pinned Ruff and basedpyright, pytest
uv tool install pre-commit && pre-commit install   # once per clone: commit checks lint and types, push runs the suite
uv run pytest tests -q -n auto            # full suite; `-m "not slow"` skips the tests that spawn processes
uv run scripts/affected.py --run          # only the tests your branch changes affect (commits since `origin/main`, uncommitted and untracked files); `--base REF` compares with another branch, `--list` only prints them
uv run ruff check . && uv run ruff format --check .
uv run basedpyright
uv build                                  # sdist, then the wheel from it
```

`scripts/affected.py` selects a test when its static import closure (a test that imports `mem` follows `mem.py`'s imports) contains a changed engine module, plus every test of a changed feature package (the tests that launch `mem` reach the engine through a subprocess). A change to `memory_cli/core/`, `mem.py`, `launcher.py`, `__main__.py`, `scripts/affected.py`, the test infrastructure, `pyproject.toml`, `uv.lock`, `.github/` or any file it cannot map runs the full suite; documentation-only changes run nothing. In CI a pull request runs the selection (the `select tests` job; a job with an empty selection passes with a notice, so required checks never block), while a push to `main`, the nightly run and a manual run run everything. On a pull request `tests/parity` runs only in the `parity` jobs, which split the suite by test file into shards (`PYTEST_SHARD=k/N`, `tests/support/shard.py`: Windows 3, macOS 2, Linux 1; weights and how to refresh them are in that file). Locally: `PYTEST_SHARD=1/3 uv run pytest tests -q -n auto`. The release workflow runs the full suite on Linux, macOS and Windows before it publishes.

**The ratchet.** While the port is unfinished, the `ratchet` jobs run the whole suite as the Rust binary alone (`MEM_IMPL=rust-only`, same OS and shard layout as `parity`, plus `tests/packaging` excluded) and `scripts/ratchet.py` applies one rule: a test that passes on the base branch must still pass on the pull request (the same tests, not the same count; more green is the aim). Failures are expected, so the pytest step never fails the job; the ratchet step does, for a test that was green on the base and fails or is skipped twice here (the regressions are rerun once; a skip counts because a test that passed on the base has no reason to skip), and for a *collection error* (a module that no longer imports, so its tests would silently vanish). A test missing from a run (renamed, deleted, another shard) is not a regression; the summary lists the baseline ids missing from files that did run.

- *Baseline*: only a push to `rust/port` (not `main`) uploads the passing ids per OS and shard (artifacts `ratchet-<OS>-<k>of<N>`, kept 30 days). A pull request takes the newest of the last 10 completed push runs of `ci.yml` on its base branch whose artifacts cover all N shards of its OS (a run with a failing unrelated job still counts; a shard that timed out before publishing makes its run unusable). Any `gh` failure fails the job; only "no such run" (including a pull request whose base is `main`) passes with a `::notice::`.
- *Newly green*: the job summary of the run says `+N newly green, M regressions` and the share of Rust-started tests that passed (`scripts/port_coverage.py` computes it). Locally: `python3 scripts/port_coverage.py OUT.xml... --passing PASSING.txt`, then `python3 scripts/ratchet.py --baseline PASSING.txt --junit OUT.xml`.
- *Port coverage*: the `port-coverage` job (informational, never fails) writes to its job summary a table per OS of the Rust-started tests, how many passed and the %, with the change in points against the newest of the last 10 push runs of the base branch that kept the `port-coverage` artifact (none: `n/a`), then the 15 largest failure groups summed over the OSes, one count column per OS; an OS whose shard set is incomplete shows its counts but no % or change. Each ratchet shard uploads `ratchet-junit.xml` (`port-junit-<OS>-<k>of<N>`, 14 days); a push to `rust/port` keeps the per-OS summaries as `port-coverage` (90 days). A missing OS is a row with a note. Locally: `python3 scripts/port_coverage.py OUT.xml... --json Linux.json`, then `python3 scripts/port_summary.py --current Linux.json [--base BASE.json]` (the OS is the file stem).
- *Flaky test*: add its node id (relative to `tests/`, as in the regressions list) to `tests/ratchet-flaky.txt`, one per line, with a trailing `  # reason` (two spaces before the `#`). Excused ids never count as regressions; remove the line once the test is stable.

The repository carries its own tool configuration (`ruff.toml`, `pyrightconfig.json`, `tests/pytest.ini`, `.pre-commit-config.yaml`), so it works the same nested in an Agent-Skills checkout or on its own. The package is flat (`memory_cli/` at the root) so a fix ports one to one between this repository and the plugin's copy.

## Release

Maintainers. The workflow `.github/workflows/release.yml` builds once, tests that wheel on Linux and macOS (Python 3.12, 3.14, 3.15) and the full suite on Windows (3.12), rehearses an
install on all three, and publishes through PyPI Trusted Publishing (environments `pypi` and `testpypi`; no tokens).

1. Rehearse: set `version` in `pyproject.toml` to a pre-release (`X.Y.ZrcN` or `X.Y.Z.devN`; an index accepts a version
   only once), merge to `main`, then run the workflow from `main` with `workflow_dispatch` (`target: testpypi`).
2. Release: set `version` to `X.Y.Z` and the `CHANGELOG.md` heading to `## [X.Y.Z] - YYYY-MM-DD`; merge to `main`.
3. Tag `vX.Y.Z` on that `main` commit (it must equal the `pyproject.toml` version) and push the tag. After the tests the
   `publish-pypi` job waits for the owner's approval of the `pypi` environment, then publishes. PyPI is reachable only
   from a `v*` tag.

A pull request that touches the workflow, `pyproject.toml` or `tests/packaging/` runs everything except publishing.

## License

MIT, see [LICENSE](LICENSE).
