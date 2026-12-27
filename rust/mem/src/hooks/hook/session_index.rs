//! `mem hook session-index` (not `status`): the port of `handle` in `hooks/session_index.py`. It prints the CLI status
//! line the launchers left, then the session start text, and logs the run.
//!
//! Order, as Python: read the input (2 s at most), export the options, start the detached `mem-capture sweep` when
//! `auto_capture` is `true`, forget a failed launcher check, then the text, with the writes Python makes (registry,
//! due-note count, plugin-root record, hook log). Where the text cannot be built (input that is no
//! JSON object, a store that does not resolve, locations that cannot be read), the reason is logged and the fixed rules
//! text is printed, as on a time-out. A current folder that is gone, with none in the input, is a line on stderr. A sweep
//! wanted with no program to start is logged and skipped.

mod check_cache;
pub(in crate::hooks) mod log;
mod options;
pub(in crate::hooks) mod record;
mod sweep;

use super::{codex, detached, input, paths, status};
use mem_core::config::{self, Env};
use mem_core::memories::locations::register;
use mem_core::session::{Index, Started, fixed_rules, session_start};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// `TIME_LIMIT` of `hooks/session_index.py`, counted from the start of the hook.
const TIME_LIMIT: Duration = Duration::from_secs(4);

/// The session text, with the writes a start makes, or why there is none.
fn native(env: &Env, input: &str) -> Result<String, String> {
    let payload = super::payload::object(input).map_err(|_| super::post_compact::NOT_AN_OBJECT)?;
    // gone: `output` has seen that the input names an existing folder
    let current = std::env::current_dir().unwrap_or_default();
    let cwd = super::payload::project_folder(payload.as_ref(), &current);
    let store = config::resolve_store(None, env).map_err(|_| "the store path does not resolve")?;
    let began = Instant::now();
    let Started {
        mut text,
        stats,
        registry,
        due_cache,
    } = session_start(&Index {
        cwd: &cwd,
        env,
        store: store.as_deref(),
        limit: 0,
    })
    .map_err(|why| why.0.to_string())?;
    text.push_str(&codex::mem_note(env));
    if let Some(planned) = registry {
        // Python's `register_project` swallows a failed write: the text is printed all the same
        let _ = register::write(&planned);
    }
    if let Some(cache) = due_cache {
        cache.write();
    }
    record::write(env);
    log::append(
        env,
        &log::Entry {
            host: if env.get_exact("MEM_HOST") == Some("codex") {
                "codex"
            } else {
                "claude"
            },
            source: super::payload::source(payload.as_ref()).map(log::Source::Text),
            millis: i64::try_from(began.elapsed().as_millis()).unwrap_or(i64::MAX),
            chars: text.chars().count(),
            stats,
        },
    );
    Ok(text)
}

/// The session text as bytes, else nothing. As Python's worker thread, the text is
/// waited for until `TIME_LIMIT` after `started` and then given up on, not waited for: the hook prints the rules and
/// the process exit ends the thread.
fn session_text(env: &Env, input: &str, started: Instant) -> Vec<u8> {
    text_within(started, TIME_LIMIT, env, input, native)
}

/// [`session_text`] with the native text (`native`) given, so a test can slow it down.
fn text_within(
    started: Instant,
    limit: Duration,
    env: &Env,
    input: &str,
    native: impl FnOnce(&Env, &str) -> Result<String, String> + Send + 'static,
) -> Vec<u8> {
    let (done, finished) = mpsc::channel();
    let worker = (env.clone(), input.to_owned());
    std::thread::spawn(move || {
        let _ = done.send(native(&worker.0, &worker.1));
    });
    let Ok(answer) = finished.recv_timeout(limit.saturating_sub(started.elapsed())) else {
        super::skipped("session-index", "the session text took too long");
        return Vec::new();
    };
    answer.map_or_else(
        |why| {
            super::skipped("session-index", &why);
            Vec::new()
        },
        String::into_bytes,
    )
}

pub(super) fn output(env: &Env, started: Instant, codex: bool) -> Vec<u8> {
    let input = super::payload::decode(&input::read_stdin(input::DEADLINE));
    if super::payload::folder_is_gone(&input) {
        super::gone_folder("session-index");
        return Vec::new();
    }
    let exported = options::exported(env);
    if let Ok(env) = &exported
        && env.get_exact(options::AUTO_CAPTURE) == Some("true")
    {
        if let Some(target) = detached::target(env, Some(sweep::ENTRY)) {
            let runner = env.get_exact(options::RUNNER).unwrap_or_default();
            sweep::start(env, &target, &input, runner);
        } else {
            super::skipped("session-index", super::session_start_sync::NO_PROGRAM);
        }
    }
    check_cache::forget_failed(env);
    // without a store the hook knows, neither the sweep nor the session text may read or write one: the rules alone
    let mut text = match &exported {
        Ok(env) => session_text(env, &input, started),
        Err(variable) => {
            paths::say_no_store("session-index", variable);
            Vec::new()
        }
    };
    while text.last() == Some(&b'\n') {
        text.pop();
    }
    if text.is_empty() {
        text = fixed_rules(codex).into_bytes(); // the host of the call, as Python's `fallback`
    }
    let mut out = status::output(env);
    out.extend_from_slice(&text);
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::text_within;
    use mem_core::config::Env;
    use mem_core::session::fixed_rules;
    use std::time::{Duration, Instant};

    #[test]
    fn a_native_text_that_outlasts_the_limit_is_given_up_on() {
        let slow = |_: &Env, _: &str| {
            std::thread::sleep(Duration::from_secs(30));
            Ok("late".to_owned())
        };
        let began = Instant::now();
        let text = text_within(began, Duration::from_millis(200), &Env::default(), "", slow);
        assert_eq!(text, Vec::<u8>::new());
        assert!(began.elapsed() < Duration::from_secs(5));
        let quick = |_: &Env, input: &str| Ok(format!("text of {input}"));
        let text = text_within(
            Instant::now(),
            Duration::from_secs(5),
            &Env::default(),
            "x",
            quick,
        );
        assert_eq!(text, b"text of x");
    }

    #[test]
    fn the_fixed_text_is_the_two_heredocs_of_the_bash_hook() {
        let text = fixed_rules(false);
        assert!(text.starts_with(
            "memory: the mem command searches notes and memories (skill: memory).\n- Before you act"
        ));
        assert!(text.ends_with("before reading plans or the backlog yourself."));
        assert_eq!(text.lines().count(), 4);
        assert!(fixed_rules(true).contains("-> mem remember too."));
        assert!(!fixed_rules(true).contains("auto memory"));
    }
}
