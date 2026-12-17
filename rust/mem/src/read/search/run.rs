//! The flow of `commands/read.py::cmd_search` for the flags the native path serves: what each query prints, in
//! which order, and the usage entry it logs. Every line goes into an event list; nothing is written here.

use super::{Options, Where};
use crate::cli::OrDefer;
use mem_core::config::{self, Env};
use mem_core::memories::Deferral;
use mem_core::memories::search::{
    Bases, Loaded, Marks, Other, Request, Shown, handle_line, load, marks_of, memory_line,
    other_projects, shown_error, shown_path,
};
use mem_core::memories::{Memory, is_stopword, tokenize};
use mem_core::notes::{
    Corpus, Detail, Filters, Hit, HitOptions, Library, Note, SectionHit, Stop, format_hit_with,
    short_handles, split_by_cutoff,
};
use mem_core::platform::sandbox;
use mem_core::usage::Json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The label prefix of a memory scope that is another project asked for by name.
const OTHER_PROJECT: &str = "project: ";

/// Memories shown per scope unless `--scope memories --limit N` raises it.
pub(super) const MEMORY_CAP: usize = 3;
/// Sole-holder terms a cut-off line names before `+K more`.
const SOLE_HOLDERS: usize = 3;
/// Fewer hits than this makes a search look for more.
const SPARSE_HITS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stream {
    Out,
    Err,
}

/// What a finished search has to write, in order, and the usage entries to append afterwards.
pub(super) struct Done {
    pub(super) events: Vec<(Stream, String)>,
    pub(super) log: Vec<Vec<(&'static str, Json)>>,
    pub(super) code: i32,
}

/// The lines of a run, stdout and stderr interleaved as Python prints them.
#[derive(Default)]
struct Sink {
    events: Vec<(Stream, String)>,
}

impl Sink {
    fn out(&mut self, line: &str) {
        self.events.push((Stream::Out, format!("{line}\n")));
    }

    fn err(&mut self, line: &str) {
        self.events.push((Stream::Err, format!("{line}\n")));
    }
}

/// `shlex.quote`: the word as a POSIX shell reads it back.
fn shell_quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if word.is_empty() {
        "''".to_owned()
    } else if word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

/// `common.counted`: `1 note`, `2 notes`.
fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `_scope_kind`: `project`, `parent`, `child` or `global` for a printed scope label.
fn scope_kind(label: &str) -> &'static str {
    if label.starts_with("parent:") {
        "parent"
    } else if label.starts_with("child:") {
        "child"
    } else if label == "global" {
        "global"
    } else {
        "project"
    }
}

/// `hits[offset:offset + limit]`.
fn page<'a>(hits: &[Hit<'a>], offset: usize, limit: usize) -> Vec<Hit<'a>> {
    let start = offset.min(hits.len());
    hits[start..offset.saturating_add(limit).min(hits.len())].to_vec()
}

/// The note filters of the call with `kind_of_note` as the type to read.
fn note_filters<'a>(options: &'a Options, kind_of_note: Option<&'a str>) -> Filters<'a> {
    Filters {
        kind_of_note,
        topic: options.filter("topic"),
        kind: options.filter("kind"),
        status: options.filter("status"),
        confidence: options.filter("confidence"),
        level: options.filter("level"),
        superseded: options.superseded,
    }
}

/// The ranking of one query: the notes above the cut-off, those it hides, the notes linked to the first.
struct Ranked<'a> {
    kept: Vec<Hit<'a>>,
    hidden: Vec<Hit<'a>>,
    linked: Vec<(&'a Note, f64)>,
}

struct Search<'a> {
    options: &'a Options,
    /// `None` for a memories-only search with no store folder.
    root: Option<&'a Path>,
    today: String,
    corpus: Option<&'a Corpus>,
    loaded: Option<&'a Loaded>,
    /// The syntheses a `--deep` search lists.
    library: Option<&'a Library>,
    names: HashMap<String, String>,
    env: &'a Env,
    sink: Sink,
    log: Vec<Vec<(&'static str, Json)>>,
    full: Full,
    /// What git tracks, per parent or child project that printed a hit.
    marks: HashMap<PathBuf, Marks>,
}

/// The notes of every type, built the first time a sparse search looks for more (`_SearchContext.full_corpus`).
enum Full {
    Unbuilt,
    /// The build failed the way Python catches (`_deeper_hit` answers no).
    Failed,
    Built(Corpus),
}

/// A memory hit of one query: the handle line's scope kind and the handle.
type Printed = (String, &'static str);

impl Search<'_> {
    /// `_print_more_memories`.
    fn more_memories(&mut self, query: &str, label: &str, (shown, more): (usize, usize)) {
        if more == 0 {
            return;
        }
        let options = self.options;
        let mut flags = vec![
            "--scope".to_owned(),
            "memories".to_owned(),
            "--limit".to_owned(),
            (shown + more).to_string(),
        ];
        if options.all_memories {
            flags.push("--all-memories".to_owned());
        }
        if options.children {
            flags.push("--children".to_owned());
        }
        if options.all_projects {
            flags.push("--all-projects".to_owned());
        }
        for name in &options.projects {
            flags.push("--project".to_owned());
            flags.push(name.clone());
        }
        let words: Vec<String> = ["mem", "search"]
            .iter()
            .map(|w| (*w).to_owned())
            .chain(flags)
            .chain(["--".to_owned(), query.to_owned()])
            .map(|w| shell_quote(&w))
            .collect();
        let noun = if more == 1 { "memory" } else { "memories" };
        let line = format!(
            "-- {more} more {noun} match in {label}; show them with: {}",
            words.join(" ")
        );
        if options.detail == Detail::Paths {
            self.sink.err(&line);
        } else {
            self.sink.out(&line);
        }
    }

    /// Whether Python marks this record of a parent or child project `from repository`. `Err` when it cannot tell.
    fn repository_mark(&mut self, memory: &Memory) -> Result<bool, ()> {
        let folder = memory.path.as_deref().and_then(Path::parent).ok_or(())?;
        let in_repository = folder
            .file_name()
            .is_some_and(|n| n == mem_core::memories::PROJECT_DIR);
        let project = folder.parent().ok_or(())?;
        let marks = self
            .marks
            .entry(project.to_owned())
            .or_insert_with(|| marks_of(project, in_repository));
        Ok(marks.marks(&memory.handle))
    }

    /// `_search_memory_hits`: prints the memories matching `query` (their handles after the notes in `paths`
    /// detail) and returns what was printed. `Err` for a record Python would mark `from repository`.
    fn memory_hits(
        &mut self,
        query: &str,
        after_notes: &mut Vec<String>,
    ) -> Result<(Vec<Printed>, bool), ()> {
        let (Some(loaded), options) = (self.loaded, self.options) else {
            return Ok((Vec::new(), false));
        };
        let tokens = tokenize(query);
        let shown = Shown {
            cap: options
                .asked_limit
                .filter(|_| options.scope == Where::Memories)
                .unwrap_or(MEMORY_CAP),
            all_memories: options.all_memories,
        };
        let scopes = loaded.hits(&tokens, &self.today, shown, (self.env, self.root));
        let mut printed = Vec::new();
        let mut from_others = false;
        let mut forgotten = 0;
        for scope in scopes {
            forgotten += scope.forgotten;
            if scope.hits.is_empty() {
                continue;
            }
            let kind = scope_kind(scope.label);
            let mut marked = Vec::with_capacity(scope.hits.len());
            for memory in &scope.hits {
                // the marks are those of a parent or child project's repository
                let is_other = kind == "parent"
                    || kind == "child"
                    || loaded
                        .parents_asked
                        .iter()
                        .any(|label| label == scope.label);
                marked.push(is_other && self.repository_mark(memory)?);
            }
            if options.detail == Detail::Paths {
                let lines: Vec<String> = scope
                    .hits
                    .iter()
                    .zip(&marked)
                    .map(|(m, repository)| handle_line(m, *repository))
                    .collect();
                after_notes.push(lines.join("\n"));
            } else {
                self.sink.out(&format!("-- memories ({}) --", scope.label));
                let lines: Vec<String> = scope
                    .hits
                    .iter()
                    .zip(&marked)
                    .map(|(m, repository)| {
                        memory_line(m, &self.today, scope.forget_after, *repository)
                    })
                    .collect();
                self.sink.out(&lines.join("\n"));
            }
            self.more_memories(query, scope.label, (scope.hits.len(), scope.more));
            if scope.label.starts_with(OTHER_PROJECT) {
                from_others = true;
            } else {
                printed.extend(scope.hits.iter().map(|m| (format!("m:{}", m.handle), kind)));
            }
        }
        if forgotten > 0 && options.detail != Detail::Paths {
            let noun = if forgotten == 1 {
                "memory matches"
            } else {
                "memories match"
            };
            self.sink
                .out(&format!("{forgotten} forgotten {noun}: add --all-memories"));
        }
        Ok((printed, from_others))
    }

    fn print_notes(
        &mut self,
        hits: &[(&Note, f64)],
        terms: &[String],
        weights: &BTreeMap<String, f64>,
    ) {
        for (note, score) in hits {
            let name = self.names.get(&note.rel).map(String::as_str);
            let shown = HitOptions {
                score: Some(*score),
                terms,
                weights: Some(weights),
                name,
            };
            let lines = format_hit_with(note, self.options.detail, &shown);
            self.sink.out(&lines.join("\n"));
        }
    }

    /// `-- syntheses (extended versions) --` and the section lines of one query.
    fn print_sections(&mut self, sections: &[SectionHit]) {
        if sections.is_empty() {
            return;
        }
        self.sink.out("-- syntheses (extended versions) --");
        for hit in sections {
            self.sink.out(&format!(
                "s:{}#{}\t{}: {}",
                hit.handle, hit.section, hit.title, hit.heading
            ));
        }
    }

    /// `_deeper_hit`: whether a `--deep` search would print more note lines than the default one did.
    /// `Err` when the notes of every type cannot be read the way the first build could.
    fn deeper_hit(&mut self, query: &str, printed: usize) -> Result<bool, ()> {
        let Some(root) = self.root else {
            return Ok(false);
        };
        if matches!(self.full, Full::Unbuilt) {
            self.full = match Corpus::build(root, &note_filters(self.options, None)) {
                Ok((corpus, warnings)) => {
                    for warning in &warnings {
                        self.sink.err(warning);
                    }
                    Full::Built(corpus)
                }
                Err(Stop::Message(_)) => Full::Failed,
                Err(Stop::Unsupported) => return Err(()),
            };
        }
        let Full::Built(full) = &self.full else {
            return Ok(false);
        };
        let ranked = full.rank(query, full.notes.len()).len();
        let (offset, limit) = (self.options.offset, self.options.limit);
        Ok(ranked
            .min(offset.saturating_add(limit))
            .saturating_sub(offset)
            > printed)
    }

    /// `_page_footer`.
    fn page_footer(&mut self, shown: usize, total: usize) {
        let offset = self.options.offset;
        if shown > 0 && offset + shown < total {
            self.sink.err(&format!(
                "-- {}-{} of {total}; next: --offset {} --",
                offset + 1,
                offset + shown,
                offset + shown
            ));
        } else if shown == 0 && offset > 0 {
            self.sink.err(&format!(
                "-- offset {offset} is past the {total} matches --"
            ));
        }
    }

    /// `_cutoff_notices`: the query terms no note holds, and what the cut-off hides.
    fn cutoff_notices(&mut self, corpus: &Corpus, query: &str, hidden: &[Hit<'_>]) {
        let mut terms: Vec<String> = Vec::new();
        for token in tokenize(query) {
            if !is_stopword(&token) && !terms.contains(&token) {
                terms.push(token);
            }
        }
        let held = corpus.holders(&terms);
        let missing: Vec<&str> = terms
            .iter()
            .filter(|t| held[*t].is_empty())
            .map(String::as_str)
            .collect();
        if !missing.is_empty() && missing.len() < terms.len() {
            self.sink
                .err(&format!("-- no note holds: {} --", missing.join(", ")));
        }
        if hidden.is_empty() {
            return;
        }
        let mut parts = vec![format!(
            "{} hidden",
            counted(hidden.len(), "lower-scoring note")
        )];
        let hidden_rels: HashSet<&str> = hidden.iter().map(|h| h.note.rel.as_str()).collect();
        let sole: Vec<String> = terms
            .iter()
            .filter_map(|term| match held[term].as_slice() {
                [only] if hidden_rels.contains(only.rel.as_str()) => {
                    let name = self.names.get(&only.rel).unwrap_or(&only.rel);
                    Some(format!("only note with \"{term}\": {name}"))
                }
                _ => None,
            })
            .collect();
        parts.extend(sole.iter().take(SOLE_HOLDERS).cloned());
        if sole.len() > SOLE_HOLDERS {
            parts.push(format!("+{} more", sole.len() - SOLE_HOLDERS));
        }
        parts.push("show: --all-notes".to_owned());
        self.sink.err(&format!("-- {} --", parts.join("; ")));
    }

    /// `_search_log`: the entry of one query.
    fn log_entry(
        &self,
        query: &str,
        (result, linked): (&[Hit<'_>], &[(&Note, f64)]),
        printed: &[Printed],
        sections: &[SectionHit],
    ) -> Vec<(&'static str, Json)> {
        let options = self.options;
        let strings = |items: Vec<String>| Json::List(items.into_iter().map(Json::Str).collect());
        let count_of = |kind: &str| printed.iter().filter(|(_, k)| *k == kind).count();
        let filters: Vec<(String, Json)> = options
            .filters
            .iter()
            .filter_map(|(name, value)| Some(((*name).to_owned(), Json::Str(value.clone()?))))
            .collect();
        let mut entry = vec![
            ("cmd", Json::Str("search".into())),
            ("query", Json::Str(query.to_owned())),
            (
                "limit",
                Json::Int(i64::try_from(options.limit).unwrap_or(i64::MAX)),
            ),
            ("detail", Json::Str(options.detail_name.clone())),
            ("filters", Json::Obj(filters)),
            (
                "results",
                strings(result.iter().map(|h| h.note.rel.clone()).collect()),
            ),
            (
                "parents",
                Json::Int(i64::try_from(count_of("parent")).unwrap_or(i64::MAX)),
            ),
        ];
        if options.links {
            entry.push(("links", Json::Bool(true)));
            entry.push((
                "linked",
                strings(linked.iter().map(|(n, _)| n.rel.clone()).collect()),
            ));
        }
        if !printed.is_empty() {
            entry.push((
                "memories",
                strings(printed.iter().map(|(h, _)| h.clone()).collect()),
            ));
            entry.push((
                "scopes",
                strings(printed.iter().map(|(_, k)| (*k).to_owned()).collect()),
            ));
        }
        if !options.projects.is_empty() || options.all_projects {
            entry.push((
                "projects",
                Json::Int(i64::try_from(self.other_scopes()).unwrap_or(i64::MAX)),
            ));
        }
        if !sections.is_empty() {
            entry.push((
                "syntheses",
                strings(
                    sections
                        .iter()
                        .map(|s| format!("s:{}#{}", s.handle, s.section))
                        .collect(),
                ),
            ));
        }
        if options.deep {
            entry.push(("deep", Json::Bool(true)));
        }
        if options.children {
            entry.push((
                "children",
                Json::Int(i64::try_from(count_of("child")).unwrap_or(i64::MAX)),
            ));
        }
        entry
    }

    /// `len(ctx.other_memories)`: the projects asked for whose memories were read.
    fn other_scopes(&self) -> usize {
        self.loaded.map_or(0, |loaded| {
            loaded
                .scopes
                .iter()
                .filter(|held| held.label.starts_with(OTHER_PROJECT))
                .count()
        })
    }

    /// `_search_one`: one query. `Ok(true)` when a `--deep` search would show more (`more` carries earlier ones).
    fn one(&mut self, query: &str, ranked: &Ranked<'_>, more: bool) -> Result<bool, ()> {
        let options = self.options;
        let (offset, limit) = (options.offset, options.limit);
        let result = page(&ranked.kept, offset, limit);
        if options.also {
            self.sink.out(&format!("== {query} =="));
        }
        let mut after_notes = Vec::new();
        let (printed, from_others) = self.memory_hits(query, &mut after_notes)?;
        let found = !printed.is_empty() || from_others;
        let with_notes = options.scope != Where::Memories;
        if with_notes && found && !result.is_empty() && options.detail != Detail::Paths {
            self.sink.out("-- notes --");
        }
        if result.is_empty() && !found && offset == 0 {
            self.sink.err("no matches");
        }
        let sections = self
            .library
            .map_or_else(Vec::new, |library| library.matching(&tokenize(query)));
        let terms = tokenize(query);
        let weights = self
            .corpus
            .map_or_else(BTreeMap::new, |c| c.term_idf(&terms));
        let main: Vec<(&Note, f64)> = result.iter().map(|h| (h.note, h.score)).collect();
        self.print_notes(&main, &terms, &weights);
        if !ranked.linked.is_empty() && options.detail != Detail::Paths {
            self.sink.out("-- linked to the results above --");
        }
        self.print_notes(&ranked.linked, &terms, &weights);
        self.print_sections(&sections);
        if !after_notes.is_empty() {
            self.sink.out(&after_notes.join("\n"));
        }
        let total = ranked.kept.len() + ranked.hidden.len();
        let matched = total
            .min(offset.saturating_add(limit))
            .saturating_sub(offset);
        let mut more = more;
        if options.filter("type").is_none()
            && !options.deep
            && with_notes
            && matched < SPARSE_HITS
            && !more
        {
            more = self.deeper_hit(query, matched)?;
        }
        if !options.also && with_notes {
            self.page_footer(result.len(), ranked.kept.len());
        }
        let entry = self.log_entry(query, (&result, &ranked.linked), &printed, &sections);
        self.log.push(entry);
        Ok(more)
    }
}

/// `_search_rank` for one query: its notes above the cut-off (all with `--all-notes`), those the cut-off hides, and
/// the notes linked to the first. Links are scored from the full ranking but never name a hidden note.
fn rank_query<'a>(
    options: &Options,
    corpus: Option<&'a Corpus>,
    root: Option<&Path>,
    query: &str,
) -> Ranked<'a> {
    let (Some(corpus), Some(root)) = (corpus, root) else {
        return Ranked {
            kept: Vec::new(),
            hidden: Vec::new(),
            linked: Vec::new(),
        };
    };
    let full = corpus.rank(query, corpus.notes.len());
    let (kept, hidden) = if options.all_notes {
        (full.clone(), Vec::new())
    } else {
        let (kept, hidden) = split_by_cutoff(&full);
        (kept.to_vec(), hidden.to_vec())
    };
    let linked = if options.links {
        let hidden_rels: HashSet<&str> = hidden.iter().map(|h| h.note.rel.as_str()).collect();
        corpus.linked_notes(root, &full, options.limit, &hidden_rels)
    } else {
        Vec::new()
    };
    Ranked {
        kept,
        hidden,
        linked,
    }
}

/// The memory lists a search sees, or `None` when Python must answer: a case `load` leaves to it, a parent or child
/// dropped for size or time (Python words those lines).
fn load_lists(
    options: &Options,
    others: &[Other],
    root: Option<&Path>,
    env: &Env,
) -> Option<Loaded> {
    let cwd = std::env::current_dir().ok();
    let request = Request {
        cwd: cwd.as_deref(),
        env,
        sandboxed: sandbox::active(env),
        store: root,
        children: options.children,
        exclude: &HashSet::new(),
        others,
        clock: Instant::now,
    };
    let loaded = load(&request).ok()?;
    loaded.dropped.is_empty().then_some(loaded)
}

/// `mem: skipped <path>: <error>` for each memory file that could not be read. A hand-over when `shown_path` cannot be
/// told the folders Python reads from the process, or for a YAML error the port cannot word as PyYAML does (an error
/// libyaml does not vouch for, see `mem_core::yaml::pyyaml_error`): byte-exact when PyYAML refuses the file too and
/// only its wording differs, unported for a tag PyYAML builds and this port refuses (`!!set`, `!!omap`, ...).
fn skipped_lines(loaded: &Loaded, env: &Env) -> Result<Vec<String>, Deferral> {
    if loaded.skipped.is_empty() {
        return Ok(Vec::new());
    }
    // an error with a PyYAML class (`ParserError: ...`) is worded already; `YAMLError:` is the port's own text
    let yaml_errors = || {
        loaded
            .skipped
            .iter()
            .filter(|(_, e)| e.starts_with("YAMLError:"))
    };
    let builds = |e: &str| {
        ["!!set", "!!omap", "!!pairs", "!!binary"]
            .iter()
            .any(|t| e.contains(t))
    };
    if yaml_errors().any(|(_, e)| builds(e)) {
        return crate::cli::unported("a memory file with a YAML tag PyYAML builds");
    }
    if yaml_errors().next().is_some() {
        return crate::cli::byte_exact("a skipped memory file whose YAML error PyYAML words");
    }
    // `shown_path` reads the store as `resolve_store(None, environ)`: `--root` is not seen there
    let store = config::resolve_store(None, env)
        .ok()
        .or_unported(UNANSWERED)?;
    let home = config::expand_user("~", env).ok().or_unported(UNANSWERED)?;
    let bases = Bases {
        project: loaded.project.as_deref(),
        store: store.as_deref(),
        home: Some(&home),
    };
    Ok(loaded
        .skipped
        .iter()
        .map(|(path, error)| {
            format!(
                "mem: skipped {}: {}",
                shown_path(path, &bases),
                shown_error(error)
            )
        })
        .collect())
}

/// The reason of a hand-over the search names no narrower one for.
const UNANSWERED: &str = "a search this port does not answer";

/// The other projects asked for. Python resolves them before it reads anything: a refusal there is its to word.
fn asked_projects(options: &Options, env: &Env) -> Result<Vec<Other>, Deferral> {
    if options.projects.is_empty() && !options.all_projects {
        return Ok(Vec::new());
    }
    if sandbox::active(env) {
        return crate::cli::byte_exact(
            "a project scope in a sandboxed session, which Python refuses",
        );
    }
    let cwd = std::env::current_dir().ok();
    other_projects(
        (env, sandbox::active(env)),
        cwd.as_deref(),
        (&options.projects, options.all_projects),
    )
    .ok()
    .or_unported(
        "a project asked for by name that Python resolves or words (unregistered, a parent, a doubled registry entry)",
    )
}

/// Runs the search; `Err` when Python must answer it.
pub(super) fn execute(options: &Options, root: Option<&Path>, env: &Env) -> Result<Done, Deferral> {
    let with_notes = options.scope != Where::Memories;
    let mut sink = Sink::default();
    let others = asked_projects(options, env)?;
    // `--type` set, or `--deep`: every type counts (`--type` names one); else knowledge notes only
    let default_type = (options.filter("type").is_none() && !options.deep).then_some("knowledge");
    let corpus = if with_notes {
        let root = root.or_unported(UNANSWERED)?;
        let filters = note_filters(options, options.filter("type").or(default_type));
        match Corpus::build(root, &filters) {
            Ok((corpus, warnings)) => {
                for warning in &warnings {
                    sink.err(warning);
                }
                Some(corpus)
            }
            Err(Stop::Message(message)) => {
                sink.err(&format!("mem: cannot search: {message}"));
                return Ok(Done {
                    events: sink.events,
                    log: Vec::new(),
                    code: 1,
                });
            }
            Err(Stop::Unsupported) => return crate::cli::unported(UNANSWERED),
        }
    } else {
        None
    };
    let narrowed = options.filters.iter().any(|(_, value)| value.is_some());
    // memories stay out of any narrowed or paged note listing
    let loaded = if options.scope != Where::Notes && options.offset == 0 && !narrowed {
        Some(load_lists(options, &others, root, env).or_unported(UNANSWERED)?)
    } else {
        None
    };
    // like memories, syntheses stay out of any narrowed, paged or path-only listing
    let library = match (root, options.deep) {
        (Some(root), true)
            if options.scope == Where::All
                && options.offset == 0
                && !narrowed
                && options.detail != Detail::Paths =>
        {
            match Library::load(root) {
                Ok(library) => Some(library),
                Err(_) => return crate::cli::unported(UNANSWERED),
            }
        }
        _ => None,
    };
    for line in match loaded.as_ref() {
        Some(loaded) => skipped_lines(loaded, env)?,
        None => Vec::new(),
    } {
        sink.err(&line);
    }
    let mut search = Search {
        options,
        root,
        today: config::today(env),
        corpus: corpus.as_ref(),
        loaded: loaded.as_ref(),
        library: library.as_ref(),
        names: if let (true, Some(root)) = (options.handles && with_notes, root) {
            short_handles(root)
        } else {
            HashMap::new()
        },
        env,
        sink,
        log: Vec::new(),
        full: Full::Unbuilt,
        marks: HashMap::new(),
    };
    let mut more = false;
    for query in &options.queries {
        let ranked = rank_query(options, corpus.as_ref(), root, query);
        more = search
            .one(query, &ranked, more)
            .ok()
            .or_unported(UNANSWERED)?;
        if let Some(corpus) = corpus.as_ref() {
            search.cutoff_notices(corpus, query, &ranked.hidden);
        }
    }
    if more {
        search
            .sink
            .err("mem: more in sources and syntheses: repeat with --deep.");
    }
    Ok(Done {
        events: search.sink.events,
        log: search.log,
        code: 0,
    })
}
