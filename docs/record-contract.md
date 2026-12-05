# Record contract: frontmatter of memories, notes and syntheses

**Conclusion.** Three record kinds share one frame (`core.frontmatter`) and differ in loader, emitter and write path. The Python behavior below is the contract a port must reproduce byte for byte, quirks included; none of it is fixed here. The executable form is `tests/parity/` (corpus generator `corpus.py`, round-trip tests `test_roundtrip.py`). Sources are cited as `module.function`, never by line.

## 1. Shared frame: `core.frontmatter`

| Item | Rule |
|---|---|
| Block | `---` on the first line (optional BOM before it), then lines, closed by the first later `---` line; trailing spaces/tabs after the closing fence allowed (`frontmatter._BLOCK`) |
| Line endings | `\n` or `\r\n` accepted; the closing fence may end the text with no newline |
| `split(text)` | `Parts(bom, eol, inner, close, body)`; None when there is no block (an unclosed block is none too) |
| `Parts.head` | `inner` with CRLF turned to LF; what every loader parses |
| `Parts.lines` | `head` split on `\n` without the last empty item; `[]` for an empty block |
| `join(head, body, like=parts)` | Keeps BOM, the opening fence's `eol` and the closing fence as stored; when `lines` equal `like.lines` the stored `inner` comes back, so an unchanged head is byte-identical |
| `join` without `like` | Plain LF, closing `---\n`, no BOM |
| `join` fence rule | A body after a closing fence with no newline gets the opening `eol` added |
| Non-preserving | `join` re-emits every head line with the opening fence's `eol` once `lines` differ from `like.lines`: a CRLF file edited by line stays CRLF, a file with mixed endings turns uniform |

## 2. Loaders

| Loader | Used by | Resolvers | Notes |
|---|---|---|---|
| `yaml_load.safe_load` (`CSafeLoader` when present, else `SafeLoader`) | memories (`memories.parse._split`, `memories.write.update`, `memories.merge3`), syntheses (`syntheses.document._meta_of`, `syntheses.edit._check_topics`) | Full YAML 1.1: bare `yes/no/on/off/true/false` are bools, `2026-11-07` is a `date`, `2026-11-07T10:00:00` a `datetime` | The C parser accepts a tab after a colon |
| `notes.note.HubLoader` (`load_yaml`) | notes (`notes.note.split_frontmatter`), `topics.yaml`, `commands.edit` | Same table minus `tag:yaml.org,2002:timestamp` and `tag:yaml.org,2002:bool`: bare dates and `yes/no/on/off/true/false` stay strings | Raises `ConstructorError` on a duplicate mapping key; the class table is a copy, never `SafeLoader`'s |

Consequence: the same bare `no` is `False` in a memory and `"no"` in a note; a bare date is a `date` in a memory or synthesis and a `str` in a note. The note rule `_date` accepts only strings, so a bare date in a note is valid there.

`notes.note.split_frontmatter` first removes a BOM and turns every CRLF into LF in the whole text (`notes.note._read_text` does the same on file reads, UTF-8 only), then requires `---\n` at offset 0. Notes therefore read CRLF/BOM files like LF files; a writer that starts from `_read_text` text writes LF without BOM, while `common._set_field` on raw text keeps both (section 4).

## 2a. YAML quoting rules of `safe_dump` (every emitter below)

Verified by `tests/parity/test_roundtrip.py` (`PLAIN`, `SINGLE_QUOTED`, `DOUBLE_QUOTED`), options `allow_unicode=True`, `width=10**6` (or `inf`). A string is quoted when plain YAML would read it back as something else.

| Quoting | When | Examples |
|---|---|---|
| Plain | none of the cases below; `:` or `#` with no space beside it, `?` first, a quote character inside, a year-month, unicode | `a:b`, `a#b`, `?a`, `it's`, `say "x"`, `2026-11`, `1.5.0`, `café ✓` |
| Single quotes | date-like (`YYYY-MM-DD`), bool/null words (`yes no on off true null ~`), numbers (`1234`, `1.5`, `0x1f`, `1_000`, `12:30`), a leading indicator (`- # @ * & ! % | > [ { = <<`), `: ` or ` #` inside, empty, padded with spaces, a quote at the start (the embedded `'` is doubled), a multi-line string | `'2026-11-07'`, `'yes'`, `'a: b'`, `''`, `'  pad'` |
| Double quotes | the string needs an escape: tab, control characters | `"a\tb"`, `"\a"` |
| Multi-line | a string with a newline is single-quoted and folded over several lines even at huge width | why `common._set_field` cannot take one (section 4.2) |
| Unicode | written as is with `allow_unicode=True`; without it non-ASCII is escaped in double quotes (`"caf\xE9"`) | |

## 3. Memories

Disk: `<memories folder>/<slug>.md`, global scope in the store's `memories/` (`memories.model.GLOBAL_DIR`), project scope in `<repo>/.memory/` (`PROJECT_DIR`). Slug: `memories.model.slug_of(claim)` (NFKD ASCII, first 8 `[a-z0-9]+` words joined by `-`, at most 60 characters, `memory` when empty); a taken name gets `-2`, `-3`, … (`memories.write._write_new`, exclusive create). The file name is the handle; a file read larger than `MAX_FILE_BYTES` (1 MiB) is an error record.

### 3.1 Fields (`memories.parse`, `memories.model`)

"Read" is the lenient reader (`memories.parse._parse`): a bad optional value reads as absent; only the first four fields below make the record an error (`Memory.error` = `<ErrorName>: <first line>`).

| Field | Type | Required | Values / default | Read when bad |
|---|---|---|---|---|
| `kind` | str | yes | `KINDS`: decision, constraint, pitfall, lesson, finding, document, state | error `unknown kind` |
| `claim` | str | yes | non-blank; stripped on read | error `claim is missing` |
| `observed` | int ≥ 1 | no (default 1) | bool rejected | error |
| `status` | str | no (default `active`) | `STATUSES`: active, refuted, superseded, forgotten | error `unknown status` |
| `created` | date | no | ISO `YYYY-MM-DD`; a `datetime` or a non-date type is a `FieldTypeError`; a bad ISO string a `ValueError` | error |
| `valid_until` | date | no | same as `created` | error |
| `valid_until_set` | str | no | only `manual` | error `unknown valid_until_set` |
| `context` | str | no | any string | error `context must be a string` |
| `sources` | list[str] | no (default `[]`) | falsy value reads as `[]` | error |
| `origin` | str | no | `ORIGINS`: web, pipeline, transcript | absent |
| `reach` | str | no | `REACHES`: project, general | absent |
| `weight` | str | no | `WEIGHTS`: light, medium, strong | absent |
| `short` | str | no | one line, non-blank, trimmed, ≤ 120 chars (`valid_short`) | absent |
| `short_by` | str | no | only `model` | absent |
| `topic` | str | no | `valid_topic`: ≤ 24 chars, one or two `[a-z0-9-]` words, not `other` | absent |
| `triage` | str | no | `TRIAGES`: pending | absent |
| `triage_reason` | str | no | one line ≤ 200 chars; read only while `triage` is `pending` | absent |
| `load` | str | no | `index`, or `no` (bare `no` read as `False` counts as `no`) | absent |
| `promote` | str | no | `no` (or `False`), `done` | absent |
| `superseded_by`, `general` | str | no | `superseded_by` is `str()`-ed when truthy; `general` must be non-blank str | absent |
| `moved_to`, `moved_from` | str | no | non-blank str, form `<project path>/m:<handle>` | absent |
| `distinct_from` | list | no | items `str()`-ed; non-list reads as `[]` | `[]` |
| `log` | list[str] | no | entries `<date> session <id> <outcome>` (`sightings.case`); invalid entries dropped, file order kept | `[]` |
| `versions` | list[str] | no | entries `<date> <short form>` (`sightings._version`); invalid dropped, sorted by the first 10 characters | `[]` |
| `last_observed`, `refuted`, `reviewed`, `reworded`, `reword_failed`, `owner_confirmed`, `released`, `moved_on` | date | no | as `created`, but any error reads as absent (`memories.parse._lenient_date`) | absent |
| unknown keys | any | no | ignored by the reader, kept by `write.update`, dropped by `_render` (a new file has none) | |

Body: everything after the closing fence line, as stored (`Memory.body`).

**Error texts.** An error record must agree with the port on status and field; the wording of a Python-raised message is contract only where it is version-stable. The text of a bad ISO date (`datetime.date.fromisoformat`) differs between Python 3.12 and 3.15, and a YAML failure carries PyYAML's wording, so `tests/parity/test_load_records.py` compares both only as "an error of that kind" (the Rust loader mirrors 3.12).

### 3.2 Writers

| Writer | Emitter | Result |
|---|---|---|
| `memories.write.write_memory` → `_write_new` → `_render` | `yaml.safe_dump(meta, sort_keys=False, allow_unicode=True, default_flow_style=False, width=10**6)` then `frontmatter.join(head, body)` | New file, LF, written with `newline="\n"`, exclusive create |
| `memories.write.update` (also `observe`, `add_case`, `add_sighting`) | the same `safe_dump` options on the loaded mapping, `frontmatter.join(head, body, frontmatter.split(text))`, `safe_io.replace_file` | Rewrite of the whole head |
| `memories.merge3._render_text` | the same options; `---\n` + head + `---\n` + body, LF | Merge driver output, order from `_dump` |
| `commands.sources._union_topics` (`mem import`) | per added topic, `safe_dump({id: entry}, default_flow_style=True, width=10**6, allow_unicode=True)` stripped, outer braces removed: one `id: {flow entry}` line each, appended to the destination `topics.yaml` | Not a record; read back with `HubLoader` |
| `memories.project_move`, `memories.project_links.link_text` | `safe_dump(..., sort_keys=False, allow_unicode=True, width=10**6)` (block style by default) | Other YAML files (`mem-project.yaml`), not records |

**Field order on write (`_render`).** `kind`, `claim`, then each of `_RENDER_ORDER` whose value is truthy, in this order: `created`, `observed`, `status`, `context`, `valid_until`, `valid_until_set`, `sources`, `origin`, `reach`, `weight`, `owner_confirmed`, `triage`, `triage_reason`, `released`, `general`, `short`, `short_by`, `topic`, `load`, `log`, `versions`, `reviewed`, `reworded`, `reword_failed`. `observed` and `status` are always written. Dates are written as ISO strings, which `safe_dump` quotes (`created: '2026-12-05'`); lists are block lists. `_render` writes no `last_observed`, `distinct_from`, `promote`, `refuted`, `superseded_by`, `moved_*`: only `update` adds those (appended last, in the order of the keyword arguments). `_render` is the writer of a new file and of nothing else: a file that `update` has touched does not re-render to its bytes.

**`write_memory` rules.** Check order: outcome, short, topic, kind, `valid_until_set`, origin, reach, weight, claim non-blank, a `finding`/`document` needs a source. The claim is stripped; the body gets one final newline unless empty; `valid_until` defaults to `lifetimes.end(kind, today)` unless `valid_until_set=manual`; `origin=transcript` derives `valid_until`, `released`, `triage` from `sightings.standing_changes`; an `outcome` adds a log entry per session source; `short` adds `versions: ['<today> <short>']`. Two or more project keys among the sightings add edge entries (`parents.edge_entries`; not in a sandbox).

**`update` rules.** A value `None` removes the key; a `date` becomes its ISO string; the key `body` replaces the body; a new `short` rebuilds `versions` (same-day entry replaced). If both `valid_until_set` and `valid_until` are present, the mark is moved to directly after `valid_until`.

### 3.3 Non-preserving rewrites (all pinned in `test_roundtrip.py`)

| Input | After `update` |
|---|---|
| bare `load: no`, `promote: no`, `short_by: on` | `load: false`, `promote: false`, `short_by: true` (SafeLoader bools) |
| YAML comments | dropped |
| blank lines inside the head | dropped |
| folded plain scalar over several lines | one line (width `10**6`) |
| flow list `sources: [a, b]` | block list |
| double-quoted scalar | single-quoted when the text allows (`'He said: "go" # not a comment'`) |
| `valid_until_set` before `valid_until` | moved after it |
| unknown keys, nested mappings | kept in place, written in block style |
| bare date `created: 2026-11-17` | stays bare (a `date` object dumps bare); a string date written by the engine stays quoted |
| BOM, CRLF, closing fence with trailing spaces or no newline, key order | kept (`frontmatter.join(... like=)`) |
| empty block `---\n---` | reads as an error record; `update` raises `FieldTypeError` (a `ValueError`) and writes nothing |
| duplicate keys | last wins at read (SafeLoader); the rewrite writes the key once |

A rewrite is a fixpoint after the first one for every corpus file.

## 4. Notes (literature, knowledge, research)

Disk (`notes.note._note_files`, hidden paths skipped): `literature/<domain>/<year>-<first author slug>-<slug>.md`, `knowledge/<domain>/<slug>.md`, `research/<yyyy-mm>-<slug>/README.md`; `README.md` in literature/knowledge are generated indexes (`notes.index.apply_index`), research folders hold untyped notes below `notes/`. `<domain>` is the root topic of the first topic (`topics.yaml`). Handle: file stem; for research the folder name (`notes.note._handle`).

### 4.1 Fields (`notes.fields.SCHEMAS`, in this order = `new` write order)

Strict validators run on write (`commands.edit._note_ordered_fields`) and in `mem check` (reading is lenient: `Note.meta` is any value, `Note.error` holds FrontmatterError text). All fields are required except those in `OPTIONAL_FIELDS` (`part_of`, `part_of_hash`, `superseded_by`, `distinct_from`, `disputed`), which are written only when given. Dates are strings `YYYY-MM-DD` (`_date`) or `YYYY-MM` (`_month`), not `date` objects; a bare date is a string under HubLoader.

| Kind | Field | Type / values |
|---|---|---|
| literature | `title` | non-blank str |
| | `authors` | non-empty list of non-blank str (`new` splits `--author` on commas) |
| | `year` | int, not bool |
| | `kind` | paper, book, article, web, talk, repo, dataset |
| | `level` | `LEVELS`: basic, beginner, intermediate, advanced, expert, niche |
| | `url` | str starting `http://` or `https://` |
| | `topics` | list[str] (ids from `topics.yaml`, plus every ancestor) |
| | `added` | date string (`new` sets today) |
| | `superseded_by` | non-blank str, optional |
| | `distinct_from` | list of non-blank str, optional |
| knowledge | `claim` | non-blank str |
| | `topics` | list[str] |
| | `confidence` | high, medium, low |
| | `level` | `LEVELS` |
| | `origin` | literature, research, experience |
| | `updated` | date string (`new` sets today) |
| | `part_of` | `<synthesis handle>#<section handle>` (`[a-z0-9]+(-[a-z0-9]+)*#…`), optional |
| | `part_of_hash` | 10 hex characters, `u:` prefix for a per-note fingerprint, optional |
| | `superseded_by`, `distinct_from` | as literature, optional |
| | `disputed` | non-empty list of mappings with exactly `date`, `fact`, `source` (http/https), `quote`, optional |
| research | `title`, `question` | non-blank str |
| | `status` | idea, active, paused, done, abandoned (`new` sets `idea`) |
| | `started` | `YYYY-MM` string (`new` sets the current month) |
| | `topics` | list[str] |
| | `superseded_by`, `distinct_from` | as literature, optional |

An unknown field makes `new` fail (`unexpected fields`); a hand-written note may carry any key (the reader ignores it, `_set_field` keeps it).

### 4.2 Writers

| Writer | Emitter | Result |
|---|---|---|
| `commands.edit.new_note` → `_dump_frontmatter` | `yaml.safe_dump(data, sort_keys=False, allow_unicode=True, default_flow_style=None, width=float("inf"))` then `frontmatter.join(dumped, "")` + template or given body | New file through `safe_io.replace_file`, LF. `default_flow_style=None` writes a collection of scalars in flow style (`topics: [llm, ml]`, `authors: [Vaswani, Shazeer]`) and one that holds a mapping in block style (`disputed:` entries); empty list `[]`; dates and `yes/no` strings are quoted |
| `commands.common._set_field(text, key, value)` | `safe_dump(value, allow_unicode=True, default_flow_style=True, width=inf)` first output line only, as `key: <line>`; a line-level edit of the stored text | Replaces the `key:` line and its continuation lines (`^(\s\|- )`) in place, else appends last; `None` removes the key; every other byte stays (BOM, CRLF, comments, fence). Raises `ValueError` without frontmatter |
| `commands.edit._set_part_of` | hand-built `part_of: <json.dumps(value)>` and `part_of_hash: <json.dumps(value)>` | Removes lines matching `part_of(_hash)?:`, appends both last: double-quoted, `ensure_ascii` escapes |
| `commands.edit` update paths (`updated`, `topics`, `claim`, `disputed`, `superseded_by`, …) | `_set_field` | In place; `updated` is written as `'YYYY-MM-DD'` (safe_dump quotes the string) |

Values `_set_field` writes: scalars as `safe_dump` renders them (`'yes'`, `'2026-12-06'`, `5`, `true`), lists in flow style on one line (`['yes', '2026-01-01']`, `[{date: '2026-12-01', fact: 'a: b'}]`). Note: a quoted scalar that `safe_dump` folds over several lines (a string holding `\n`) is cut to its first line, which leaves a broken file (`z: 'line1`). Callers validate single-line text before; the port must not rely on this and should reject such values.

### 4.3 Reading and rewrite behavior

| Case | Behavior |
|---|---|
| BOM, CRLF | `split_frontmatter`/`_read_text` normalize to LF; the frontmatter loads the same; writers that go through `_set_field` on raw `_read_text` text lose CRLF/BOM, those on bytes keep them (`common._set_field` itself keeps both when given them) |
| Duplicate key | `FrontmatterError: invalid YAML in frontmatter: found duplicate key 'claim'` (line from the mark); `_set_field` still edits such a file |
| Empty block | `meta` is `None` (no error); `_set_field` adds the field |
| Missing/unclosed block | `FrontmatterError` (`missing frontmatter block…` / `not closed with '---'`) |
| Comments, key order, flow style, quote style | untouched by `_set_field`; `new_note` writes none |
| Bare `yes/no/on/off` and dates | strings (HubLoader), never rewritten by `_set_field` unless the key is the target |
| `edit._lf` (synthesis attach paths) | refuses a note that has `\r` |

## 5. Syntheses

Disk: `<store>/syntheses/<handle>.md`; handle = file stem, `[a-z0-9]+(-[a-z0-9]+)*` (`document._HANDLE`). The file must start with a frontmatter block and its first `## ` heading must be `## Summary`; `## ` headings in code fences are ignored (`document._scan`); section handle = `section_handle(heading)`.

### 5.1 Fields (`syntheses.document`, loaded with `safe_load`)

| Field | Type | Required | Read |
|---|---|---|---|
| `title` | str | yes | non-blank, stripped on read (`_meta_title`) |
| `topics` | list[str] | yes | `_meta_topics`; `[]` allowed |
| `created` | date or str | yes | bare date → `date.isoformat()`; str kept as is; `datetime` or other type rejected (`_meta_date`) |
| `updated` | date or str | yes | same |
| unknown keys | any | no | ignored, kept by the line-level edits |

Any problem makes `load_one` return a Synthesis with `error = "<ErrorName>: <first line>"` (a synthesis with only a frontmatter block, no summary, is one).

### 5.2 Writers

| Writer | Emitter | Result |
|---|---|---|
| `syntheses.edit.render_new` + `create` | `yaml.safe_dump({title, topics, created, updated}, sort_keys=False, allow_unicode=True, default_flow_style=None, width=10**6)` substituted into the template's `{frontmatter}` slot (`templates/synthesis.md`: `---`, slot, `---`, blank line, `## Summary`, blank line, `{summary}`); `created` and `updated` are today's ISO string, so quoted; the summary is `_clean`ed (CRLF to LF, outer newlines stripped) | LF file with one final newline, exclusive create, `newline="\n"` |
| `syntheses.edit._bump` (`bumped`, used by every section edit) | regex `^updated:[ \t]*[^\r\n]*(?=\r?$)` on the frontmatter text only, first match, replaced by the hand-built `updated: '<ISO>'` (single quotes, always) | Everything else byte-identical, CR kept; no `updated:` line means no change |
| `syntheses.edit.with_topics` | `safe_dump(list(topics), allow_unicode=True, default_flow_style=True, width=10**6)` first line as `topics: <flow list>`; replaces the `topics` line and its continuation lines, then `_bump`, then `_check_topics` (re-reads with `safe_load` and requires the same list) | Refuses a synthesis that has an error, no frontmatter, `\r` in the frontmatter (`has CRLF line ends: convert it to LF first`) or no `topics` field |
| `syntheses.project._frontmatter` | `safe_dump({title: name.capitalize(), created, updated}, sort_keys=False, allow_unicode=True, width=10**6)` (block style) | Project syntheses (`.memory/…`), not store syntheses |
| Section edits (`add_section`, `edit_section`, `renamed_section`, `without_section`) | text edits on the lines split on `\n` only, then `_bump` | Keep CR at line ends, BOM and the frontmatter bytes except the `updated` value |

Quirks: `render_new` does not strip the title (the reader does, so a title with outer spaces never re-renders to itself); `_bump` always writes `'YYYY-MM-DD'` by hand and leaves `created` as stored (a bare `created: 2026-11-07` stays bare); `with_topics` drops a comment on the `topics:` line.

## 6. Hand-built and special lines

| Name | Writes | Details |
|---|---|---|
| `common._set_field` | `<key>: <flow value>` | section 4.2; first line of the flow dump |
| `edit._set_part_of` | `part_of: "<v>"`, `part_of_hash: "<v>"` | `json.dumps`, appended last, replaces both |
| `synthesis_edit._bump` | `updated: '<ISO>'` | single-quoted by hand |
| `synthesis_edit.with_topics` | `topics: [a, b]` | flow dump first line |
| Memory `log`, `versions` entries | `<date> session <id> <outcome>`, `<date> <short>` | strings inside a block list, quoted by `safe_dump` when needed |

## 7. Lenient read, strict write

| Aspect | Memories | Notes | Syntheses |
|---|---|---|---|
| Read | Lenient: one broken file becomes an error record; optional bad values read as absent | Lenient: error recorded in `Note.error`; `mem check` reports problems | Lenient: `Synthesis.error`; all sections lost |
| Write validation | `write_memory` checks every option before writing; `update` checks nothing (a value of any type is dumped) | `new_note` validates every field and name; `_set_field` checks nothing | `render_new` checks nothing; `create` checks the slug; section edits check sections and sources |
| Writes preserve | head rewritten whole (comments, blank lines, folding lost) | line-level edit, all other bytes | line-level edit, all other bytes |

## 8. Parity corpus and round-trip definition

`tests/parity/corpus.py` (`build(root)`; `python -m tests.parity.corpus OUT_DIR`) builds a deterministic store (dates `2026-12-05`, update day `2026-12-06`; invented content): `tests/fixtures/valid`, notes via `commands.edit.new_note`, syntheses via `render_new` + `create`, memories via `write_memory` plus `update`/`observe`/`add_case`, and hand-written `edge-*` files (CRLF, BOM, unicode, date-likes, `yes/no/on`, long lines, quotes, colons, `#`, empty frontmatter, unknown keys, closing fence without newline, comments, duplicate keys). `classify(root)` tells a file's origin: `fixture`, `edge`, `updated`, `written`.

| Check | Definition |
|---|---|
| (a) engine-written | load with the kind's loader, re-render with the emitter that wrote it: memories `memories.parse._parse` + `memories.write._render`; notes `notes.note.split_frontmatter` + `commands.edit._dump_frontmatter` + body; syntheses `document.load_one` + `render_new` (+ `bumped` when `updated` differs from `created`). Bytes equal the file |
| (b) hand-written | `frontmatter.split` then `join(parts.lines, parts.body, like=parts)` equals the file; one engine rewrite (memory `write.update`, note `common._set_field(…, "updated", …)`, synthesis `bumped`) is a fixpoint; the first result of each known quirk is pinned |
| Determinism | two builds are byte-identical |

Host independence: `build` uses no clock (dates are constants; `datetime.date.today` appears only in CLI handlers the corpus does not call) and no randomness. `write_memory` reads `os.environ` only in `parents.edge_entries` (transcript sightings naming two project keys), so `build` sets `MEM_SANDBOX=1` while writing memories and restores it; `test_build_does_not_depend_on_the_host_environment` checks it.

Not covered by (a): files that `update` changed (`updated-*` memories: fixpoint only), notes rewritten by `_set_field`, syntheses after section edits (no round-trip emitter, the edit functions are the writers), `topics.yaml`, project files.

## 9. Rust writer (`mem_core::yaml::dump`)

The Rust port writes records with `libyaml-safer` plus a small representer (`rust/mem-core/src/yaml/emit.rs`; Task 6b of the Rust port plan). **Contract: semantic parity, not byte parity** (owner, 2026-12-05). For every value the engine writes:

1. PyYAML's Safe and Hub loaders read from the Rust text the value they read from `yaml.safe_dump`'s text;
2. writing what was written gives the same bytes (no git churn);
3. block style, no needless quoting, Unicode kept, no line folding (width `10**6`).

Layouts are the `default_flow_style` of the call sites in § 3.2, § 4.2, § 5.2 and § 6: `Block` (`False`: memories, `mem-project.yaml`), `LeafFlow` (`None`: notes, syntheses), `Flow` (`True`: `mem import` topics). Quoting follows § 2a: a string is plain unless the loader's resolver table (`yaml::scalar`) would read it as another type. Floats follow `represent_float`; a date is written bare.

Accepted divergences from `yaml.safe_dump` (pinned by golden tests in `emit.rs` and `tests/parity/test_yaml_emit.py`; the corpus is byte-identical to PyYAML today):

| Case | PyYAML | Rust |
|---|---|---|
| Characters beyond the BMP (emoji) | double-quoted with `\U0001F600` | kept as they are |
| NEL, LS, PS (U+0085, U+2028, U+2029) | single-quoted, read back changed | `"\N"`, `"\L"`, `"\P"`, read back exactly |
| Empty-string key | `? ''` then `: v` | `'': v` |
| Key holding CR | `"\r": v` | `? "\r"` then `: v` |
| Datetime | `!!timestamp '...'` in flow | refused: the engine writes dates only |

`tests/parity/test_yaml_emit.py` runs the three criteria on the corpus and on generated records through the hidden `mem __yaml-dump --style A|B|C` (canonical JSON on stdin, the format of `mem __yaml-load`). Byte equality with PyYAML is pinned for every corpus record and for float-only records (floats follow `repr`); it is not pinned for generated text, where the rows above (astral characters above all) differ by design. U+00A0, U+3000, U+FEFF, U+007F and CR are written exactly as PyYAML does.
