//! The detached `mem-capture sweep` (`start_sweep` of `hooks/session_index.py`, `detached.start`): it captures the
//! sessions of this folder left open and never ended, with the hook's input on its standard input.
//!
//! Python starts `<python> -P -m memory_cli --bin mem-capture sweep [--claude PATH]`. The binary runs the same with
//! the interpreter of its sibling `mem-py` launcher (its shebang) and the environment of Python's `child_env`, with
//! the folder of `memory_cli` first on `PYTHONPATH`. That folder is the installation's `site-packages`; a call that
//! needs the sweep where the interpreter or that folder cannot be learned exactly goes to Python before standard
//! input is read.

use mem_core::config::Env;
use mem_core::platform::executables::{find_claude, resolve};
use mem_core::platform::processes::spawn_detached;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The interpreter the first line of `launcher` names: `#!<path>`, or `#!<path to env> <name>` with `name` looked up
/// in `path` as the kernel's `env` would. Nothing else on the line. POSIX only.
fn shebang(launcher: &Path, path: Option<&str>) -> Option<PathBuf> {
    let bytes = std::fs::read(launcher).ok()?;
    let first = bytes.split(|b| *b == b'\n').next()?;
    let line = std::str::from_utf8(first).ok()?.trim_end_matches('\r');
    let named = line.strip_prefix("#!")?.trim();
    let mut words = named.split(' ');
    let (program, argument) = (words.next()?, words.next());
    if words.next().is_some() || program.contains(char::is_whitespace) {
        return None;
    }
    let program = PathBuf::from(program);
    if !program.is_absolute() || !program.is_file() {
        return None;
    }
    let Some(name) = argument else {
        return Some(program);
    };
    let is_env = program.file_name().is_some_and(|file| file == "env");
    let plain = !name.is_empty() && !name.starts_with('-') && !name.contains(['/', '\t']);
    (is_env && plain)
        .then(|| resolve(name, path, false))
        .flatten()
        .map(PathBuf::from)
}

/// The folder that holds `memory_cli` for the interpreter `python`, which `PACKAGE_DIR.parent` is in Python: the one
/// `<prefix>/lib/python*/site-packages` of its installation that has the package. `None` when there is none or
/// several (an editable install, a system Python): the binary cannot know where Python would look.
fn package_parent(python: &Path) -> Option<PathBuf> {
    let lib = python.parent()?.parent()?.join("lib");
    let mut found = std::fs::read_dir(lib)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("python"))
        .filter_map(|entry| {
            let resources = entry
                .path()
                .join("site-packages/memory_cli/core/resources.py");
            let real = resources.canonicalize().ok()?;
            real.ancestors().nth(3).map(Path::to_path_buf)
        });
    let (first, second) = (found.next()?, found.next());
    second.is_none().then_some(first)
}

/// The Python that runs the engine of this installation and the folder that holds its `memory_cli`.
pub(super) struct Install {
    interpreter: PathBuf,
    package_parent: PathBuf,
}

/// The installation of the sibling `mem-py` launcher, `None` when the binary cannot learn it exactly.
pub(super) fn install(env: &Env) -> Option<Install> {
    if cfg!(windows) {
        return None;
    }
    let interpreter = shebang(&crate::fallback::launcher()?, env.get_exact("PATH"))?;
    let package_parent = package_parent(&interpreter)?;
    Some(Install {
        interpreter,
        package_parent,
    })
}

/// The arguments after the interpreter: `-P -m memory_cli --bin mem-capture sweep [--claude PATH]`.
fn arguments(claude: &str) -> Vec<&str> {
    let mut args = vec!["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"];
    if !claude.is_empty() {
        args.extend(["--claude", claude]);
    }
    args
}

/// Starts the sweep with `input` as its standard input and does not wait on it; a failure to start is ignored. `env`
/// is the hook's environment with the exports; the `runner` option reaches the sweep as `MEM_RUNNER_OPTION`.
pub(super) fn start(env: &Env, install: &Install, input: &str, runner: &str) {
    let _ = spawn(env, install, input, runner);
}

/// `child_env` of `core/resources.py`: the folder with `memory_cli` first on `PYTHONPATH`.
fn python_path(package_parent: &Path, current: &str) -> String {
    let mut parts = vec![package_parent.to_string_lossy().into_owned()];
    parts.extend(
        current
            .split(':')
            .filter(|part| !part.is_empty())
            .map(str::to_owned),
    );
    parts.join(":")
}

fn spawn(env: &Env, install: &Install, input: &str, runner: &str) -> std::io::Result<()> {
    // a file, not a pipe: the sweep reads it after the hook has exited
    let mut handoff = tempfile::tempfile()?;
    handoff.write_all(input.as_bytes())?;
    handoff.seek(SeekFrom::Start(0))?;
    let mut command = Command::new(&install.interpreter);
    command
        .args(arguments(&find_claude(env.vars())))
        .env_clear()
        .envs(env.vars())
        .env("MEM_RUNNER_OPTION", runner)
        .env(
            "PYTHONPATH",
            python_path(
                &install.package_parent,
                env.get_exact("PYTHONPATH").unwrap_or_default(),
            ),
        )
        .stdin(Stdio::from(handoff))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_detached(&mut command).map(drop)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::shebang;
    use super::{arguments, package_parent, python_path};

    #[test]
    fn the_arguments_are_the_ones_python_passes() {
        assert_eq!(
            arguments(""),
            ["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"]
        );
        assert_eq!(arguments("/bin/claude")[6..], ["--claude", "/bin/claude"]);
    }

    #[test]
    #[cfg(unix)]
    fn the_interpreter_is_a_plain_absolute_shebang_that_exists() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("python");
        let env = dir.path().join("env");
        for file in [&python, &env] {
            std::fs::write(file, "").expect("file");
            std::fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .expect("mode");
        }
        let path = python.to_str().expect("utf-8");
        let search = dir.path().to_str().expect("utf-8");
        let at = |text: String| {
            let launcher = dir.path().join("mem-py");
            std::fs::write(&launcher, text).expect("launcher");
            shebang(&launcher, Some(search))
        };
        assert_eq!(at(format!("#!{path}\nimport sys\n")), Some(python.clone()));
        assert_eq!(at(format!("#!{path}\r\n")), Some(python.clone()));
        assert_eq!(at(format!("#!{path} -E\n")), None);
        assert_eq!(at("#!/no/such/python\n".to_owned()), None);
        assert_eq!(at("#!python\n".to_owned()), None);
        assert_eq!(at("import sys\n".to_owned()), None);
        let env_path = env.to_str().expect("utf-8");
        assert_eq!(at(format!("#!{env_path} python\n")), Some(python.clone()));
        assert_eq!(at(format!("#!{env_path} nothing\n")), None);
        assert_eq!(at(format!("#!{env_path} -S python\n")), None);
        assert_eq!(at(format!("#!{path} python\n")), None);
    }

    #[test]
    fn the_package_folder_is_the_one_site_packages_that_has_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("bin/python");
        let site = |version: &str| dir.path().join(format!("lib/{version}/site-packages"));
        assert_eq!(package_parent(&python), None);
        let resources = site("python3.12").join("memory_cli/core/resources.py");
        std::fs::create_dir_all(resources.parent().expect("core")).expect("tree");
        std::fs::write(&resources, "").expect("resources");
        let found = package_parent(&python).expect("one folder");
        assert_eq!(found, site("python3.12").canonicalize().expect("real"));
        let other = site("python3.13").join("memory_cli/core/resources.py");
        std::fs::create_dir_all(other.parent().expect("core")).expect("tree");
        std::fs::write(&other, "").expect("resources");
        assert_eq!(package_parent(&python), None);
    }

    #[test]
    fn the_package_folder_comes_first_on_the_python_path() {
        let folder = std::path::Path::new("/site");
        assert_eq!(python_path(folder, ""), "/site");
        assert_eq!(python_path(folder, "/a::/b"), "/site:/a:/b");
    }
}
