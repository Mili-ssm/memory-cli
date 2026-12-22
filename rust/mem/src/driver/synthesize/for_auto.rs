//! What `mem-auto` runs of this driver: the curator session and the synthesis of the topics due, under the run
//! folder of the caller.

use super::pipeline::{Ask, Context, run_session_within, session_roots};
use super::run::{Setup, synthesize};
use crate::driver::Step;
use crate::driver::paths::make_private_dir;
use mem_core::config::{self, Env};
use mem_core::headless::Parsed;
use mem_core::py::PyError;
use mem_core::synthesize::topics::TopicRow;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CURATOR: &str = "memory:memory-curator";
const CURATOR_TIMEOUT: Duration = Duration::from_mins(15);

pub(crate) struct Sessions<'a> {
    env: &'a Env,
    store: &'a Path,
    claude: &'a str,
    setup: Setup,
    context: Context,
}

impl<'a> Sessions<'a> {
    /// The sessions of the run whose folder is `root`; its `settings.json` is written, so no hook of a session may
    /// commit or start a run.
    pub(crate) fn of(env: &'a Env, store: &'a Path, claude: &'a str, root: &Path) -> Step<Self> {
        let setup = Setup::of(env, store)
            .ok_or_else(|| PyError::new("OSError", "cannot find the mem binary beside this one"))?;
        let context = setup.context(claude.to_owned(), store, env, (root, Path::new("")));
        super::run::write_settings(&context)?;
        Ok(Self {
            env,
            store,
            claude,
            setup,
            context,
        })
    }

    /// The curator in apply mode, capped at `budget`.
    pub(crate) fn curator(&self, budget: f64) -> Step<Parsed> {
        let root = self.context.settings.parent().unwrap_or(Path::new(""));
        let work = root.join("curator-work");
        make_private_dir(&work)?;
        let roots = session_roots(self.store, &self.context.env, &work);
        let ask = Ask {
            model: "haiku",
            prompt: "apply",
            work: &work,
            log: &root.join("01-curator.jsonl"),
            effort: None,
            agent: Some(CURATOR),
            max_budget: Some(budget),
            roots: &roots,
        };
        run_session_within(&self.context, &ask, CURATOR_TIMEOUT).map(|(done, _)| done)
    }

    /// The syntheses of `topics` in `root`, which is made here. `rows` gets each topic as it finishes, so an error
    /// leaves what was spent.
    pub(crate) fn topics(
        &self,
        root: &Path,
        topics: &[String],
        budget: f64,
        out: &dyn Fn(&str) -> Step<()>,
        rows: &mut Vec<TopicRow>,
    ) -> Step<()> {
        make_private_dir(root)?;
        let done_file = config::state_dir(self.env)
            .map_or_else(PathBuf::new, |dir| dir.join("backfill-done.json"));
        let context = self.setup.context(
            self.claude.to_owned(),
            self.store,
            self.env,
            (root, &done_file),
        );
        synthesize(&context, root, topics, (budget, true), out, rows).map(|_| ())
    }
}
