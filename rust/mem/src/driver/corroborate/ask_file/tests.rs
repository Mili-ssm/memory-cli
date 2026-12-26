use super::{AskJob, Asked, ask_with};
use crate::driver::corroborate::ask::Answer;
use mem_core::corroborate::{SessionLimits, Spend, session_spec};
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use mem_core::runner::Runner;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const LIMITS: SessionLimits<'static> = SessionLimits {
    model: "haiku",
    max_budget: 0.5,
};
const JOB: AskJob<'static> = AskJob {
    template: "Read {lessons}, write {out} as {{\"a\": 1}}.",
    text: "g:one\n",
    text_key: "lessons",
    out_name: "fill.json",
};

fn answer() -> Answer {
    Answer {
        has_result: true,
        error: false,
        cost: 0.25,
        tokens: 0,
        because: String::new(),
    }
}

type Ended = (crate::driver::Step<Asked>, Option<String>);

/// `ask_with` whose session writes `written` (none: no file) and ends as `end`; the brief it was given.
fn ended(spend: &mut Spend, written: Option<&str>, end: crate::driver::Step<Answer>) -> Ended {
    let scratch = tempfile::tempdir().expect("a temp folder");
    let brief = RefCell::new(None);
    let got = ask_with(
        "claude",
        scratch.path(),
        "write",
        LIMITS,
        JOB,
        spend,
        &HashMap::new(),
        |_, work: &Path, spec, out| {
            let input = fs::read_to_string(work.join("input.txt")).expect("the input");
            assert_eq!(input, JOB.text);
            let shown = spec.prompt.replace(&*work.to_string_lossy(), "<W>");
            *brief.borrow_mut() = Some(shown.replace('\\', "/"));
            if let Some(text) = written {
                fs::write(out, text).expect("the answer");
            }
            end
        },
    );
    (got, brief.into_inner())
}

fn asked(
    spend: &mut Spend,
    written: Option<&str>,
    end: crate::driver::Step<Answer>,
) -> (Asked, Option<String>) {
    let (got, brief) = ended(spend, written, end);
    (got.expect("asked"), brief)
}

#[test]
fn the_answer_file_is_read_back_whatever_it_holds() {
    let list = PyValue::List(vec![PyValue::Int(1)]);
    for (written, payload) in [
        (None, None),
        (Some("{half"), None),
        (Some("[1]"), Some(list)),
    ] {
        let (got, brief) = asked(&mut Spend::new(Runner::Claude), written, Ok(answer()));
        assert_eq!(
            (got.payload, got.ok, got.cost.to_bits()),
            (payload, true, 0.25_f64.to_bits()),
            "{written:?}"
        );
        assert_eq!(
            brief.as_deref(),
            Some("Read <W>/input.txt, write <W>/fill.json as {\"a\": 1}.")
        );
    }
}

#[test]
fn a_failed_session_gives_no_answer_and_a_binary_that_cannot_run_says_why() {
    let failed = Answer {
        error: true,
        because: ": it wrote no fill.json".to_owned(),
        ..answer()
    };
    let (got, _) = asked(&mut Spend::new(Runner::Claude), Some("{}"), Ok(failed));
    assert_eq!((got.payload, got.ok), (None, false));
    assert_eq!(got.why, ": it wrote no fill.json");
    for name in ["FileNotFoundError", "ValueError", "UnicodeDecodeError"] {
        let error = PyError::new(name, "no such file");
        let (got, _) = asked(&mut Spend::new(Runner::Claude), None, Err(error.into()));
        assert_eq!(
            (got.ok, got.why.as_str()),
            (false, ": no such file"),
            "{name}"
        );
    }
    let interrupt = crate::driver::Stop::Interrupted(2);
    let ended = ended(&mut Spend::new(Runner::Claude), None, Err(interrupt));
    assert!(matches!(
        ended.0.err(),
        Some(crate::driver::Stop::Interrupted(2))
    ));
}

#[test]
fn a_codex_spend_at_its_cap_starts_no_session() {
    let mut full = Spend::new(Runner::Codex);
    full.tokens = i64::MAX;
    let (got, brief) = asked(&mut full, Some("{}"), Ok(answer()));
    assert_eq!((got.payload, got.ok, brief), (None, false, None));
    assert!(got.why.starts_with(": "), "{}", got.why);
}

#[test]
fn a_session_may_touch_its_work_folder_and_run_no_shell() {
    let work = std::env::temp_dir().join("w");
    let spec = session_spec("claude", &work, "brief", &work.join("s.json"), LIMITS);
    assert!(spec.disallowed.iter().any(|tool| tool == "Bash"));
    let inside = format!("{}/**)", mem_core::headless::permission_path(&work));
    assert_eq!(spec.allowed.len(), 3);
    for rule in &spec.allowed {
        assert!(
            ["Read(", "Write(", "Edit("]
                .iter()
                .any(|kind| rule.starts_with(kind)),
            "{rule}"
        );
        assert!(rule.ends_with(&inside), "{rule}");
    }
}
