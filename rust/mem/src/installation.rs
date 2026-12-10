//! The installation of the sibling `mem-py` launcher: the Python it runs and the folder that holds its `memory_cli`.
//! A command that needs either (the detached sweep, the templates of `init`) goes to Python before any side effect
//! when this module cannot learn them exactly.

use crate::fallback;
use mem_core::config::Env;
use mem_core::platform::executables::resolve;
use std::path::{Path, PathBuf};

/// The interpreter the first line of `launcher` names: `#!<path>`, or `#!<path to env> <name>` with `name` looked up
/// in `path` as the kernel's `env` would. Nothing else on the line. The Windows launcher is not read: `venv_python`.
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

/// The Python of the venv the Windows launcher sits in: `launcher` is in a folder named `Scripts` (any case) whose
/// parent holds `pyvenv.cfg`, as uv and pip write it, and the interpreter is that folder's `python.exe`, which must
/// exist. Anything else (the launcher's own bytes are not read) is unknown.
fn venv_python(launcher: &Path) -> Option<PathBuf> {
    let scripts = launcher.parent()?;
    let named = scripts.file_name()?.eq_ignore_ascii_case("Scripts");
    let python = scripts.join("python.exe");
    let config = std::fs::read_to_string(scripts.parent()?.join("pyvenv.cfg")).ok()?;
    (named && isolated(&config) && python.is_file()).then_some(python)
}

/// Whether a `pyvenv.cfg` keeps the base installation's `site-packages` out of `sys.path`: with
/// `include-system-site-packages = true` Python also runs the base's `.pth` files, which this module does not read.
fn isolated(config: &str) -> bool {
    !config.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, value)| {
            key.trim()
                .eq_ignore_ascii_case("include-system-site-packages")
                && value.trim().eq_ignore_ascii_case("true")
        })
    })
}

/// `path` without the `\\?\` prefix Windows' `canonicalize` adds: Python gets and joins plain paths (`/` after a
/// verbatim prefix is a literal character, and `PYTHONPATH` entries are not read in that form). Unchanged on POSIX.
fn plain(path: PathBuf) -> PathBuf {
    mem_core::files::without_verbatim(path)
}

/// The folder that holds the package `memory_cli` as `PACKAGE_DIR.parent` is in Python, when `root` (a `sys.path`
/// entry) has it: `None` when it does not.
fn parent_in(root: &Path) -> Option<PathBuf> {
    let real = plain(
        root.join("memory_cli/core/resources.py")
            .canonicalize()
            .ok()?,
    );
    root.join("memory_cli/__init__.py")
        .is_file()
        .then_some(())?;
    real.ancestors().nth(3).map(Path::to_path_buf)
}

/// The `sys.path` entries the `.pth` files of `site` add, as `site.addpackage` reads them (a blank line, a `#` line
/// and a missing folder add nothing; a relative path is taken from `site`). `None` when a line is code to run
/// (only the `import _virtualenv` of virtualenv is known to leave `memory_cli` alone), a file is unreadable, or a
/// `.start` file exists (Python 3.15 runs its entry points at start-up, and they could change `sys.path`).
fn pth_entries(site: &Path) -> Option<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for file in std::fs::read_dir(site).ok()?.filter_map(Result::ok) {
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".start") {
            return None;
        }
        if !name.ends_with(".pth") || name.starts_with('.') {
            continue;
        }
        let text = std::fs::read_to_string(file.path()).ok()?;
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with("import ") || line.starts_with("import\t") {
                if line == "import _virtualenv" {
                    continue;
                }
                return None;
            }
            let entry = site.join(line);
            if entry.is_dir() {
                entries.push(entry);
            }
        }
    }
    Some(entries)
}

/// The folder that holds `memory_cli` for the interpreter `python`, which `PACKAGE_DIR.parent` is in Python: found
/// in the `site-packages` of its installation (a wheel) or in a folder a plain `.pth` there adds (an editable
/// install, as hatchling writes it). `None` when there is none or several (a system Python, a finder module, code
/// in a `.pth`): the binary cannot know where Python would look.
fn package_parent(python: &Path) -> Option<PathBuf> {
    let mut found = Vec::new();
    for site in site_packages(python)? {
        let roots = std::iter::once(site.clone()).chain(pth_entries(&site)?);
        found.extend(roots.filter_map(|root| parent_in(&root)));
    }
    found.sort();
    found.dedup();
    let first = found.pop()?;
    found.is_empty().then_some(first)
}

/// The `site-packages` folders of the installation of `python`: those under `<prefix>/lib/pythonX.Y` on POSIX, the
/// one of a venv on Windows (`venv_site`). `None` when the folder cannot be listed.
fn site_packages(python: &Path) -> Option<Vec<PathBuf>> {
    if cfg!(windows) {
        return venv_site(python).map(|site| vec![site]);
    }
    let lib = python.parent()?.parent()?.join("lib");
    let sites = std::fs::read_dir(lib)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("python"))
        .map(|entry| entry.path().join("site-packages"))
        .filter(|site| site.is_dir())
        .collect();
    Some(sites)
}

/// `<venv>\Lib\site-packages` for `python` = `<venv>\Scripts\python.exe` (Windows has no `pythonX.Y` level).
fn venv_site(python: &Path) -> Option<PathBuf> {
    let site = python.parent()?.parent()?.join("Lib").join("site-packages");
    site.is_dir().then_some(site)
}

/// The Python that runs the engine of this installation and the folder that holds its `memory_cli`.
pub struct Install {
    interpreter: PathBuf,
    package_parent: PathBuf,
}

impl Install {
    #[must_use]
    pub fn interpreter(&self) -> &Path {
        &self.interpreter
    }

    #[must_use]
    pub fn package_parent(&self) -> &Path {
        &self.package_parent
    }

    /// The package data folder of the engine (`resources.TEMPLATES`).
    #[must_use]
    pub fn templates(&self) -> PathBuf {
        self.package_parent.join("memory_cli").join("templates")
    }
}

/// The Python the sibling `mem-py` launcher names, `None` when the binary cannot read it.
#[must_use]
pub fn interpreter(env: &Env) -> Option<PathBuf> {
    let launcher = fallback::launcher()?;
    if cfg!(windows) {
        venv_python(&launcher)
    } else {
        shebang(&launcher, env.get_exact("PATH"))
    }
}

/// The installation of the sibling `mem-py` launcher, `None` when the binary cannot learn it exactly.
#[must_use]
pub fn install(env: &Env) -> Option<Install> {
    let interpreter = interpreter(env)?;
    let package_parent = package_parent(&interpreter)?;
    // `PYTHONPATH` comes before site-packages in `sys.path`: its first folder holding `memory_cli` is the one Python
    // imports, so it must be the folder found here.
    let first_on_path = env.get("PYTHONPATH").and_then(|value| {
        std::env::split_paths(value).find(|entry| entry.join("memory_cli/__init__.py").is_file())
    });
    if let Some(entry) = first_on_path
        && entry.canonicalize().ok().map(plain).as_ref() != Some(&package_parent)
    {
        return None;
    }
    Some(Install {
        interpreter,
        package_parent,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_venv_that_sees_the_base_site_packages_is_not_isolated() {
        assert!(super::isolated(
            "home = C:\\Python312\ninclude-system-site-packages = false\n"
        ));
        assert!(!super::isolated("include-system-site-packages = true\n"));
        assert!(!super::isolated("Include-System-Site-Packages=TRUE"));
    }

    #[cfg(unix)]
    use super::shebang;
    use super::{package_parent, venv_python, venv_site};
    use std::path::Path;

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

    /// The interpreter and `site-packages` of a venv at `venv`, in this platform's layout.
    fn venv_layout(venv: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        if cfg!(windows) {
            (
                venv.join("Scripts/python.exe"),
                venv.join("Lib/site-packages"),
            )
        } else {
            (
                venv.join("bin/python"),
                venv.join("lib/python3.12/site-packages"),
            )
        }
    }

    /// `path` resolved as `package_parent` reports it (plain, without `\\?\` on Windows).
    fn real(path: &std::path::Path) -> std::path::PathBuf {
        mem_core::files::without_verbatim(path.canonicalize().expect("real"))
    }

    fn package_at(root: &std::path::Path) {
        let core = root.join("memory_cli/core");
        std::fs::create_dir_all(&core).expect("tree");
        std::fs::write(core.join("resources.py"), "").expect("resources");
        std::fs::write(root.join("memory_cli/__init__.py"), "").expect("init");
    }

    #[test]
    fn the_package_folder_is_the_one_site_packages_that_has_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (python, site) = venv_layout(dir.path());
        assert_eq!(package_parent(&python), None);
        package_at(&site);
        let found = package_parent(&python).expect("one folder");
        assert_eq!(found, real(&site));
        if cfg!(unix) {
            // two Python versions of one prefix, each with the package: Python's choice is unknown
            package_at(&dir.path().join("lib/python3.13/site-packages"));
            assert_eq!(package_parent(&python), None);
        }
    }

    /// A venv whose site-packages holds the given `.pth` files, and the source tree `src` they may name.
    fn editable(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let (python, site) = venv_layout(&dir.path().join("venv"));
        std::fs::create_dir_all(&site).expect("site");
        package_at(&dir.path().join("src"));
        for (name, text) in files {
            let text = text.replace("SRC", dir.path().join("src").to_str().expect("utf-8"));
            std::fs::write(site.join(name), text).expect("pth");
        }
        (dir, python)
    }

    #[test]
    fn an_editable_install_is_one_plain_pth_with_the_source_folder() {
        let src_of = |dir: &tempfile::TempDir| real(&dir.path().join("src"));
        let (dir, python) = editable(&[
            ("_virtualenv.pth", "import _virtualenv"),
            ("_editable_impl_x.pth", "# note\n\nSRC\n/no/such/folder\n"),
        ]);
        assert_eq!(package_parent(&python), Some(src_of(&dir)));
        // a hidden file is not read by Python; a relative line is taken from site-packages
        let (dir, python) = editable(&[
            (".hidden.pth", "SRC"),
            (
                "a.pth",
                if cfg!(windows) {
                    "../../../src"
                } else {
                    "../../../../src"
                },
            ),
        ]);
        assert_eq!(package_parent(&python), Some(src_of(&dir)));
        // site.addpackage strips both ends of a line
        let (dir, python) = editable(&[("_x.pth", "  SRC  \n")]);
        assert_eq!(package_parent(&python), Some(src_of(&dir)));
    }

    #[test]
    fn an_editable_install_that_is_not_plain_is_unknown() {
        for files in [
            // code in a .pth (a finder module): where Python looks cannot be read
            &[("_x.pth", "import _editable_impl_x")][..],
            &[("_x.pth", "SRC\nimport sys; sys.path.insert(0, '/y')")],
            // a folder without the package, or nothing
            &[("_x.pth", "/no/such/folder")],
            &[],
            // a .start entry point runs at start-up (Python 3.15) and could move sys.path
            &[("_x.pth", "SRC"), ("x.start", "pkg.mod:hook")],
        ] {
            let (_dir, python) = editable(files);
            assert_eq!(package_parent(&python), None, "{files:?}");
        }
    }

    #[test]
    fn a_wheel_and_an_editable_folder_together_are_unknown() {
        let (dir, python) = editable(&[("_x.pth", "SRC")]);
        assert!(package_parent(&python).is_some());
        package_at(&venv_layout(&dir.path().join("venv")).1);
        assert_eq!(package_parent(&python), None);
    }

    #[test]
    fn a_windows_launcher_names_the_python_of_its_venv() {
        let dir = tempfile::tempdir().expect("temp dir");
        let venv = dir.path().join("venv");
        let launcher = |folder: &str| venv.join(folder).join("mem-py.exe");
        let make = |folder: &str| {
            std::fs::create_dir_all(venv.join(folder)).expect("scripts");
            std::fs::write(venv.join(folder).join("python.exe"), "").expect("python");
        };
        make("Scripts");
        // no `pyvenv.cfg`: not known to be a venv
        assert_eq!(venv_python(&launcher("Scripts")), None);
        std::fs::write(venv.join("pyvenv.cfg"), "").expect("cfg");
        assert_eq!(
            venv_python(&launcher("Scripts")),
            Some(venv.join("Scripts/python.exe"))
        );
        // the folder name is compared without case; another name is not a venv layout
        make("scripts");
        assert_eq!(
            venv_python(&launcher("scripts")),
            Some(venv.join("scripts/python.exe"))
        );
        make("bin");
        assert_eq!(venv_python(&launcher("bin")), None);
        // the interpreter must exist
        std::fs::remove_file(venv.join("Scripts/python.exe")).expect("remove");
        assert_eq!(venv_python(&launcher("Scripts")), None);
        assert_eq!(venv_python(Path::new("mem-py.exe")), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_posix_folder_named_scripts_is_an_ordinary_prefix() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("Scripts/python3");
        package_at(&dir.path().join("lib/python3.12/site-packages"));
        // `Scripts` here is the prefix's own `bin` stand-in: the POSIX layout `<prefix>/lib/pythonX.Y` still rules
        std::fs::create_dir_all(dir.path().join("Scripts")).expect("folder");
        assert_eq!(
            package_parent(&python),
            Some(
                dir.path()
                    .join("lib/python3.12/site-packages")
                    .canonicalize()
                    .expect("real")
            )
        );
    }

    #[test]
    fn a_venv_on_windows_has_one_site_packages_under_lib() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("venv/Scripts/python.exe");
        assert_eq!(venv_site(&python), None);
        let site = dir.path().join("venv/Lib/site-packages");
        package_at(&site);
        assert_eq!(venv_site(&python), Some(site));
    }
}
