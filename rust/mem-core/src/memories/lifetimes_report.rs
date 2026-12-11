//! `mem lifetimes` (`commands/lifetimes.py::cmd_lifetimes`): the lifetimes in force for the current project's
//! memories and for global memories, the file each value comes from, and the problems in the settings files.
//!
//! It reads the settings files and prints; the settings are those of `memories::lifetimes`, merged here the way
//! `lifetimes.merged` does. A case Python words with an exception this port cannot name, or resolves by writing
//! (the registry of projects), is [`Outcome::Defer`].

use super::lifetimes::{Layer, Row, forget_below_lapsed, layers, merged, path_text};
use super::locations::Locations;
use super::{Outcome, Scope, done};
use crate::config::Env;
use std::path::Path;

/// What the command reads: the environment, the working folder and the store that `--root` names (a folder).
pub struct LifetimesCall<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no project is linked.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
}

/// The lifetimes of one scope, key by key: days, and the file each comes from.
struct Found {
    rows: Vec<Row>,
    problems: Vec<String>,
}

/// `lifetimes.load`: the layers merged, highest first, and every problem in Python's order (the files that could
/// not be read, what each layer holds from the lowest, then the forget-after check). `None` where a problem is one
/// only Python can word.
fn load(layers: &[Layer]) -> Option<Found> {
    if layers
        .iter()
        .any(|layer| layer.unworded || layer.carriage_return)
    {
        for l in layers { eprintln!("DEBUG unworded={} cr={}", l.unworded, l.carriage_return); }
        return None;
    }
    let mut problems: Vec<String> = layers
        .iter()
        .filter_map(|layer| layer.read_problem.clone())
        .collect();
    for layer in layers.iter().rev() {
        problems.extend(layer.problems.iter().cloned());
    }
    let rows = merged(layers);
    if let Some((forget, lapsed)) = forget_below_lapsed(&rows) {
        let (days, source) = (forget.days.unwrap_or_default(), &forget.source);
        problems.push(format!(
            "{source}: forget_after ({days}) is below lapsed ({lapsed}): capture and corroboration still read \
             memories that search treats as forgotten"
        ));
    }
    Some(Found { rows, problems })
}

/// `_table`: the title and one line per key.
fn table(title: &str, found: &Found) -> Vec<String> {
    let mut lines = vec![title.to_owned()];
    for Row { key, days, source } in &found.rows {
        let days = days.map_or_else(|| "none".to_owned(), |days| days.to_string());
        lines.push(format!("{key}\t{days}\t{source}"));
    }
    lines
}

/// `cmd_lifetimes`: what it prints, or why Python must run it.
#[must_use]
pub fn lifetimes_report(call: &LifetimesCall) -> Outcome {
    let Ok(locations) = Locations::new(call.env, call.sandboxed) else {
        return Outcome::Defer("a ~user store path".to_owned());
    };
    let Ok(root) = locations.project_root(call.cwd, None) else {
        return Outcome::Defer("a project root Python words itself".to_owned());
    };
    let mut scopes = Vec::new();
    if let Some(root) = root {
        let Ok(folder) = locations.memory_folder(&root) else {
            return Outcome::Defer(
                "a memory folder Python resolves by writing or raising".to_owned(),
            );
        };
        let Some(text) = path_text(cfg!(windows), &root) else {
            return Outcome::Defer("a project path that is not text".to_owned());
        };
        scopes.push((
            Scope::Project,
            format!("project memories ({text})"),
            Some(folder),
        ));
    }
    scopes.push((Scope::Global, "global memories".to_owned(), None));
    let (mut out, mut problems): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for (scope, title, folder) in scopes {
        let layers: Vec<_> = layers(call.env, call.store, folder.as_deref(), scope).collect();
        let Some(found) = load(&layers) else {
            return Outcome::Defer("a settings problem only Python can word".to_owned());
        };
        out.extend(table(&title, &found));
        // Python filters against the problems of the earlier scopes only, not within one scope.
        let new: Vec<_> = found
            .problems
            .iter()
            .filter(|problem| !problems.contains(problem))
            .cloned()
            .collect();
        problems.extend(new);
    }
    if !problems.is_empty() {
        out.push("problems".to_owned());
        out.extend(problems);
    }
    done(out.join("\n") + "\n", String::new(), 0)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{LifetimesCall, lifetimes_report};
    use crate::config::Env;
    use crate::memories::Outcome;
    use std::path::Path;

    fn printed(env: &Env, cwd: &Path, store: Option<&Path>) -> Option<String> {
        match lifetimes_report(&LifetimesCall {
            env,
            sandboxed: false,
            cwd,
            store,
        }) {
            Outcome::Done {
                stdout,
                stderr,
                code,
            } => {
                assert_eq!((stderr.as_str(), code), ("", 0));
                Some(stdout)
            }
            Outcome::Defer(_) => None,
        }
    }

    struct World {
        _dir: tempfile::TempDir,
        project: std::path::PathBuf,
        config: std::path::PathBuf,
        data: std::path::PathBuf,
        store: std::path::PathBuf,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(&path).expect("folder");
            path
        };
        let (project, config, data, store) = (at("proj"), at("cfg"), at("data"), at("store"));
        World {
            _dir: dir,
            project,
            config,
            data,
            store,
        }
    }

    impl World {
        fn env(&self) -> Env {
            let text = |path: &Path| path.to_str().expect("utf-8").to_owned();
            let (project, config, data) =
                (text(&self.project), text(&self.config), text(&self.data));
            Env::from_pairs([
                ("MEM_PROJECT", project.as_str()),
                ("XDG_CONFIG_HOME", config.as_str()),
                ("XDG_DATA_HOME", data.as_str()),
                ("HOME", data.as_str()),
            ])
        }
    }

    #[test]
    fn without_settings_the_built_in_table_is_printed_for_both_scopes() {
        let world = world();
        let out = printed(&world.env(), &world.project, None).expect("native");
        // Python resolves the project root, so `/var` prints as `/private/var` on macOS.
        let root = world.project.canonicalize().expect("canonical");
        let root = root.to_str().expect("utf-8");
        let table = "decision\tnone\tbuilt-in\nconstraint\tnone\tbuilt-in\npitfall\tnone\tbuilt-in\n\
                     lesson\tnone\tbuilt-in\nfinding\t90\tbuilt-in\ndocument\tnone\tbuilt-in\n\
                     state\t30\tbuilt-in\nunconfirmed\t30\tbuilt-in\nlapsed\t60\tbuilt-in\n\
                     forget_after\t60\tbuilt-in\n";
        assert_eq!(
            out,
            format!("project memories ({root})\n{table}global memories\n{table}")
        );
    }

    #[test]
    fn layers_override_by_precedence_and_problems_are_listed_once_across_scopes() {
        let world = world();
        let folder = world
            .project
            .canonicalize()
            .expect("canonical")
            .join(".memory");
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::create_dir_all(world.config.join("memory-cli")).ok();
        let project_file = folder.join("mem-project.yaml");
        std::fs::write(&project_file, "lifetimes:\n  state: 7\n  bogus: 1\n").expect("written");
        let marker = world.store.join("mem-store.yaml");
        std::fs::write(
            &marker,
            "lifetimes:\n  state: 9\n  pitfall: 5\n  forget_after: 10\n  bogus: 2\n",
        )
        .expect("written");
        let out = printed(&world.env(), &world.project, Some(&world.store)).expect("native");
        let marker = marker.to_str().expect("utf-8");
        let project_file = project_file.to_str().expect("utf-8");
        assert!(
            out.contains(&format!("state\t7\t{project_file}\n")),
            "{out}"
        );
        assert!(out.contains(&format!("pitfall\t5\t{marker}\n")), "{out}");
        assert!(out.contains(&format!("state\t9\t{marker}\n")), "{out}");
        let tail = out.split("\nproblems\n").nth(1).expect("problems");
        assert_eq!(
            tail,
            format!(
                "{marker}: lifetimes.bogus: unknown key\n\
                 {project_file}: lifetimes.bogus: unknown key\n\
                 {marker}: forget_after (10) is below lapsed (60): capture and corroboration still read memories \
                 that search treats as forgotten\n"
            )
        );
    }

    #[test]
    fn a_yaml_error_is_left_to_python() {
        let world = world();
        std::fs::write(world.store.join("mem-store.yaml"), "lifetimes: {state: 3\n")
            .expect("written");
        assert_eq!(
            printed(&world.env(), &world.project, Some(&world.store)),
            None
        );
    }

    #[test]
    fn a_carriage_return_is_left_to_python() {
        let world = world();
        std::fs::write(
            world.store.join("mem-store.yaml"),
            "lifetimes:\r\n  finding: 10\r\n",
        )
        .expect("written");
        assert_eq!(
            printed(&world.env(), &world.project, Some(&world.store)),
            None
        );
    }
}
