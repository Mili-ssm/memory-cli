//! Step 2, the web session (`web_cmd`, `web_events`, `web_prompt`, `web_step`): one Haiku session with only `WebSearch`
//! and `WebFetch`, no store and no plugin, whose prompt holds the question and the claims that passed the gate and
//! nothing else. It answers with rows; a program reads each page itself.

use super::run::{Context, Run};
use super::text::{render, shown};
use crate::driver::Stop;
use crate::driver::session::type_name;
use crate::driver::{Step, os};
use mem_core::headless::{self, Session};
use mem_core::py::json::Mode;
use mem_core::py::json::dump::Layout;
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::research::{Item, WebInput, WebReply, item_ids, parse_web_reply};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const BRIEF: &str = include_str!("../../../../../memory_cli/synthesize/briefs/web-brief.md");
/// What the web session may spend of the budget, at most.
pub(super) const WEB_SHARE: f64 = 0.55;
const PAPERS: &str =
    " Ask for scientific papers too: prefer them to blogs, and give them `source_kind` `paper`.";

/// `web_cmd`: only `WebSearch` and `WebFetch` exist and are allowed; no MCP server, no plugin.
pub(super) fn command(claude: &str, prompt: &str, settings: &Path, max_budget: f64) -> Vec<String> {
    let tools = ["WebSearch", "WebFetch"].map(str::to_owned).to_vec();
    headless::command(&Session {
        claude: claude.to_owned(),
        prompt: prompt.to_owned(),
        model: "haiku".to_owned(),
        settings: settings.to_owned(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: Some(tools.clone()),
        allowed: tools,
        disallowed: Vec::new(),
        max_budget: Some(max_budget),
        agent: None,
    })
}

/// What the web session searched and fetched.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Events {
    pub queries: Vec<String>,
    pub urls: Vec<String>,
}

/// `URL.findall`: every `http(s)://` run of characters up to a white space, a quote, `<`, `>`, `)` or `]`.
fn urls_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let scheme = ["https://", "http://"]
            .into_iter()
            .find(|scheme| rest.starts_with(scheme));
        let run = scheme.map_or(0, |scheme| {
            rest[scheme.len()..]
                .find(|c: char| c.is_whitespace() || "\"'<>)]".contains(c))
                .unwrap_or(rest.len() - scheme.len())
        });
        match scheme {
            Some(scheme) if run > 0 => {
                found.push(rest[..scheme.len() + run].to_owned());
                at += scheme.len() + run;
            }
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    found
}

/// `_result_text`: a text as it is, a list of blocks as the texts of its objects joined by a space.
fn result_text(body: Option<&Value>) -> String {
    match body {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| block.as_object())
            .map(|block| {
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    for value in values {
        if !seen.contains(&value) {
            seen.push(value);
        }
    }
    seen
}

/// `web_events`: the queries, and every URL the tools were given or returned, from the stream of the session.
pub(super) fn events(raw: &str) -> Events {
    let (mut queries, mut urls) = (Vec::new(), Vec::new());
    for line in py::splitlines(raw) {
        let Ok(Value::Object(event)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let content = event
            .get("message")
            .and_then(|message| message.get("content"));
        for part in content.and_then(Value::as_array).into_iter().flatten() {
            match (part.get("type").and_then(Value::as_str), part.as_object()) {
                (Some("tool_use"), Some(part)) => {
                    let given = part.get("input");
                    let query = given
                        .and_then(|given| given.get("query"))
                        .and_then(Value::as_str);
                    if part.get("name").and_then(Value::as_str) == Some("WebSearch")
                        && let Some(query) = query
                    {
                        queries.push(query.to_owned());
                    }
                    if let Some(url) = given
                        .and_then(|given| given.get("url"))
                        .and_then(Value::as_str)
                    {
                        urls.push(url.to_owned());
                    }
                }
                (Some("tool_result"), Some(part)) => {
                    urls.extend(urls_in(&result_text(part.get("content"))));
                }
                _ => {}
            }
        }
    }
    Events {
        queries: unique(queries),
        urls: unique(urls),
    }
}

/// `web_prompt`: the items by their ids, and for `deep` the ask for papers; nothing else of the run goes in.
pub(super) fn prompt(web: &WebInput, pages: u32, deep: bool) -> String {
    let lines: Vec<String> = item_ids(web.items())
        .iter()
        .map(|(id, item)| format!("- {id}: {}", item.text()))
        .collect();
    render(
        BRIEF,
        &[
            ("PAGES", &pages.to_string()),
            ("PAPERS", if deep { PAPERS } else { "" }),
            ("ITEMS", &lines.join("\n")),
        ],
    )
}

fn strings(values: &[String]) -> PyValue {
    PyValue::List(values.iter().cloned().map(PyValue::Str).collect())
}

/// `json.dumps(value, indent=1)` (ASCII only), as the run folder's files are written.
pub(super) fn dumps_ascii(value: &PyValue) -> String {
    mem_core::py::json::dump::dumps_with(value, Mode::Ascii, Layout::indented(1))
}

/// `web-input.json`'s content: what went to the web and the notes that did not.
pub(super) fn input_json(web: &WebInput) -> String {
    let items = web
        .items()
        .iter()
        .map(|item| {
            let mut pairs = vec![(
                "kind".to_owned(),
                PyValue::Str(
                    if matches!(item, Item::Question { .. }) {
                        "question"
                    } else {
                        "claim"
                    }
                    .to_owned(),
                ),
            )];
            if let Item::Claim { handle, .. } = item {
                pairs.push(("handle".to_owned(), PyValue::Str(handle.clone())));
            }
            pairs.push(("text".to_owned(), PyValue::Str(item.text().to_owned())));
            PyValue::Dict(pairs)
        })
        .collect();
    let dropped = web
        .dropped()
        .iter()
        .map(|each| {
            PyValue::Dict(vec![
                ("handle".to_owned(), PyValue::Str(each.handle.clone())),
                ("reason".to_owned(), PyValue::Str(each.reason.clone())),
            ])
        })
        .collect();
    dumps_ascii(&PyValue::Dict(vec![
        ("items".to_owned(), PyValue::List(items)),
        ("dropped".to_owned(), PyValue::List(dropped)),
    ]))
}

fn write(path: &Path, text: &str) -> Step<()> {
    fs::write(path, text).map_err(os(path)).map_err(Stop::from)
}

/// The folder the web session runs in: new, private and named neutrally, in the system's temporary folder, so that no
/// file of the user's home, the state folder or the store sits above it and its name tells the session nothing about
/// the run. It is removed when the value is dropped: at the end of the step, on an error and on an interrupt. On
/// Windows the temporary folder lies inside the user's profile: accepted, the session reads no user file anyway
/// (`CLAUDE_CODE_DISABLE_CLAUDE_MDS`).
fn scratch() -> Step<tempfile::TempDir> {
    let base = std::env::temp_dir();
    tempfile::Builder::new()
        .prefix("session-")
        .tempdir_in(&base)
        .map_err(os(&base))
        .map_err(Stop::from)
}

/// `web_step`: the session, its events and reply kept in the step folder, and the reply as rows.
pub(super) fn step(
    run: &mut Run,
    ctx: &Context,
    web: &WebInput,
    pages: u32,
    deep: bool,
) -> Step<WebReply> {
    let folder: PathBuf = run.step_dir("web")?;
    let scratch = scratch()?;
    let prompt = prompt(web, pages, deep);
    let cmd = command(
        &ctx.claude,
        &prompt,
        &ctx.settings,
        run.gate(Some(WEB_SHARE))?,
    );
    let done = run.session(
        "web",
        &cmd,
        (&folder, scratch.path()),
        &ctx.session_env,
        &prompt,
    )?;
    let seen = events(&done.raw);
    let value = PyValue::Dict(vec![
        ("queries".to_owned(), strings(&seen.queries)),
        ("urls".to_owned(), strings(&seen.urls)),
    ]);
    write(&folder.join("events.json"), &dumps_ascii(&value))?;
    let Value::String(answer) = &done.parsed.answer else {
        return Err(Stop::Failed(PyError::new(
            "TypeError",
            format!("data must be str, not {}", type_name(&done.parsed.answer)),
        )));
    };
    write(&folder.join("reply.txt"), &shown(answer))?;
    run.log(&format!(
        "web: {} searches, {} urls",
        seen.queries.len(),
        seen.urls.len()
    ))?;
    Ok(parse_web_reply(answer))
}

#[cfg(test)]
mod tests {
    use super::{events, urls_in};

    #[test]
    fn urls_are_found_where_the_pattern_finds_them() {
        assert_eq!(
            urls_in("see http://a.b/c?x=1, and (https://d.e/f) 'https://g' https:// http://"),
            ["http://a.b/c?x=1,", "https://d.e/f", "https://g"]
        );
    }

    #[test]
    fn events_are_the_distinct_queries_and_urls_of_the_tools() {
        let raw = [
            r#"{"message": {"content": [{"type": "tool_use", "name": "WebSearch", "input": {"query": "q1", "url": "http://x/1"}}, {"type": "tool_use", "name": "WebFetch", "input": {"query": "no", "url": "http://x/1"}}, 3]}}"#,
            "not json",
            r#"{"message": {"content": [{"type": "tool_result", "content": [{"text": "a http://y/2 b"}, "x", {"text": 1}]}, {"type": "tool_result", "content": "http://z/3)"}]}}"#,
            "[1]",
        ]
        .join("\n");
        let got = events(&raw);
        assert_eq!(got.queries, ["q1"]);
        assert_eq!(got.urls, ["http://x/1", "http://y/2", "http://z/3"]);
    }
}
