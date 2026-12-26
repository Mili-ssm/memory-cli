//! The folders a driver run makes and the permission rules over them, shared by the drivers.

use super::Step;
use crate::driver::Stop;
use mem_core::files::{Win32Error, io_error};
use mem_core::headless;
use mem_core::platform::files::{self, OpenFlags};
use mem_core::py::PyError;
use std::fs;
use std::io::Write as _;
use std::path::Path;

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
    fs::create_dir_all(path)
        .map_err(|error| mkdir_error(path, error))
        .map_err(Stop::from)
}

/// `path.mkdir()`: no parents, and `FileExistsError` when it exists.
pub(crate) fn make_dir(path: &Path) -> Step<()> {
    fs::create_dir(path)
        .map_err(|error| mkdir_error(path, error))
        .map_err(Stop::from)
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
        .map_err(Stop::from)
}

/// The rule that lets a session use `tool` on every file under `folder`.
pub(crate) fn permission_rule(tool: &str, folder: &Path) -> String {
    format!("{tool}({}/**)", headless::permission_path(folder))
}

/// `jobs.repo_above`: the nearest folder, `folder` or an ancestor, that holds an entry named `.git`.
pub(crate) fn repo_above(folder: &Path) -> Option<&Path> {
    folder
        .ancestors()
        .find(|each| fs::symlink_metadata(each.join(".git")).is_ok())
}

/// `jobs.write_private`: never through a link at `path`; the mode is set before anything is written.
///
/// # Errors
/// The open, the mode or the write.
pub(crate) fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let flags = OpenFlags {
        read: false,
        write: true,
        append: false,
        create: true,
        truncate: true,
        mode: 0o600,
    };
    let mut file = files::open_nofollow(path, flags)?;
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(text.as_bytes())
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
            let message = made.unwrap_err().error().message;
            assert!(message.starts_with(wanted), "{message}");
        }
    }
}
