//! `Run`: one attempt's result, log, folders and the `mem` calls aimed at the store.

use super::SplitResult;
use super::apply::write_private;
use crate::driver::Stop;
use crate::driver::env::Package;
use crate::driver::jobs::{self, new_group, truncate_failure};
use crate::driver::mem_child::Done;
use crate::driver::{Step, os};
use mem_core::headless::Parsed;
use mem_core::platform::{files, interrupt};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::split_auto::{
    DECLINED_FILE, decline_key, declined_text, is_declined, read_declined, undo_command,
};
use std::path::{Path, PathBuf};

/// The `mem` command: the argv after `mem`.
pub(super) type MemCall<'a> = &'a dyn Fn(&[&str]) -> Step<Done>;
/// One session: its command line, its working folder and the file that takes its raw stream.
pub(super) type SessionCall<'a> = &'a dyn Fn(&[String], &Path, &Path) -> Step<Parsed>;

pub(super) struct Run<'a> {
    pub store: &'a Path,
    /// `<state>/split/<id>`: the intent, the declined list and one folder per run.
    pub folder: PathBuf,
    /// This run's folder.
    pub root: PathBuf,
    pub settings: PathBuf,
    pub claude: &'a str,
    pub budget: f64,
    pub package: &'a Package,
    pub mem_call: MemCall<'a>,
    pub session: SessionCall<'a>,
    pub result: SplitResult,
    /// A session spent what we cannot account for: no further step.
    pub halted: bool,
}

/// `(found.stderr or found.stdout).strip()[:150]`.
pub(super) fn said(done: &Done) -> String {
    let text = if done.stderr.is_empty() {
        &done.stdout
    } else {
        &done.stderr
    };
    truncate_failure(py::strip(text))
}

impl<'a> Run<'a> {
    pub(super) fn new(
        store: &'a Path,
        folder: PathBuf,
        claude: &'a str,
        budget: f64,
        package: &'a Package,
        mem_call: MemCall<'a>,
        session: SessionCall<'a>,
    ) -> Step<Self> {
        let suffix: String = new_group()?.chars().take(6).collect();
        let root = folder.join(format!(
            "{}-{}-{suffix}",
            jobs::clock("%Y%m%d-%H%M%S")?,
            std::process::id()
        ));
        files::private_dir(&root).map_err(os(&root))?;
        let settings = root.join("settings.json");
        let hooks = PyValue::Dict(vec![("disableAllHooks".to_owned(), PyValue::Bool(true))]);
        std::fs::write(&settings, jobs::dumps(&hooks)).map_err(os(&settings))?;
        Ok(Self {
            store,
            folder,
            root,
            settings,
            claude,
            budget,
            package,
            mem_call,
            session,
            result: SplitResult::default(),
            halted: false,
        })
    }

    pub(super) fn log(&self, text: &str) -> Step<()> {
        jobs::append_log(&self.root, text)
    }

    pub(super) fn fail(&mut self, text: &str) -> Step<()> {
        self.result.failures.push(text.to_owned());
        self.log(&format!("failure: {text}"))
    }

    /// `mem synthesis split ARGS`, logged.
    pub(super) fn mem(&self, args: &[&str]) -> Step<Done> {
        let mut full = vec!["synthesis", "split"];
        full.extend_from_slice(args);
        let found = (self.mem_call)(&full)?;
        // a killed child is no answer: nothing may be decided from it
        crate::driver::uninterrupted()?;
        self.log(&format!(
            "mem synthesis split {}: exit {} {}",
            args.first().copied().unwrap_or_default(),
            found.code,
            py::repr(&said(&found))
        ))?;
        Ok(found)
    }

    pub(super) fn committed(&mut self, group: &str) -> Step<()> {
        self.result.group = Some(group.to_owned());
        self.result.undo = Some(undo_command(group));
        self.log(&format!("split group {group} is committed"))
    }

    fn declined(&self) -> Step<Vec<PyValue>> {
        read_declined(&self.folder)
            .map_err(|why| PyError::new("ValueError", why))
            .map_err(Stop::from)
    }

    /// Whether this snapshot of the candidate was declined before.
    pub(super) fn is_declined(&self, info: &PyValue) -> Step<bool> {
        let key = decline_key(info)?;
        Ok(is_declined(&self.declined()?, &key))
    }

    /// Remembers an abstention or a refused proposal so the same snapshot is not proposed (and paid for) again.
    pub(super) fn decline(&mut self, info: &PyValue, why: &str) -> Step<()> {
        let text = declined_text(self.declined()?, decline_key(info)?);
        let file = self.folder.join(DECLINED_FILE);
        files::private_dir(&self.folder).map_err(os(&self.folder))?;
        write_private(&file, &text).map_err(os(&file))?;
        self.result.declined = true;
        self.log(&format!(
            "{why}: candidate declined until its snapshot changes"
        ))
    }
}

/// `value[name]`, or Python's `KeyError`.
pub(super) fn field<'v>(value: &'v PyValue, name: &str) -> Step<&'v PyValue> {
    value
        .get(name)
        .ok_or_else(|| PyError::new("KeyError", format!("'{name}'")))
        .map_err(Stop::from)
}

/// `value[name]` where a text is needed.
pub(super) fn text_field<'v>(value: &'v PyValue, name: &str) -> Step<&'v str> {
    match field(value, name)? {
        PyValue::Str(text) => Ok(text),
        _ => Err(PyError::new("TypeError", format!("{name} is no string")).into()),
    }
}

/// `{"name": value, ...}`.
pub(super) fn dict(pairs: Vec<(&str, PyValue)>) -> PyValue {
    PyValue::Dict(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
