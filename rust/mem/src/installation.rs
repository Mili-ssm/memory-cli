//! The installation of the sibling `mem-py` launcher: the Python it runs and the folder that holds its `memory_cli`.
//! A command that needs either (the detached sweep, the templates of `init`) goes to Python before any side effect
//! when this module cannot learn them exactly.

use crate::fallback;
use mem_core::config::Env;
use mem_core::platform::executables::resolve;
use std::path::{Path, PathBuf};

/// The interpreter the first line of `launcher` names: `#!<path>`, or `#!<path to env> <name>` with `name` looked up
/// in `path` as the kernel's `env` would. Nothing else on the line. The Windows launcher is read by `trampoline`.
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

/// The Python the Windows launcher `launcher_bytes` (an `.exe` trampoline) names, when it is an existing absolute
/// file. Two trailer formats exist: uv's and pip's (distlib); anything else is unknown.
fn trampoline(launcher_bytes: &[u8]) -> Option<PathBuf> {
    if !launcher_bytes.starts_with(b"MZ") {
        return None;
    }
    uv_trailer(launcher_bytes).or_else(|| distlib_shebang(launcher_bytes))
}

/// An existing absolute file named by `bytes` (UTF-8, no control characters).
fn existing_absolute(bytes: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.is_empty() || text.contains(char::is_control) {
        return None;
    }
    let path = PathBuf::from(text);
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// uv's launcher ends with the Python path (UTF-8), its length as `u32` little-endian, then the magic `UVSC`.
fn uv_trailer(bytes: &[u8]) -> Option<PathBuf> {
    let body = bytes.strip_suffix(b"UVSC")?;
    let (rest, length) = body.split_at_checked(body.len().checked_sub(4)?)?;
    let length = usize::try_from(u32::from_le_bytes(length.try_into().ok()?)).ok()?;
    let start = rest.len().checked_sub(length)?;
    existing_absolute(&rest[start..])
}

/// pip's (distlib) launcher is a stub, then the line `#!<python>` (the path quoted when it has a space), then the
/// zip of the script (`PK\x03\x04`). Nothing else on the line.
fn distlib_shebang(bytes: &[u8]) -> Option<PathBuf> {
    const ZIP: &[u8] = b"PK\x03\x04";
    let zip = bytes.windows(ZIP.len()).position(|window| window == ZIP)?;
    let before = &bytes[..zip];
    let before = before.strip_suffix(b"\n")?;
    let before = before.strip_suffix(b"\r").unwrap_or(before);
    let line_start = before
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    let line = &before[line_start..];
    let shebang = line.windows(2).rposition(|window| window == b"#!")?;
    let named = &line[shebang + 2..];
    let path = match named.strip_prefix(b"\"") {
        Some(quoted) => quoted.strip_suffix(b"\"")?,
        None => named,
    };
    let bare = !path.iter().any(|b| matches!(b, b'"' | b' ' | b'\t'));
    if (!bare && named.first() != Some(&b'"')) || path.contains(&b'"') {
        return None;
    }
    existing_absolute(path)
}

/// The folder that holds the package `memory_cli` as `PACKAGE_DIR.parent` is in Python, when `root` (a `sys.path`
/// entry) has it: `None` when it does not.
fn parent_in(root: &Path) -> Option<PathBuf> {
    let real = root
        .join("memory_cli/core/resources.py")
        .canonicalize()
        .ok()?;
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

/// The `site-packages` folders of the installation of `python`: those under `<prefix>/lib/pythonX.Y` (POSIX), or
/// the one `<venv>\Lib\site-packages` when `python` is `<venv>\Scripts\python.exe` of a venv (Windows has no
/// `pythonX.Y` level, and only a venv's layout is known there). `None` when the folder cannot be listed.
fn site_packages(python: &Path) -> Option<Vec<PathBuf>> {
    let scripts = python.parent()?;
    let prefix = scripts.parent()?;
    if scripts
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Scripts"))
    {
        let site = prefix.join("Lib/site-packages");
        return (prefix.join("pyvenv.cfg").is_file() && site.is_dir()).then(|| vec![site]);
    }
    let sites = std::fs::read_dir(prefix.join("lib"))
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("python"))
        .map(|entry| entry.path().join("site-packages"))
        .filter(|site| site.is_dir())
        .collect();
    Some(sites)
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
        self.package_parent.join("memory_cli/templates")
    }
}

/// The Python the sibling `mem-py` launcher names, `None` when the binary cannot read it.
#[must_use]
pub fn interpreter(env: &Env) -> Option<PathBuf> {
    let launcher = fallback::launcher()?;
    if cfg!(windows) {
        trampoline(&std::fs::read(launcher).ok()?)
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
        && entry.canonicalize().ok().as_ref() != Some(&package_parent)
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
    #[cfg(unix)]
    use super::shebang;
    use super::{package_parent, trampoline};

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

    fn package_at(root: &std::path::Path) {
        let core = root.join("memory_cli/core");
        std::fs::create_dir_all(&core).expect("tree");
        std::fs::write(core.join("resources.py"), "").expect("resources");
        std::fs::write(root.join("memory_cli/__init__.py"), "").expect("init");
    }

    #[test]
    fn the_package_folder_is_the_one_site_packages_that_has_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("bin/python");
        let site = |version: &str| dir.path().join(format!("lib/{version}/site-packages"));
        assert_eq!(package_parent(&python), None);
        package_at(&site("python3.12"));
        let found = package_parent(&python).expect("one folder");
        assert_eq!(found, site("python3.12").canonicalize().expect("real"));
        package_at(&site("python3.13"));
        assert_eq!(package_parent(&python), None);
    }

    /// A venv whose site-packages holds the given `.pth` files, and the source tree `src` they may name.
    fn editable(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let site = dir.path().join("venv/lib/python3.12/site-packages");
        std::fs::create_dir_all(&site).expect("site");
        package_at(&dir.path().join("src"));
        for (name, text) in files {
            let text = text.replace("SRC", dir.path().join("src").to_str().expect("utf-8"));
            std::fs::write(site.join(name), text).expect("pth");
        }
        let python = dir.path().join("venv/bin/python");
        (dir, python)
    }

    #[test]
    fn an_editable_install_is_one_plain_pth_with_the_source_folder() {
        let src_of = |dir: &tempfile::TempDir| dir.path().join("src").canonicalize().expect("real");
        let (dir, python) = editable(&[
            ("_virtualenv.pth", "import _virtualenv"),
            ("_editable_impl_x.pth", "# note\n\nSRC\n/no/such/folder\n"),
        ]);
        assert_eq!(package_parent(&python), Some(src_of(&dir)));
        // a hidden file is not read by Python; a relative line is taken from site-packages
        let (dir, python) = editable(&[(".hidden.pth", "SRC"), ("a.pth", "../../../../src")]);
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
        package_at(&dir.path().join("venv/lib/python3.12/site-packages"));
        assert_eq!(package_parent(&python), None);
    }

    /// A launcher file the way uv writes it: a stub, then the path, its length and the magic.
    fn uv_launcher(path: &[u8], length: u32, magic: &[u8]) -> Vec<u8> {
        [b"MZ stub".as_slice(), path, &length.to_le_bytes(), magic].concat()
    }

    /// A launcher file the way distlib writes it: a stub, the shebang line, then the zip.
    fn distlib_launcher(line: &[u8]) -> Vec<u8> {
        [b"MZ stub".as_slice(), line, b"PK\x03\x04 zip data"].concat()
    }

    #[test]
    fn a_uv_launcher_names_its_python_by_the_trailer() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("python.exe");
        std::fs::write(&python, "").expect("python");
        let path = python.to_str().expect("utf-8").as_bytes();
        let size = u32::try_from(path.len()).expect("short");
        assert_eq!(
            trampoline(&uv_launcher(path, size, b"UVSC")),
            Some(python.clone())
        );
        // the other magic, a wrong or too long length, a cut trailer, a relative or missing path
        assert_eq!(trampoline(&uv_launcher(path, size, b"UVPY")), None);
        assert_eq!(trampoline(&uv_launcher(path, size - 1, b"UVSC")), None);
        assert_eq!(trampoline(&uv_launcher(path, size + 1, b"UVSC")), None);
        assert_eq!(trampoline(&uv_launcher(path, u32::MAX, b"UVSC")), None);
        assert_eq!(trampoline(&uv_launcher(path, size, b"UVSC")[..14]), None);
        assert_eq!(trampoline(b"MZUVSC"), None);
        assert_eq!(trampoline(&uv_launcher(b"python.exe", 10, b"UVSC")), None);
        let missing = dir.path().join("none.exe");
        let missing = missing.to_str().expect("utf-8").as_bytes();
        let size = u32::try_from(missing.len()).expect("short");
        assert_eq!(trampoline(&uv_launcher(missing, size, b"UVSC")), None);
        // not an executable
        let mut text = uv_launcher(path, size, b"UVSC");
        text[0] = b'#';
        assert_eq!(trampoline(&text), None);
    }

    #[test]
    fn a_distlib_launcher_names_its_python_by_the_shebang_before_the_zip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("with space/python.exe");
        std::fs::create_dir_all(python.parent().expect("parent")).expect("folder");
        std::fs::write(&python, "").expect("python");
        let plain = dir.path().join("python.exe");
        std::fs::write(&plain, "").expect("python");
        let (spaced, plain) = (
            python.to_str().expect("utf-8"),
            plain.to_str().expect("utf-8"),
        );
        let at = |line: String| trampoline(&distlib_launcher(line.as_bytes()));
        assert_eq!(
            at(format!("#!{plain}\r\n")),
            Some(dir.path().join("python.exe"))
        );
        assert_eq!(
            at(format!("#!{plain}\n")),
            Some(dir.path().join("python.exe"))
        );
        assert_eq!(at(format!("#!\"{spaced}\"\r\n")), Some(python.clone()));
        assert_eq!(
            at(format!("#!\"{plain}\"\n")),
            Some(dir.path().join("python.exe"))
        );
        // unquoted with a space, extra words, an unclosed or inner quote, no newline, relative, missing
        assert_eq!(at(format!("#!{spaced}\n")), None);
        assert_eq!(at(format!("#!{plain} -E\n")), None);
        assert_eq!(at(format!("#!\"{plain}\" -E\n")), None);
        assert_eq!(at(format!("#!\"{plain}\n")), None);
        assert_eq!(at(format!("#!{plain}")), None);
        assert_eq!(at("#!python.exe\n".to_owned()), None);
        assert_eq!(at(format!("#!{plain}.missing\n")), None);
        assert_eq!(at("\n".to_owned()), None);
        assert_eq!(trampoline(b"MZ stub without a zip"), None);
    }

    #[test]
    fn a_venv_on_windows_has_one_site_packages_under_lib() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("venv/Scripts/python.exe");
        let site = dir.path().join("venv/Lib/site-packages");
        package_at(&site);
        // without `pyvenv.cfg` it is not known to be a venv
        assert_eq!(package_parent(&python), None);
        std::fs::write(dir.path().join("venv/pyvenv.cfg"), "").expect("cfg");
        assert_eq!(
            package_parent(&python),
            Some(site.canonicalize().expect("real"))
        );
        // an editable folder together with the wheel is two folders
        std::fs::write(
            site.join("_x.pth"),
            dir.path().join("venv").to_str().expect("utf-8"),
        )
        .expect("pth");
        package_at(&dir.path().join("venv"));
        assert_eq!(package_parent(&python), None);
    }
}
