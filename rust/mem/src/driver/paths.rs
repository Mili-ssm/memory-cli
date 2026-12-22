//! The folders a driver run makes and the permission rules over them, shared by the drivers.

use super::Step;
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{Win32Error, io_error, is_file};
use mem_core::headless;
use mem_core::memories::GLOBAL_DIR;
use mem_core::py::{self, PyError};
use std::fs;
use std::path::{Path, PathBuf};

/// The mode of a run's private folders: the sessions' transcripts are private (`PRIVATE_MODE`).
#[cfg(unix)]
const PRIVATE_MODE: u32 = 0o700;

/// A failed `Path.mkdir` on `path` as Python words it: a Win32 call, so `[WinError N] text` on Windows.
fn mkdir_error(path: &Path, error: std::io::Error) -> PyError {
    let error = if cfg!(windows) {
        Win32Error::wrap(error)
    } else {
        error
    };
    io_error(path, &error)
}

/// `path.mkdir(parents=True, exist_ok=True)`.
pub(crate) fn make_dirs(path: &Path) -> Step<()> {
    fs::create_dir_all(path).map_err(|error| mkdir_error(path, error))
}

/// `path.mkdir()`: no parents, and `FileExistsError` when it exists.
pub(crate) fn make_dir(path: &Path) -> Step<()> {
    fs::create_dir(path).map_err(|error| mkdir_error(path, error))
}

/// `path.mkdir(mode=0o700)`: the folder is private to its owner (the mode does nothing on Windows).
pub(crate) fn make_private_dir(path: &Path) -> Step<()> {
    #[cfg_attr(
        not(unix),
        allow(unused_mut, reason = "only the Unix body sets the mode")
    )]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, PRIVATE_MODE);
    builder
        .create(path)
        .map_err(|error| mkdir_error(path, error))
}

/// The rule that lets a session use `tool` on every file under `folder`.
pub(crate) fn permission_rule(tool: &str, folder: &Path) -> String {
    format!("{tool}({}/**)", headless::permission_path(folder))
}

/// `locations.global_memories_root`: the folder of global memories, as the background commands see it.
pub(crate) fn global_memories(env: &Env) -> Option<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::{make_dir, make_private_dir};

    #[test]
    fn a_folder_that_exists_is_worded_as_python_words_it_on_each_system() {
        let root = tempfile::tempdir().unwrap();
        let wanted = if cfg!(windows) {
            "[WinError 183] Cannot create a file when that file already exists: "
        } else {
            "[Errno 17] File exists: "
        };
        for made in [make_dir(root.path()), make_private_dir(root.path())] {
            let message = made.unwrap_err().message;
            assert!(message.starts_with(wanted), "{message}");
        }
    }
}
