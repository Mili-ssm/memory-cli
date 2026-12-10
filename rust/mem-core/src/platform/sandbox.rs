//! The refusal table of a sandboxed session (`core/safe_io.py` `sandbox_refusal`, run by `mem.py` `_dispatch` after the
//! command line is parsed) and the one line `projects link` and `unlink` refuse with (`commands/projects.py`).
//!
//! A session started with `MEM_SANDBOX=1` refuses `import`, `fetch-sources`, `new --url`, `--all-projects`,
//! `--project`, and every option that names a file (`file` or `*_file`) outside the working folder and the folders of
//! `MEM_SANDBOX_ROOTS`. What the sandbox narrows in the read scope (links, parents, children, the registry) is not
//! here: it lives where those are resolved.

use crate::config::Env;
use crate::files::resolve;
use std::path::{Component, Path, PathBuf};

/// What `projects link` and `unlink` print after `mem: ` under `MEM_SANDBOX=1` (`_store_for_projects`).
pub const PROJECTS_REFUSAL: &str =
    "MEM_SANDBOX=1: a sandboxed session neither links nor unlinks a project.";

/// What the table says about a call.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The session is not sandboxed, or the call passes the table.
    Allowed,
    /// The reason; the caller prints `mem: <reason>` on stderr and exits 2.
    Refused(String),
    /// A spelling this port cannot judge exactly (a variable that is not text): Python answers.
    Defer,
}

/// Whether `MEM_SANDBOX` is `1` (`safe_io.sandbox_active`).
#[must_use]
pub fn active(env: &Env) -> bool {
    env.get("MEM_SANDBOX") == Some("1")
}

/// `safe_io.sandbox_refusal(command, vars(args))`.
///
/// `args` are the parsed options that can matter, as `(dest, value)` in the order of Python's namespace (the first
/// refused file wins): the `dest` Python names them with (`body_file`, `from_file`, `project`, `all_projects`, `url`,
/// `file`), a text value as given, a flag that is on as any non-empty text; an option not given is left out or empty.
/// Reads the file system to resolve links, as Python does; `cwd` is the working folder.
#[must_use]
pub fn refusal(command: &str, args: &[(&str, &str)], env: &Env, cwd: &Path) -> Verdict {
    refusal_for(cfg!(windows), command, args, env, cwd)
}

fn refusal_for(
    windows: bool,
    command: &str,
    args: &[(&str, &str)],
    env: &Env,
    cwd: &Path,
) -> Verdict {
    if !active(env) {
        return Verdict::Allowed;
    }
    if let Some(reason) = option_refusal(command, args) {
        return Verdict::Refused(reason);
    }
    if env.is_unreadable("MEM_SANDBOX_ROOTS") {
        return Verdict::Defer;
    }
    let roots = roots(windows, env, cwd);
    for (key, value) in args {
        if (*key == "file" || key.ends_with("_file")) && !allowed(windows, value, &roots, cwd) {
            return Verdict::Refused(format!(
                "--{} is outside the folders this session may read: {value}",
                key.replace('_', "-")
            ));
        }
    }
    Verdict::Allowed
}

/// `_option_refusal`: the commands and options that are off.
fn option_refusal(command: &str, args: &[(&str, &str)]) -> Option<String> {
    let on = |dest: &str| {
        args.iter()
            .any(|(key, value)| *key == dest && !value.is_empty())
    };
    if matches!(command, "import" | "fetch-sources") {
        return Some(format!("{command} is off in this session"));
    }
    if command == "new" && on("url") {
        return Some("--url is off in this session".to_owned());
    }
    ["all_projects", "project"]
        .into_iter()
        .find(|dest| on(dest))
        .map(|dest| format!("--{} is off in this session", dest.replace('_', "-")))
}

/// The working folder, then each entry of `MEM_SANDBOX_ROOTS` that is not empty, all resolved.
fn roots(windows: bool, env: &Env, cwd: &Path) -> Vec<PathBuf> {
    let separator = if windows { ';' } else { ':' };
    let listed = env.get("MEM_SANDBOX_ROOTS").unwrap_or_default();
    std::iter::once(cwd.to_owned())
        .chain(
            listed
                .split(separator)
                .filter(|r| !r.is_empty())
                .map(PathBuf::from),
        )
        .map(|root| resolve(&cwd.join(root)))
        .collect()
}

/// `body_file_allowed`: `-` (standard input) and any file under a root, links resolved.
fn allowed(windows: bool, source: &str, roots: &[PathBuf], cwd: &Path) -> bool {
    if source == "-" {
        return true;
    }
    let target = resolve(&cwd.join(source));
    roots.iter().any(|root| within(windows, &target, root))
}

/// `PurePath.is_relative_to`: whole components, and on Windows without regard to case.
fn within(windows: bool, target: &Path, root: &Path) -> bool {
    let text = |component: Component<'_>| {
        let name = component.as_os_str().to_string_lossy();
        if windows {
            name.to_lowercase()
        } else {
            name.into_owned()
        }
    };
    let mut target = target.components().map(text);
    root.components()
        .map(text)
        .all(|part| target.next() == Some(part))
}

#[cfg(all(test, unix))]
mod tests {
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], Verdict);

    use super::{Verdict, refusal_for, within};
    use crate::config::Env;
    use std::path::Path;

    const SANDBOX: (&str, &str) = ("MEM_SANDBOX", "1");

    fn refused(reason: &str) -> Verdict {
        Verdict::Refused(reason.to_owned())
    }

    fn judge(env: &[(&str, &str)], command: &str, args: &[(&str, &str)], cwd: &Path) -> Verdict {
        refusal_for(
            false,
            command,
            args,
            &Env::from_pairs(env.iter().copied()),
            cwd,
        )
    }

    #[test]
    fn only_a_sandboxed_session_refuses() {
        let cwd = Path::new("/");
        for env in [&[][..], &[("MEM_SANDBOX", "0")], &[("MEM_SANDBOX", "")]] {
            assert_eq!(
                judge(env, "import", &[("project", "x")], cwd),
                Verdict::Allowed
            );
        }
    }

    #[test]
    fn the_option_table_in_python_s_order() {
        let cwd = Path::new("/");
        let table: [Case; 9] = [
            ("import", &[], refused("import is off in this session")),
            (
                "fetch-sources",
                &[],
                refused("fetch-sources is off in this session"),
            ),
            (
                "new",
                &[("url", "http://x")],
                refused("--url is off in this session"),
            ),
            ("new", &[("url", "")], Verdict::Allowed),
            ("find", &[("url", "http://x")], Verdict::Allowed),
            (
                "search",
                &[("all_projects", "1")],
                refused("--all-projects is off in this session"),
            ),
            (
                "show",
                &[("project", "p")],
                refused("--project is off in this session"),
            ),
            (
                "search",
                &[("project", "p"), ("all_projects", "1")],
                refused("--all-projects is off in this session"),
            ),
            (
                "new",
                &[("body_file", "/nowhere/x"), ("url", "u")],
                refused("--url is off in this session"),
            ),
        ];
        for (command, args, expected) in table {
            assert_eq!(
                judge(&[SANDBOX], command, args, cwd),
                expected,
                "{command} {args:?}"
            );
        }
    }

    #[test]
    fn a_file_must_sit_under_the_working_folder_or_a_listed_root() {
        let work = tempfile::tempdir().expect("a folder");
        let other = tempfile::tempdir().expect("a folder");
        let cwd = work.path();
        let outside = other.path().join("a.md");
        let outside = outside.to_str().expect("text");
        let root = other.path().to_str().expect("text");
        let inside = cwd.join("sub").join("b.md");
        let sibling = format!("{}x/c.md", cwd.display());
        let escaping = "../elsewhere.md";
        let message = |key: &str, value: &str| {
            format!("--{key} is outside the folders this session may read: {value}")
        };
        let with_roots = |roots: &str, args: &[(&str, &str)]| {
            judge(&[SANDBOX, ("MEM_SANDBOX_ROOTS", roots)], "new", args, cwd)
        };
        assert_eq!(with_roots("", &[("body_file", "-")]), Verdict::Allowed);
        assert_eq!(
            with_roots("", &[("body_file", "rel/b.md")]),
            Verdict::Allowed
        );
        assert_eq!(with_roots("", &[("body_file", "")]), Verdict::Allowed);
        assert_eq!(
            with_roots("", &[("body_file", inside.to_str().expect("text"))]),
            Verdict::Allowed
        );
        assert_eq!(
            with_roots("", &[("body_file", outside)]),
            refused(&message("body-file", outside))
        );
        assert_eq!(
            with_roots("", &[("note_body_file", &sibling)]),
            refused(&message("note-body-file", &sibling))
        );
        assert_eq!(
            with_roots("", &[("file", escaping)]),
            refused(&message("file", escaping))
        );
        assert_eq!(
            with_roots(root, &[("body_file", outside)]),
            Verdict::Allowed
        );
        assert_eq!(
            with_roots(&format!(":{root}:"), &[("from_file", outside)]),
            Verdict::Allowed
        );
        assert_eq!(
            with_roots("rel", &[("body_file", outside)]),
            refused(&message("body-file", outside))
        );
        // the first refused option names itself; an option that is no file is not read
        assert_eq!(
            with_roots(
                "",
                &[
                    ("preview", outside),
                    ("summary_file", outside),
                    ("body_file", escaping)
                ]
            ),
            refused(&message("summary-file", outside))
        );
    }

    #[test]
    fn a_link_inside_the_working_folder_is_followed() {
        let work = tempfile::tempdir().expect("a folder");
        let other = tempfile::tempdir().expect("a folder");
        std::fs::write(other.path().join("secret.md"), "x").expect("a file");
        std::os::unix::fs::symlink(other.path(), work.path().join("link")).expect("a link");
        assert_eq!(
            judge(
                &[SANDBOX],
                "new",
                &[("body_file", "link/secret.md")],
                work.path()
            ),
            refused("--body-file is outside the folders this session may read: link/secret.md")
        );
    }

    #[test]
    fn a_roots_variable_that_is_not_text_is_python_s_to_judge() {
        use std::os::unix::ffi::OsStringExt;
        let env = Env::from_vars(
            false,
            [
                ("MEM_SANDBOX".into(), "1".into()),
                (
                    "MEM_SANDBOX_ROOTS".into(),
                    std::ffi::OsString::from_vec(vec![0xff]),
                ),
            ],
        );
        let verdict = refusal_for(false, "new", &[("body_file", "x")], &env, Path::new("/"));
        assert_eq!(verdict, Verdict::Defer);
    }

    #[test]
    fn containment_compares_whole_components_and_on_windows_ignores_case() {
        let (a, b) = (Path::new("/Work/dir/f"), Path::new("/work"));
        assert!(!within(false, a, b));
        assert!(within(true, a, b));
        assert!(!within(true, Path::new("/workx/f"), b));
        assert!(within(false, b, b));
    }
}
