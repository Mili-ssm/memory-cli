//! `_init_store_create`: the writes of `mem init`, in Python's order. Nothing here defers: once the first folder is
//! made, a failure ends the call the way Python does, with `mem: {error}` and exit 2 (`Err` holds that text).

use super::pytext::os_error;
use mem_core::config;
use mem_core::platform::safe_io::replace_file;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const FOLDERS: [&str; 5] = [
    "literature",
    "knowledge",
    "research",
    "memories",
    "syntheses",
];
const FILES: [(&str, &str); 2] = [
    (config::STORE_MARKER, "format: 1\n"),
    ("topics.yaml", "notes: {description: General notes}\n"),
];

/// The four templates of a store, embedded from `memory_cli/templates/` when the binary is built (the wheel is
/// built from the same tree, so they match the package). `the_embedded_templates_are_the_package_folder` guards it.
const TEMPLATES: [(&str, &[u8]); 4] = [
    (
        "knowledge.md",
        include_bytes!("../../../../../memory_cli/templates/knowledge.md"),
    ),
    (
        "literature.md",
        include_bytes!("../../../../../memory_cli/templates/literature.md"),
    ),
    (
        "research.md",
        include_bytes!("../../../../../memory_cli/templates/research.md"),
    ),
    (
        "synthesis.md",
        include_bytes!("../../../../../memory_cli/templates/synthesis.md"),
    ),
];

/// `Path.mkdir(parents=True, exist_ok=True)`: the error names the path that failed.
fn make_parents(path: &Path) -> Result<(), (std::io::Error, PathBuf)> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match path.parent().filter(|parent| *parent != path) {
                None => Err((error, path.to_owned())),
                Some(parent) => {
                    make_parents(parent)?;
                    make_folder(path)
                }
            }
        }
        Err(_) if path.is_dir() => Ok(()),
        Err(error) => Err((error, path.to_owned())),
    }
}

/// `Path.mkdir(exist_ok=True)`.
fn make_folder(path: &Path) -> Result<(), (std::io::Error, PathBuf)> {
    match std::fs::create_dir(path) {
        Err(_) if path.is_dir() => Ok(()),
        other => other.map_err(|error| (error, path.to_owned())),
    }
}

/// The templates written into a new `templates` folder: content and names of the package's, not its modes and times.
fn write_templates(target: &Path) -> Result<(), String> {
    std::fs::create_dir(target).map_err(|e| os_error(&e, target))?;
    for (name, bytes) in TEMPLATES {
        let path = target.join(name);
        std::fs::write(&path, bytes).map_err(|e| os_error(&e, &path))?;
    }
    Ok(())
}

/// Makes the folders, the templates and the two files of what is missing; what exists stays.
pub(super) fn create(folder: &Path) -> Result<(), String> {
    let wording = |(error, path): (std::io::Error, PathBuf)| os_error(&error, &path);
    make_parents(folder).map_err(wording)?;
    for name in FOLDERS {
        make_folder(&folder.join(name)).map_err(wording)?;
    }
    let target = folder.join("templates");
    if !target.exists() {
        write_templates(&target)?;
    }
    for (name, text) in FILES {
        let path = folder.join(name);
        if !path.exists() {
            // Python's temporary name is random: the message names the target's own beside it
            replace_file(&path, text.as_bytes(), None)
                .map_err(|e| os_error(&e, &folder.join(format!(".{name}.tmp"))))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::TEMPLATES;

    /// The package folder `memory_cli/templates/` holds exactly the embedded files, with their content.
    #[test]
    fn the_embedded_templates_are_the_package_folder() {
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../memory_cli/templates");
        let mut found: Vec<String> = std::fs::read_dir(&folder)
            .expect("the templates folder")
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        let mut embedded: Vec<&str> = TEMPLATES.iter().map(|(name, _)| *name).collect();
        embedded.sort_unstable();
        assert_eq!(found, embedded);
        for (name, bytes) in TEMPLATES {
            assert_eq!(std::fs::read(folder.join(name)).unwrap(), bytes, "{name}");
        }
    }
}
