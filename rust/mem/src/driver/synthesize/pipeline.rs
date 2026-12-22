//! What every model session of a run shares (`pipeline.py`): the briefs, the tools and folders a session may use, and
//! the session itself.

use crate::driver::mem_child::Mem;
use crate::driver::paths::permission_rule;
use crate::driver::session::type_name;
use crate::driver::{Step, os, session};
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{is_file, resolve};
use mem_core::headless::{self, Parsed, Session};
use mem_core::memories::GLOBAL_DIR;
use mem_core::py::{self, PyError};
use mem_core::synthesize::summary::{Session as Kept, Summary, summary};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const NOT_GIVEN: &str = "(not given)";
/// Effort of every Haiku checker and fixer.
pub(super) const CHEAP: &str = "high";
const SESSION_TIMEOUT: Duration = Duration::from_mins(25);
const CHECKER: &str = include_str!("../../../../../memory_cli/synthesize/briefs/checker-brief.md");
const FIXER: &str = include_str!("../../../../../memory_cli/synthesize/briefs/fixer-brief.md");
const BACKFILL: &str =
    include_str!("../../../../../memory_cli/synthesize/briefs/backfill-brief.md");

/// The `mem` subcommands a background session may run, one `Bash(mem <sub>*)` rule each (`MEM_ALLOWED`).
const MEM_ALLOWED: [&str; 12] = [
    "curate",
    "show",
    "memories",
    "search",
    "rules --unread",
    "find",
    "check",
    "synthesis list",
    "synthesis new",
    "synthesis add",
    "synthesis append",
    "synthesis edit",
];

/// Everything one run's sessions and `mem` calls need.
pub(super) struct Context {
    pub claude: String,
    pub store: PathBuf,
    /// The environment of the sessions (`mem_child.session_env`).
    pub env: HashMap<String, String>,
    /// The environment of the `mem` calls (`resources.child_env` of the same).
    pub child_env: HashMap<String, String>,
    pub mem: PathBuf,
    /// The plugin folder (`pipeline.PLUGIN`).
    pub plugin: Option<PathBuf>,
    pub settings: PathBuf,
    pub log: PathBuf,
    /// The done list of the reference step (`backfill.done_file`).
    pub done_file: PathBuf,
}

impl Context {
    pub(super) fn mem(&self) -> Mem<'_> {
        Mem {
            exe: &self.mem,
            store: &self.store,
            env: &self.child_env,
        }
    }

    /// `pipeline.SKILL`.
    pub(super) fn skill(&self) -> Option<PathBuf> {
        self.plugin.as_ref().map(|root| {
            root.join("skills")
                .join("memory-synthesis")
                .join("SKILL.md")
        })
    }

    /// The run's `log.txt`: `HH:MM:SS text`, one line each (`_file_logger`).
    pub(super) fn log(&self, text: &str) -> Step<()> {
        use std::io::Write as _;
        let line = format!("{} {text}\n", crate::driver::jobs::clock("%H:%M:%S")?);
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.log)
            .and_then(|mut file| file.write_all(line.as_bytes()))
            .map_err(os(&self.log))
    }
}

/// `path.read_text(encoding="utf-8")`: universal newlines, and the `UnicodeDecodeError` of a file that is not UTF-8.
///
/// # Errors
/// The file cannot be read, or is not UTF-8.
pub(super) fn read_text(path: &Path) -> Step<String> {
    let bytes = std::fs::read(path).map_err(os(path))?;
    match String::from_utf8(bytes) {
        Ok(text) => Ok(py::universal_newlines(&text)),
        Err(error) => {
            let at = error.utf8_error().valid_up_to();
            let bytes = error.as_bytes();
            let why = match error.utf8_error().error_len() {
                None => "unexpected end of data",
                Some(_) if (0x80..0xc2).contains(&bytes[at]) || bytes[at] >= 0xf5 => {
                    "invalid start byte"
                }
                Some(_) => "invalid continuation byte",
            };
            Err(PyError::new(
                "UnicodeDecodeError",
                format!(
                    "'utf-8' codec can't decode byte 0x{:02x} in position {at}: {why}",
                    bytes[at]
                ),
            ))
        }
    }
}

/// `cost_by_family`: the cost of each model family a session used.
pub(super) fn cost_by_family(usage: &Value) -> Step<Vec<(String, f64)>> {
    let Value::Object(models) = usage else {
        return Err(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'items'", type_name(usage)),
        ));
    };
    let mut costs: Vec<(String, f64)> = Vec::new();
    for (model, each) in models {
        let Value::Object(each) = each else {
            return Err(PyError::new(
                "AttributeError",
                format!("'{}' object has no attribute 'get'", type_name(each)),
            ));
        };
        let family = ["haiku", "sonnet", "opus"]
            .into_iter()
            .find(|family| model.to_lowercase().contains(family))
            .unwrap_or(model);
        let cost = match each.get("costUSD") {
            None | Some(Value::Null) => 0.0,
            Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
            Some(Value::String(text)) => py::float(text).ok_or_else(|| {
                PyError::value(format!(
                    "could not convert string to float: {}",
                    py::repr(text)
                ))
            })?,
            Some(other) => {
                return Err(PyError::new(
                    "TypeError",
                    format!(
                        "float() argument must be a string or a real number, not '{}'",
                        type_name(other)
                    ),
                ));
            }
        };
        match costs.iter_mut().find(|(name, _)| name == family) {
            Some(entry) => entry.1 += cost,
            None => costs.push((family.to_owned(), cost)),
        }
    }
    Ok(costs)
}

/// What a finished session leaves in the topic's list of sessions (`s.update(...)` and `summary`).
///
/// # Errors
/// What `cost_by_family` raises for an odd `modelUsage`.
pub(super) fn summarize(role: &str, model: &str, done: &Parsed, wall: f64) -> Step<Summary> {
    Ok(summary(&Kept {
        role: role.to_owned(),
        model: model.to_owned(),
        costs: cost_by_family(&done.model_usage)?,
        cost: done.cost,
        wall,
        writes: done.writes as usize,
        write_errors: done.write_errors as usize,
        denied: done.denied as usize,
        tool_errors: done.tool_errors as usize,
        has_result: done.has_result,
        error: done.error,
    }))
}

/// `{NAME}` in the text, as `re.findall(r"\{[A-Z_]+\}", text)` finds them.
fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{').map(|at| at + from) {
        let name = text[open + 1..]
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || *b == b'_')
            .count();
        if name > 0 && text[open + 1 + name..].starts_with('}') {
            found.push(&text[open..open + name + 2]);
            from = open + name + 2;
        } else {
            from = open + 1;
        }
    }
    found
}

/// `brief(name, **values)`: the checker's, the fixer's or the backfill's brief with `{KEY}` replaced, in the order Python replaces
/// them (the given values, then `SKILL_FILE`, `PARTS` and `UNITS_FILE` where not given).
///
/// # Errors
/// `AssertionError` when a placeholder is left, which a model's text in a value can cause.
pub(super) fn brief(name: &str, skill: Option<&Path>, given: &[(&str, &str)]) -> Step<String> {
    let mut text = py::universal_newlines(match name {
        "checker" => CHECKER,
        "backfill" => BACKFILL,
        _ => FIXER,
    });
    let skill = skill.map_or_else(
        || NOT_GIVEN.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let mut values: Vec<(&str, &str)> = given.to_vec();
    for (key, value) in [
        ("SKILL_FILE", skill.as_str()),
        ("PARTS", NOT_GIVEN),
        ("UNITS_FILE", NOT_GIVEN),
    ] {
        if !values.iter().any(|(each, _)| *each == key) {
            values.push((key, value));
        }
    }
    for (key, value) in values {
        text = text.replace(&format!("{{{key}}}"), value);
    }
    let left = placeholders(&text);
    if left.is_empty() {
        return Ok(text);
    }
    let shown: Vec<String> = left.into_iter().map(py::repr).collect();
    Err(PyError::new(
        "AssertionError",
        format!(
            "{name}-brief.md has unfilled placeholders: [{}]",
            shown.join(", ")
        ),
    ))
}

/// `locations.global_memories_root`: the folder of global memories, as the background commands see it.
fn global_memories(env: &Env) -> Option<PathBuf> {
    let configured = || {
        let file = config::config_dir(env)?.join("memories");
        let text = String::from_utf8(std::fs::read(file).ok()?).ok()?;
        py::splitlines(&text)
            .into_iter()
            .map(py::strip)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    if let Some(named) = env
        .get("MEM_MEMORIES")
        .map(str::to_owned)
        .or_else(configured)
    {
        if named == "~" || named.starts_with("~/") {
            return match env.get("HOME") {
                Some(home) => Some(Path::new(home).join(named.get(2..).unwrap_or_default())),
                None => config::expand_user(&named, env).ok(),
            };
        }
        return Some(PathBuf::from(named));
    }
    let store = config::resolve_store(None, env).ok().flatten()?;
    (store.is_dir() && is_file(&store.join(STORE_MARKER))).then(|| store.join(GLOBAL_DIR))
}

/// `session_roots`: the folders a background session may read: the store, the global memories folder when it lies
/// outside the store, and the work folder.
pub(super) fn session_roots(
    store: &Path,
    env: &HashMap<String, String>,
    work: &Path,
) -> Vec<PathBuf> {
    let mut roots = vec![resolve(store), resolve(work)];
    let process = Env::from_pairs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    if let Some(memories) = global_memories(&process).map(|folder| resolve(&folder))
        && !memories.starts_with(&roots[0])
    {
        roots.insert(1, memories);
    }
    roots
}

/// `_allowed_tools`: what a headless session may run, exactly what a step needs.
fn allowed_tools(work: &Path, roots: &[PathBuf], skill: Option<&Path>) -> Vec<String> {
    let mut rules: Vec<String> = MEM_ALLOWED
        .iter()
        .map(|sub| format!("Bash(mem {sub}*)"))
        .collect();
    let readable = roots
        .iter()
        .map(PathBuf::as_path)
        .chain(skill.and_then(Path::parent));
    for root in readable {
        for tool in ["Read", "Grep", "Glob"] {
            rules.push(permission_rule(tool, root));
        }
    }
    for tool in ["Write", "Edit"] {
        rules.push(permission_rule(tool, work));
    }
    rules
}

/// What one session is asked.
pub(super) struct Ask<'a> {
    pub model: &'a str,
    pub prompt: &'a str,
    pub work: &'a Path,
    pub log: &'a Path,
    pub effort: Option<&'a str>,
    pub agent: Option<&'a str>,
    pub max_budget: Option<f64>,
    pub roots: &'a [PathBuf],
}

/// `run_session`: the session, its raw stream written to `ask.log`, the facts of the stream and the seconds it took.
///
/// # Errors
/// What Python raises: a start that fails, an unreadable stream.
pub(super) fn run_session(ctx: &Context, ask: &Ask) -> Step<(Parsed, f64)> {
    run_session_within(ctx, ask, SESSION_TIMEOUT)
}

/// [`run_session`] with its own time limit.
///
/// # Errors
/// As [`run_session`].
pub(super) fn run_session_within(
    ctx: &Context,
    ask: &Ask,
    timeout: Duration,
) -> Step<(Parsed, f64)> {
    let skill = ctx.skill();
    let spec = Session {
        claude: ctx.claude.clone(),
        prompt: ask.prompt.to_owned(),
        model: ask.model.to_owned(),
        settings: ctx.settings.clone(),
        effort: ask.effort.map(str::to_owned),
        plugin_dir: ctx.plugin.clone(),
        tools: None,
        allowed: allowed_tools(ask.work, ask.roots, skill.as_deref()),
        disallowed: ["WebSearch", "WebFetch"].map(str::to_owned).to_vec(),
        max_budget: ask.max_budget,
        agent: ask.agent.map(str::to_owned),
    };
    let separator = if cfg!(windows) { ";" } else { ":" };
    let mut env = ctx.env.clone();
    env.insert("MEM_SANDBOX".to_owned(), "1".to_owned());
    env.insert(
        "MEM_SANDBOX_ROOTS".to_owned(),
        ask.roots
            .iter()
            .map(|root| root.to_string_lossy())
            .collect::<Vec<_>>()
            .join(separator),
    );
    let start = Instant::now();
    let done = session::run(&headless::command(&spec), ask.work, &env, timeout, ask.log)?;
    Ok((done, start.elapsed().as_secs_f64()))
}

#[cfg(test)]
mod tests {
    use super::{brief, cost_by_family, placeholders};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_placeholder_a_value_brings_in_is_an_assertion_error() {
        assert_eq!(placeholders("a {B_C} {x} {} {D"), ["{B_C}"]);
        let given = [
            ("TOPIC", "t"),
            ("SLUG", "t"),
            ("STORE", "/s"),
            ("WORK_DIR", "/w"),
            ("REPORT_FILE", "/r"),
        ];
        let text = brief("fixer", Some(Path::new("/p/SKILL.md")), &given).unwrap();
        assert!(text.contains("/r") && !text.contains("{TOPIC}"));
        let hostile = [&given[..], &[("PARTS", "x {OTHER}"), ("UNITS_FILE", "u")]].concat();
        let error = brief("checker", None, &hostile).unwrap_err();
        assert_eq!(error.name, "AssertionError");
        assert!(error.message.ends_with("['{OTHER}']"), "{}", error.message);
    }

    #[test]
    fn the_cost_of_a_family_adds_up_and_an_odd_usage_raises() {
        let costs = cost_by_family(
            &json!({"claude-haiku-4": {"costUSD": 0.5}, "Haiku-x": {"costUSD": 0.25}, "z": {}}),
        );
        assert_eq!(
            costs.unwrap(),
            [("haiku".to_owned(), 0.75), ("z".to_owned(), 0.0)]
        );
        assert_eq!(
            cost_by_family(&json!("x")).unwrap_err().name,
            "AttributeError"
        );
        assert_eq!(
            cost_by_family(&json!({"m": 1})).unwrap_err().name,
            "AttributeError"
        );
        assert_eq!(
            cost_by_family(&json!({"m": {"costUSD": [1]}}))
                .unwrap_err()
                .name,
            "TypeError"
        );
    }
}
