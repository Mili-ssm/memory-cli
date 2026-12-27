//! The text `mem session-index` prints (`commands/hooks.py`: `_session_text`, `session_index` and the `_index_*`
//! helpers), without `--hook`: three counts, the rules (the Claude or the Codex wording), the notices and the project's newest
//! memories, cut to 1,500 characters.
//!
//! Reads only. Python also refreshes the project's entry in the registry (`register`) and keeps the day's due-note
//! count. Both writes come back in [`Started`] for the caller to perform ([`Index::writes_registry`] asks for the
//! registry's), so nothing is written before every decision is made. A part that cannot be built is left out, with
//! one line in the text that says so.

use super::project::memories_label;
use super::{DueCache, Notices, Request, Unsupported, notices_with_write, part};
use crate::config::now;
use crate::config::{Env, data_dir, today};
use crate::files::{self, code_points, is_dir, subfolders};
use crate::frontmatter;
use crate::memories::locations::register;
use crate::memories::rules::{self, Start, Stats};
use crate::memories::search::{Folders, marks_at_start};
use crate::memories::{
    Attempts, Budget, Due, Folder, Marks, Memory, PAIR_WORK, PROJECT_DIR, Passes, Scan, Scope,
    due_counts, due_line, load_memories,
};
use crate::platform::sandbox;
use crate::py::{squash, universal_newlines};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::io::Read;
use std::path::{Path, PathBuf};

/// `_INDEX_LIMIT`: the text without the rules block, in characters.
const INDEX_LIMIT: usize = 1500;
/// `_CLAIM_LIMIT`.
const CLAIM_LIMIT: usize = 100;
/// `_is_superseded_file` reads this many characters of a note.
const HEAD_CHARS: usize = 16384;
/// Bytes read at a time while a note's first [`HEAD_CHARS`] characters are not yet decoded: one more character than
/// the head, so that a note of plain text is decoded once.
const CHUNK_BYTES: u64 = HEAD_CHARS as u64 + 1;

const HEAD: &str = "memory: the mem command searches notes and memories (skill: memory).";
const RULES: [&str; 2] = [
    "- Before you act on this project, change something or research a topic: mem search \"<topic in English>\". It returns decisions, constraints and pitfalls recorded earlier that the files do not show.",
    "- To remember: preferences and personal matters -> auto memory; what a later session would need (a decision, constraint, pitfall or finding) -> mem remember, in English, with --global if it holds in any project and names no business; the project's current situation -> both.",
];
const STATUS_LINE: &str = "- Resuming earlier work, or asked where things stand: dispatch memory:memory-status-checker before reading plans or the backlog yourself.";
// Codex has no auto memory and no memory:* subagents (`session/index_rules.py`): its variants of the two lines above.
const RULES_CODEX_LAST: &str = "- To remember: what a later session would need (a decision, constraint, pitfall or finding) -> mem remember, in English, with --global if it holds in any project and names no business; the project's current situation -> mem remember too.";
const STATUS_LINE_CODEX: &str = "- Resuming earlier work, or asked where things stand: read the project's state memories with `mem memories --kind state` before reading plans or the backlog yourself.";

/// The fixed rules text that opens a session when the index gives none (`session/index_rules.py`: `INDEX_RULES` and
/// its status line, or their Codex variants), without the final newline.
#[must_use]
pub fn fixed_rules(codex: bool) -> String {
    let (last, status) = if codex {
        (RULES_CODEX_LAST, STATUS_LINE_CODEX)
    } else {
        (RULES[1], STATUS_LINE)
    };
    [HEAD, RULES[0], last, status].join("\n")
}

/// What a session start is asked from.
pub struct Index<'a> {
    /// The working folder.
    pub cwd: &'a Path,
    pub env: &'a Env,
    /// The store `--root` or the environment names, whether or not it is a folder.
    pub store: Option<&'a Path>,
    /// `--list`: how many of the project's newest memories to list (below zero is none).
    pub limit: i64,
    /// Whether the caller writes the registry change a start makes.
    pub writes_registry: bool,
}

/// `bytes` as Python's text mode reads them: invalid bytes replaced, `\r\n` and `\r` read as `\n`.
fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let text = String::from_utf8_lossy(bytes);
    if !text.contains('\r') {
        return text;
    }
    Cow::Owned(universal_newlines(&text))
}

/// The first `count` characters of `text`.
fn first_chars(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// `_is_superseded_file`: whether the frontmatter of the note at `path` has a `superseded_by:` line. Only the first
/// [`HEAD_CHARS`] characters count, read as Python's text mode reads them: invalid bytes replaced, `\r\n` and `\r`
/// read as `\n`; a file that cannot be opened is not superseded.
fn is_superseded(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    let head: String = loop {
        let before = bytes.len();
        if (&mut file)
            .take(CHUNK_BYTES)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return false;
        }
        // `read_to_end` on a `take` stops only at the limit or at the end of the file
        let eof = ((bytes.len() - before) as u64) < CHUNK_BYTES;
        let text = decode(&bytes);
        // the last character may still change with the next bytes (a split sequence, a `\r` before `\n`)
        if eof || text.chars().count() > HEAD_CHARS {
            break first_chars(&text, HEAD_CHARS).to_owned();
        }
    };
    frontmatter::split(&head).is_some_and(|parts| {
        let block = parts.head();
        block.starts_with("superseded_by:") || block.contains("\nsuperseded_by:")
    })
}

/// `_count_notes`: the notes by file name, those with `superseded_by` in their frontmatter left out.
/// Not `notes::discover`'s `note_files`: Python's `_count_notes` differs from `discover_notes` on purpose.
fn count_notes(store: &Path) -> usize {
    let mut found: Vec<PathBuf> = Vec::new();
    for kind in ["literature", "knowledge"] {
        for (_, folder) in subfolders(&store.join(kind)).unwrap_or_default() {
            found.extend(
                files::glob_suffix(&folder, ".md")
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(name, _)| name != "README.md")
                    .map(|(_, path)| path),
            );
        }
    }
    for (_, folder) in subfolders(&store.join("research")).unwrap_or_default() {
        let readme = folder.join("README.md");
        if std::fs::metadata(&readme).is_ok() {
            found.push(readme);
        }
    }
    found.iter().filter(|path| !is_superseded(path)).count()
}

/// A missing date sorts as `date.min`.
fn created(m: &Memory) -> &str {
    m.created.as_deref().unwrap_or("0001-01-01")
}

/// `observed` is the digits of a positive integer, so the longer one is the larger.
fn observed(m: &Memory) -> (usize, &str) {
    (m.observed.len(), &m.observed)
}

/// Orders the project's live memories: the current situation first, then the most observed, the newest, by handle.
fn newest_first(a: &Memory, b: &Memory) -> Ordering {
    let state = |m: &Memory| m.kind != "state";
    state(a)
        .cmp(&state(b))
        .then_with(|| observed(b).cmp(&observed(a)))
        .then_with(|| created(b).cmp(created(a)))
        .then_with(|| code_points(&a.handle).cmp(code_points(&b.handle)))
}

/// `_index_memory_rows`.
fn memory_rows(mine: &[&Memory]) -> Vec<String> {
    mine.iter()
        .map(|m| {
            let mut claim = squash(&m.claim);
            if claim.chars().count() > CLAIM_LIMIT {
                claim = claim.chars().take(CLAIM_LIMIT).collect::<String>() + "…";
            }
            let created = m.created.as_deref().unwrap_or("undated");
            format!("  m:{} [{}, {created}] {claim}", m.handle, m.kind)
        })
        .collect()
}

/// `_index_fit`: as many rows as fit [`INDEX_LIMIT`] (the rules block does not count), at most `limit`.
fn fit(lines: &[String], extra: &[String], rows: &[String], limit: usize) -> String {
    let mut shown = limit.min(rows.len());
    loop {
        let tail: Option<String> = (shown < rows.len()).then(|| {
            format!(
                "  … and {} more: mem search \"<words>\" --scope memories",
                rows.len() - shown
            )
        });
        let counted = [lines, &rows[..shown], tail.as_slice()].concat().join("\n");
        if counted.chars().count() <= INDEX_LIMIT || shown == 0 {
            return [lines, extra, &rows[..shown], tail.as_slice()]
                .concat()
                .join("\n");
        }
        shown -= 1;
    }
}

/// `_index_lines` and the lines before it: the head, the rules, the status line, the notice and the store's lines.
struct Lines<'a> {
    codex: bool,
    counts: Vec<String>,
    mine: &'a [&'a Memory],
    notice: Option<String>,
    store_due: Vec<String>,
}

impl Lines<'_> {
    fn build(self) -> Vec<String> {
        let mut lines = vec![self.counts.join(" ")];
        lines.push(RULES[0].to_owned());
        lines.push(
            if self.codex {
                RULES_CODEX_LAST
            } else {
                RULES[1]
            }
            .to_owned(),
        );
        if self.mine.iter().any(|m| m.kind == "state") {
            lines.push(
                if self.codex {
                    STATUS_LINE_CODEX
                } else {
                    STATUS_LINE
                }
                .to_owned(),
            );
        }
        lines.extend(self.notice);
        lines.extend(self.store_due);
        lines
    }
}

/// A memory folder that exists and what the loader found in it.
struct Loaded {
    folder: Option<PathBuf>,
    memories: Vec<Memory>,
}

impl Loaded {
    fn as_folder(&self) -> Option<Folder<'_>> {
        self.folder.as_deref().map(|path| Folder {
            path,
            memories: &self.memories,
        })
    }
}

fn readable(m: &Memory, day: &str) -> bool {
    m.is_live(day) && !crate::memories::quarantined(m)
}

/// Where the text reads from, once the notices are built and the project is registered.
struct Places {
    store_dir: Option<PathBuf>,
    project: Loaded,
    global: Loaded,
    notices: Notices,
    registry: Option<register::Planned>,
    due_cache: Option<DueCache>,
}

/// The folders of a start, its notices and the registry check (`_session_text` up to `session_index`), then both
/// folders' memories, the project's marked `from repository` where git tracks them.
fn places(request: &Index<'_>, day: &str) -> Result<Places, Unsupported> {
    let env = request.env;
    let sandboxed = sandbox::active(env);
    let folders = Folders::new(env, sandboxed)?;
    // what cannot be read here is named by the notices, built below from the same reads
    let project = folders.project_root(request.cwd, None).ok().flatten();
    let store_dir = request.store.filter(|s| is_dir(s)).map(Path::to_owned);
    let memories_root = folders.memories_root(store_dir.as_deref()).ok().flatten();
    let (mut found, due_cache) = notices_with_write(&Request {
        cwd: request.cwd,
        env,
        store: request.store,
        today: day,
        now: now(env),
    })?;
    let folder = project
        .as_ref()
        .and_then(|project| folders.reachable_memory_folder(project).ok().flatten());
    let mut left_out = Vec::new();
    let registry = match &project {
        // a sandboxed session writes no registry (`shared.register_project`)
        _ if sandboxed => None,
        Some(project) => {
            let planned = if request.writes_registry {
                register::plan(env, project, day)
            } else {
                register::refresh(env, project, day).map(|()| None)
            };
            part(&mut left_out, "the project registry update", planned)
                .flatten()
                .filter(register::Planned::changes)
        }
        None => None,
    };
    add_lines(&mut found.notice, left_out);
    let global_folder = memories_root.filter(|m| is_dir(m));
    // the global folder loads while this thread loads the project's and asks git which are tracked
    let (global_memories, project_memories) = std::thread::scope(|scope| {
        let global_load = global_folder
            .as_deref()
            .map(|f| scope.spawn(|| load_memories(f, Scope::Global)));
        let mut memories = folder
            .as_deref()
            .map(|f| load_memories(f, Scope::Project))
            .unwrap_or_default();
        if let (Some(project), Some(folder)) = (&project, &folder) {
            // a linked project's folder is the store's: git does not track it as the project's own
            let marks = marks_at_start(project, *folder == project.join(PROJECT_DIR));
            for memory in memories.iter_mut().filter(|m| marks.marks(&m.handle)) {
                memory.mark_repository();
            }
        }
        let global = global_load.map_or_else(Vec::new, |load| {
            load.join().unwrap_or_else(|p| std::panic::resume_unwind(p))
        });
        (global, memories)
    });
    let global = Loaded {
        memories: global_memories,
        folder: global_folder,
    };
    let memories = project_memories;
    Ok(Places {
        store_dir,
        project: Loaded { folder, memories },
        global,
        notices: found,
        registry,
        due_cache,
    })
}

/// `more` after the notice lines.
fn add_lines(notice: &mut Option<String>, more: Vec<String>) {
    for line in more {
        let text = notice.get_or_insert_with(String::new);
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&line);
    }
}

/// The "Curation due" count of both folders (`_index_due_counts`), one pair budget for both.
fn due_of(env: &Env, day: &str, project: &Loaded, global: &Loaded) -> Result<Due, Unsupported> {
    let passes = Passes::read(env)?;
    let marks = Marks::read(env)?;
    let attempts = Attempts::read(data_dir(env).as_deref())?;
    let scan = Scan {
        today: day,
        passes: Some(&passes),
        marks: &marks,
        attempts: &attempts,
    };
    due_counts(
        project.as_folder(),
        global.as_folder(),
        &scan,
        &mut Budget::new(PAIR_WORK),
    )
}

/// `_index_triage_line`.
fn triage_line(global: &[Memory], day: &str) -> Option<String> {
    let waiting = global
        .iter()
        .filter(|m| m.triage == Some("pending") && m.is_live(day))
        .count();
    let (verb, noun) = match waiting {
        0 => return None,
        1 => ("awaits", "lesson"),
        _ => ("await", "lessons"),
    };
    Some(format!(
        "Triage: {waiting} general {noun} {verb} triage (mem curate --global)."
    ))
}

/// A session start's text and the numbers of its rules block (what the hook log records).
pub struct Started {
    pub text: String,
    pub stats: Stats,
    /// The registry write Python makes at this start, for the caller to perform once the text is settled (only
    /// when the request asked for it).
    pub registry: Option<register::Planned>,
    /// The day's due-count cache Python writes on a miss, for the caller to write once the text is settled
    /// ([`DueCache::write`]).
    pub due_cache: Option<DueCache>,
}

/// The text of a session start from `request` (without the final newline `print` adds) and the numbers of its rules
/// block.
///
/// # Errors
/// [`Unsupported`] where the locations cannot be read at all.
pub fn session_start(request: &Index<'_>) -> Result<Started, Unsupported> {
    // the notes are counted while the memories load: the walk and the reads touch other files
    std::thread::scope(|scope| {
        let notes = request
            .store
            .filter(|s| is_dir(s))
            .map(|store| scope.spawn(|| count_notes(store)));
        text_of(request, || {
            notes.map_or(0, |count| {
                count
                    .join()
                    .unwrap_or_else(|p| std::panic::resume_unwind(p))
            })
        })
    })
}

/// `session_start` with the count of the store's notes (asked for only when the store is a folder) given as a call.
fn text_of(request: &Index<'_>, notes: impl FnOnce() -> usize) -> Result<Started, Unsupported> {
    let env = request.env;
    let codex = env.get_exact("MEM_HOST") == Some("codex");
    let day = today(env);
    let found = places(request, &day)?;
    let Places {
        store_dir,
        project,
        global,
        mut notices,
        registry,
        due_cache,
    } = found;
    let mut left_out = Vec::new();
    let due = part(
        &mut left_out,
        "the curation count",
        due_of(env, &day, &project, &global),
    );

    let mut mine: Vec<&Memory> = project
        .memories
        .iter()
        .filter(|m| m.is_live(&day))
        .collect();
    mine.sort_by(|a, b| newest_first(a, b));

    let mut counts = vec![HEAD.to_owned()];
    if store_dir.is_some() {
        counts.push(format!("Store: {} notes.", notes()));
    }
    if global.folder.is_some() {
        let live = global.memories.iter().filter(|m| readable(m, &day)).count();
        counts.push(format!("Global memories: {live}."));
    }
    if !mine.is_empty() {
        counts.push(format!("This project: {}.", memories_label(mine.len())));
    }
    counts.extend(due.iter().flat_map(|due| due_line(due, codex)));
    counts.extend(triage_line(&global.memories, &day));
    let Start {
        lines: extra,
        worse,
        stats,
    } = part(
        &mut left_out,
        "the loaded lessons",
        rules::start(&project.memories, &global.memories, &day, env),
    )
    .unwrap_or_default();
    counts.extend(worse);
    add_lines(&mut notices.notice, left_out);

    let lines = Lines {
        codex,
        counts,
        mine: &mine,
        notice: notices.notice,
        store_due: notices.store_due,
    }
    .build();
    let limit = usize::try_from(request.limit).unwrap_or(0);
    let text = if !mine.is_empty() && limit > 0 {
        fit(&lines, &extra, &memory_rows(&mine), limit)
    } else {
        [lines, extra].concat().join("\n")
    };
    // a file name that is not UTF-8 is held as surrogates, which no text can print
    let printable = |c| match crate::py::json::surrogate_of(c) {
        Some(_) => char::REPLACEMENT_CHARACTER,
        None => c,
    };
    let text = text.chars().map(printable).collect();
    Ok(Started {
        text,
        stats,
        registry,
        due_cache,
    })
}

#[cfg(test)]
mod tests;
