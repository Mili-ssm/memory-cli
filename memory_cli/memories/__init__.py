"""Memories: the record model, parsing and writing, matching, terms, locations, sightings, rules and fingerprints.

`children`: the registered projects inside a project's root that have a memory folder (registry lookup, no walk)
`fingerprints`: lookups of the digest: fingerprints, stored heading or line of a lesson
`journal`: curation log: record text before an action, and undo
`lifetimes`: lifetimes in days per kind: built-in table, store, user and project settings files
`locations`: git roots, project registry, memories folders, project key
`matching`: term matching, containment, related records, duplicate and refuting pairs
`merge3`: three-way merge of one memory file (text in, text out; None for a conflict)
`model`: the `Memory` record, its vocabularies, one-line checks, `short_problems`
`move`: `mem move`: copies a project memory to its parent or a child project and marks the source as moved
`parents`: the folders above a project that hold a `.memory/`, nearest first (resolution only)
`parse`: a Markdown file with YAML frontmatter becomes a `Memory`
`project_file`: `mem-project.yaml`, its name and the bounded read of a file that comes from a repository
`project_links`: link identity of a store project: normalized remotes, slugs, the `link:` key of `mem-project.yaml`
`project_move`: moves a project's files between `.memory/` and its store folder: copy, compare, delete, per-file clash rules
`relatives`: the session start lines that name a project's parents and children with their counts
`records`: facade re-exporting names as `records.<name>`; no logic
`rules`: which lessons load as rules at session start, order, text
`sightings`: sightings, cases and versions of a memory
`stages`: the live, cold or forgotten stage of a memory, computed when it is read
`terms`: forbidden terms, secret patterns, global-scope checks
`visible`: the memories visible from a folder in one order: project, parents nearest first, global; holders in parents and children
`write`: render a memory file, new memories, field updates

A base layer like `core`: imports stdlib, `core` and `memories` only (never `notes`).
"""
