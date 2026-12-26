//! What one driver run leaves on disk, decided here once for every driver: its settings file, its folder, its status
//! and its logs.

use mem_core::platform::safe_io;
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use std::io;
use std::path::Path;

/// The `settings.json` of a session: `entries`, then the hooks off (a session of a driver must not commit or start a
/// run). Readable by the owner only, and put in place whole.
///
/// # Errors
/// The file cannot be written.
pub(crate) fn write_settings(path: &Path, mut entries: Vec<(String, PyValue)>) -> io::Result<()> {
    entries.push(("disableAllHooks".to_owned(), PyValue::Bool(true)));
    let text = PyValue::Dict(entries).dumps(Mode::AsciiSurrogateEscape);
    safe_io::replace_file(path, text.as_bytes(), Some(0o600))
}

#[cfg(test)]
mod tests {
    use super::{PyValue, write_settings};

    #[test]
    fn the_settings_turn_the_hooks_off_and_are_private() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        write_settings(&path, vec![("a".to_owned(), PyValue::Bool(false))]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, r#"{"a": false, "disableAllHooks": true}"#);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
