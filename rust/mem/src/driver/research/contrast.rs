//! Steps 2 to 6 for the depths with a web step (`web_and_verdicts`): which notes go to the web, the web session, the
//! check of its rows against the pages, the verdict session and the apply. Everything that leaves the machine passed
//! the gate (`web_input`) and everything that is applied passed the planner: a row of the web session or of a verdict
//! is a claim to check, never an instruction.

use super::notes::{contrast_notes, without_experience};
use super::report::State;
use super::run::{Context, Flow, Halt, Run};
use super::text::head;
use super::verdict::{self, apply, entry_json, report_json};
use super::web;
use crate::driver::{Step, os};
use mem_core::config::Env;
use mem_core::net::connect::Direct;
use mem_core::net::resolver::Resolver;
use mem_core::platform::interrupt;
use mem_core::platform::resolver::SystemResolver;
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use mem_core::research::{Call, Chosen, Cleared, PageFetcher, Terms, WebReply, check_rows, pdf};
use std::fs;
use std::net::SocketAddr;
use std::path::Path;

/// What the web step needs besides the run: the question the gate cleared, the owner's terms (read once), the notes
/// the owner named, the hosts the owner allows and the environment the page fetch reads.
pub(super) struct Web<'a> {
    pub question: Cleared,
    pub terms: Terms,
    pub contrast: &'a [String],
    pub allow_hosts: &'a [String],
    pub env: &'a Env,
    /// Pages read at most (`PAGES`).
    pub pages: u32,
    pub deep: bool,
}

/// The system's lookup, except that an interrupt ends it: nothing is fetched once one is pending.
struct Unless;

impl Resolver for Unless {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        if interrupt::requested().is_some() {
            return Err("interrupted".to_owned());
        }
        SystemResolver.resolve(host, port)
    }
}

fn write(path: &Path, text: &str) -> Step<()> {
    fs::write(path, text).map_err(os(path))
}

fn text(value: &str) -> PyValue {
    PyValue::Str(value.to_owned())
}

/// `<handle>: <reason>` lines for the report.
fn dropped(pairs: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    pairs
        .into_iter()
        .map(|(handle, reason)| format!("{handle}: {reason}"))
        .collect()
}

/// `check.json`.
fn check_json(checked: &mem_core::research::Checked) -> String {
    let rows = checked
        .dropped()
        .iter()
        .map(|each| {
            PyValue::Dict(vec![
                ("row".to_owned(), each.row.clone()),
                ("reason".to_owned(), text(&each.reason)),
            ])
        })
        .collect();
    let fetched = checked
        .pages()
        .iter()
        .map(|(url, page)| (url.clone(), PyValue::Int(page.chars().count() as i128)))
        .collect();
    web::dumps_ascii(&PyValue::Dict(vec![
        (
            "entries".to_owned(),
            PyValue::List(checked.entries().iter().map(entry_json).collect()),
        ),
        ("dropped".to_owned(), PyValue::List(rows)),
        ("fetched".to_owned(), PyValue::Dict(fetched)),
    ]))
}

/// `{kind} {row[:120]}: {reason}`.
fn row_line(kind: &str, row: &PyValue, reason: &str) -> String {
    format!("{kind} {}: {reason}", head(&row.dumps(Mode::Utf8), 120))
}

/// `web_and_verdicts`: the notes that may leave (step 1), the web session (2), the page checks (3), the verdicts and
/// their application (4).
pub(super) fn step(
    run: &mut Run,
    ctx: &Context,
    question: &str,
    web: &Web,
    state: &mut State,
) -> Flow<()> {
    let input = sendable_input(ctx, web, state);
    write(&run.folder.join("web-input.json"), &web::input_json(&input))?;

    let reply = web::step(run, ctx, &input, web.pages, web.deep)?;
    state.web_ran = true;
    let rows = match reply {
        WebReply::Rows(rows) => rows,
        WebReply::NoRows => {
            state.dropped.push(
                "the web session's reply was not the expected JSON list: no web results".to_owned(),
            );
            return Ok(());
        }
        WebReply::Unreadable(_) => {
            return Err(Halt::Stop(
                "the web session's reply holds JSON this build cannot read".to_owned(),
            ));
        }
    };
    let Some(checked) = check_pages(run, web, &input, &rows, state)? else {
        return Ok(());
    };
    judge_and_apply(run, ctx, question, &input, &checked, state)
}

/// The notes the web session may see: the gate, the true scope and origin of each note, and what it refused.
fn sendable_input(ctx: &Context, web: &Web, state: &mut State) -> mem_core::research::WebInput {
    let own: Vec<String> = state
        .need
        .as_ref()
        .map(|need| need.contrast.clone())
        .unwrap_or_default();
    let (handles, chosen) = if web.contrast.is_empty() {
        // chosen by the memory step, an experience note does not go; named with --contrast, it does
        let (kept, own_experience) = without_experience(&ctx.store, &own);
        state.dropped.extend(
            own_experience
                .into_iter()
                .map(|handle| format!("{handle}: own experience: not sent to the web")),
        );
        (kept, Chosen::ByMemoryStep)
    } else {
        (web.contrast.to_vec(), Chosen::ByOwner)
    };
    let (notes, refused) = contrast_notes(&ctx.store, &handles, chosen);
    state.dropped.extend(dropped(refused));
    let input = mem_core::research::web_input(&web.question, &notes, &web.terms);
    state.dropped.extend(dropped(
        input
            .dropped()
            .iter()
            .map(|each| (each.handle.clone(), each.reason.clone())),
    ));
    state.sent = input
        .items()
        .iter()
        .filter_map(|item| match item {
            mem_core::research::Item::Claim { handle, .. } => Some(handle.clone()),
            mem_core::research::Item::Question { .. } => None,
        })
        .collect();
    input
}

/// The program reads each page itself and keeps the rows whose quote is on it; `None` when no page could be used.
fn check_pages(
    run: &Run,
    web: &Web,
    input: &mem_core::research::WebInput,
    rows: &[PyValue],
    state: &mut State,
) -> Flow<Option<mem_core::research::Checked>> {
    interrupt::check().map_err(|error| interrupted(&error))?;
    let pdf = pdf::locate(web.env);
    let fetcher = PageFetcher::new(
        Call::from_env(web.env, web.allow_hosts),
        pdf.as_ref(),
        &Unless,
        &Direct,
    );
    let checked = check_rows(rows, input, &fetcher, run.until(), web.pages as usize);
    interrupt::check().map_err(|error| interrupted(&error))?;
    state.dropped.extend(
        checked
            .dropped()
            .iter()
            .map(|each| row_line("web row", &each.row, &each.reason)),
    );
    write(&run.folder.join("check.json"), &check_json(&checked))?;
    if checked.entries().is_empty() {
        state.dropped.push("no web page could be used".to_owned());
        return Ok(None);
    }
    Ok(Some(checked))
}

fn interrupted(error: &std::io::Error) -> Halt {
    Halt::from(mem_core::py::PyError::new(
        "KeyboardInterrupt",
        error.to_string(),
    ))
}

/// Step 4: the verdict session, then the verdicts through `Plan::run`.
fn judge_and_apply(
    run: &mut Run,
    ctx: &Context,
    question: &str,
    input: &mem_core::research::WebInput,
    checked: &mem_core::research::Checked,
    state: &mut State,
) -> Flow<()> {
    let verdicts = verdict::step(run, ctx, &verdict::input(question, input, checked))?;
    state.web_answer = match verdicts.get("answer") {
        Some(PyValue::Str(answer)) => answer.clone(),
        _ => String::new(),
    };
    state.judged = true;
    let applied = apply(ctx, &verdicts, checked, input, run.until());
    let (report, unrun) = (applied.report, applied.unrun);
    // also after an interrupt: what was applied before it is the record of what changed
    write(
        &run.folder.join("apply.json"),
        &web::dumps_ascii(&report_json(&report, &unrun)),
    )?;
    // an interrupt during the last command, which had ended well, is seen only here
    if applied.interrupted || interrupt::requested().is_some() {
        return Err(Halt::Interrupted);
    }
    state.dropped.extend(
        report
            .refused
            .iter()
            .map(|each| row_line("verdict row", &each.row, &each.reason)),
    );
    if !report.left_out.is_empty() {
        state.dropped.push(format!(
            "{} more commands were not run: over the limit of {} in one run",
            report.left_out.len(),
            mem_core::research::plan::MAX_COMMANDS
        ));
    }
    if !unrun.is_empty() {
        state.dropped.push(format!(
            "{} commands were not run: the run's time was over",
            unrun.len()
        ));
    }
    state.applied = report.applied;
    state.refused = report.refused;
    state.failed = report.failed;
    Ok(())
}
