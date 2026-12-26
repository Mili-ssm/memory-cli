//! Step 1, the memory (`search_block`, `read_need`, `memory_step`): `mem search` for the question, a Haiku session that
//! reads the results and writes `need.json`, and at most one more round for the searches that session asks for.

use super::run::{Context, MEMORY_SHARE, Run};
use super::text::{escaped, head, render};
use crate::driver::Stop;
use crate::driver::paths::permission_rule;
use crate::driver::{Step, os};
use mem_core::headless::{self, Session};
use mem_core::memories::tokenize;
use mem_core::py::{self, repr};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const BRIEF: &str = include_str!("../../../../../memory_cli/synthesize/briefs/memory-brief.md");
/// Extra searches the memory session may ask for.
const SEARCHES: usize = 3;
/// Results per `mem search`.
const SEARCH_LIMIT: &str = "5";
/// `mem show` calls per run.
const SHOWN: usize = 6;
const SHOW_CHARS: usize = 1500;
const RESULT_CHARS: usize = 8000;
/// The memory session runs once, and once more when it asks for searches.
const ROUNDS: usize = 2;
const FIRST_RULE: &str = "up to three short searches (plain words, no quotes or operators) for what the results lack, each run once on its own, after which you read the added results; an empty list when the results are enough";
const LAST_RULE: &str = "an empty list: no further search is made";

/// `need.json` as a run reads it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Need {
    pub answer: String,
    pub covers: bool,
    pub more_searches: Vec<String>,
    pub contrast: Vec<String>,
}

/// `mem_text`: what `mem` printed, or the one line that says it failed; control characters escaped.
fn mem_text(ctx: &Context, args: &[&str]) -> Step<String> {
    let done = ctx.mem().call(args)?;
    let text = if done.code == 0 {
        done.stdout
    } else {
        let said = if done.stderr.is_empty() {
            &done.stdout
        } else {
            &done.stderr
        };
        format!("(mem {} failed: {})", args[0], head(py::strip(said), 200))
    };
    Ok(escaped(py::strip(&text)))
}

/// `RESULT_LINE.findall`: the handle of each `knowledge/<folder>/<handle>.md<TAB>` line of a search's output.
fn result_handles(found: &str) -> Vec<&str> {
    found
        .split('\n')
        .filter_map(|line| {
            let path = line.split_once('\t')?.0.strip_prefix("knowledge/")?;
            let name = path.rsplit('/').next()?.strip_suffix(".md")?;
            (!name.is_empty()).then_some(name)
        })
        .collect()
}

/// `search_block`: `mem search` for one query (one argument, no shell) and `mem show` for its first knowledge results.
fn search_block(ctx: &Context, query: &str, shown: &mut HashSet<String>) -> Step<String> {
    let found = mem_text(
        ctx,
        &[
            "search",
            "--all-notes",
            "--limit",
            SEARCH_LIMIT,
            "--",
            query,
        ],
    )?;
    let results = head(&found, RESULT_CHARS);
    let mut block = vec![
        format!("## search: {query}"),
        if results.is_empty() {
            "(no results)".to_owned()
        } else {
            results
        },
    ];
    for handle in result_handles(&found) {
        if shown.len() >= SHOWN {
            break;
        }
        if !shown.insert(handle.to_owned()) {
            continue;
        }
        let text = mem_text(ctx, &["show", handle, "--section", "conclusion"])?;
        let text = head(&text, SHOW_CHARS);
        block.push(format!("## show: {handle}"));
        block.push(if text.is_empty() {
            "(nothing)".to_owned()
        } else {
            text
        });
    }
    Ok(block.join("\n") + "\n")
}

/// `_search_texts`: the distinct, searchable queries of `more_searches`: whitespace collapsed, at most 200 characters.
fn search_texts(value: Option<&Value>) -> Vec<String> {
    let mut searches: Vec<String> = Vec::new();
    for item in value.and_then(Value::as_array).into_iter().flatten() {
        let text = item
            .as_str()
            .map_or_else(String::new, |each| head(&py::squash(each), 200));
        if !text.is_empty() && !tokenize(&text).is_empty() && !searches.contains(&text) {
            searches.push(text);
        }
    }
    searches
}

/// `read_need`: `need.json` as a [`Need`]; else why not. Text that Python reads and `serde_json` does not (`NaN`, a
/// lone surrogate, nesting past 128) is read as no valid file: the run stops, it does not go on.
fn read_need(path: &Path) -> Result<Need, String> {
    let data = fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| serde_json::from_str::<Value>(&py::universal_newlines(&text)).ok())
        .ok_or("the memory session wrote no valid need.json")?;
    let (Some(answer), Some(covers)) = (
        data.get("answer").and_then(Value::as_str),
        data.get("covers").and_then(Value::as_bool),
    ) else {
        return Err("need.json lacks an answer or a covers flag".to_owned());
    };
    let mut more_searches = search_texts(data.get("more_searches"));
    more_searches.truncate(SEARCHES);
    let contrast = data
        .get("contrast")
        .and_then(Value::as_array)
        .map(|handles| {
            handles
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(Need {
        answer: answer.to_owned(),
        covers,
        more_searches,
        contrast,
    })
}

/// `file_cmd`: a session of the memory or verdict step. Only Read, Write and Edit exist and the rules allow them inside
/// `work` only; no shell, no web.
pub(super) fn file_cmd(ctx: &Context, prompt: &str, work: &Path, max_budget: f64) -> Vec<String> {
    headless::command(&Session {
        claude: ctx.claude.clone(),
        prompt: prompt.to_owned(),
        model: "haiku".to_owned(),
        settings: ctx.settings.clone(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: Some(["Read", "Write", "Edit"].map(str::to_owned).to_vec()),
        allowed: ["Read", "Write", "Edit"]
            .map(|tool| permission_rule(tool, work))
            .to_vec(),
        disallowed: Vec::new(),
        max_budget: Some(max_budget),
        agent: None,
    })
}

fn write(path: &Path, text: &str) -> Step<()> {
    fs::write(path, text).map_err(os(path)).map_err(Stop::from)
}

/// `memory_step`.
pub(super) fn step(run: &mut Run, ctx: &Context, question: &str) -> Step<Need> {
    let mut shown = HashSet::new();
    let mut text = search_block(ctx, question, &mut shown)?;
    let mut need = None;
    for number in 1..=ROUNDS {
        let name = format!("memory-{number}");
        let folder = run.step_dir(&name)?;
        let work = folder.join("work");
        write(&work.join("results.txt"), &text)?;
        let rule = if number == 1 { FIRST_RULE } else { LAST_RULE };
        let (results, wanted) = (work.join("results.txt"), work.join("need.json"));
        let prompt = render(
            BRIEF,
            &[
                ("QUESTION", question),
                ("RESULTS_FILE", &results.to_string_lossy()),
                ("NEED_FILE", &wanted.to_string_lossy()),
                ("SEARCH_RULE", rule),
            ],
        );
        let cmd = file_cmd(ctx, &prompt, &work, run.gate(Some(MEMORY_SHARE))?);
        run.session(&name, &cmd, (&folder, &work), &ctx.session_env, &prompt)?;
        let read = read_need(&wanted).map_err(Stop::Refused)?;
        let more = read.more_searches.clone();
        need = Some(read);
        if number == ROUNDS || more.is_empty() {
            break;
        }
        for query in more {
            text.push('\n');
            text.push_str(&search_block(ctx, &query, &mut shown)?);
        }
    }
    let need = need.ok_or_else(|| Stop::Refused(String::new()))?;
    let handles: Vec<String> = need.contrast.iter().map(|each| repr(each)).collect();
    run.log(&format!(
        "memory: covers={} contrast=[{}]",
        crate::driver::session::python_bool(need.covers),
        handles.join(", ")
    ))?;
    Ok(need)
}

#[cfg(test)]
mod tests {
    use super::{Context, file_cmd, read_need, result_handles, search_texts};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn a_file_session_has_no_shell_and_no_web() {
        let work = std::env::temp_dir().join("w");
        let ctx = Context {
            claude: "claude".to_owned(),
            store: work.clone(),
            session_env: HashMap::new(),
            child_env: HashMap::new(),
            mem: work.join("mem"),
            settings: work.join("s.json"),
        };
        let cmd = file_cmd(&ctx, "prompt", &work, 0.2);
        let tools = cmd
            .iter()
            .position(|arg| arg == "--tools")
            .expect("--tools");
        assert_eq!(cmd[tools + 1], "Read,Write,Edit");
        assert!(
            !cmd.iter()
                .any(|arg| arg.starts_with("Bash") || arg.starts_with("Web"))
        );
    }

    #[test]
    fn a_result_line_gives_the_handle_of_its_knowledge_note() {
        let found = "knowledge/a/b/alpha.md\tx\nnotes/other.md\ty\nknowledge/c/.md\tz\nknowledge/d/beta.md.md\tq\nknowledge/e/gamma.md no tab";
        assert_eq!(result_handles(found), ["alpha", "beta.md"]);
    }

    #[test]
    fn searches_are_squashed_cut_distinct_and_need_a_word() {
        let value = json!(["  a   b ", "a b", "?!", 3, "", "x".repeat(300)]);
        let got = search_texts(Some(&value));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], "a b");
        assert_eq!(got[1].chars().count(), 200);
        assert_eq!(search_texts(Some(&json!("a"))).len(), 0);
    }

    #[test]
    fn a_need_file_that_is_missing_or_of_a_wrong_shape_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("need.json");
        assert_eq!(
            read_need(&path).unwrap_err(),
            "the memory session wrote no valid need.json"
        );
        for (text, why) in [
            ("{", "the memory session wrote no valid need.json"),
            ("[]", "need.json lacks an answer or a covers flag"),
            (
                r#"{"answer": "x", "covers": 1}"#,
                "need.json lacks an answer or a covers flag",
            ),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(read_need(&path).unwrap_err(), why, "{text}");
        }
        std::fs::write(
            &path,
            r#"{"answer": "x", "covers": true, "contrast": ["a", 1], "more_searches": "no"}"#,
        )
        .unwrap();
        let need = read_need(&path).unwrap();
        assert_eq!(
            (need.contrast, need.more_searches.len()),
            (vec!["a".to_owned()], 0)
        );
    }
}
