//! Finding and launching executables by name (`platform/executables.py`) and `find_claude`
//! (`hooks/find_claude.py`).
//!
//! Unix: a program is a file named `name` with an execute bit. Windows: the same program is `name.exe`, or a
//! `name.cmd`/`name.bat` script (npm installs `claude` and `codex` that way); there is no execute bit to test. A
//! `.cmd` or `.bat` is run by `cmd.exe`, which cuts an argument at its first newline and re-reads `& | < > ^ %`,
//! so a caller passes long text to one on standard input (`is_script`).
//!
//! The PATH rules: only absolute entries are searched, never the current folder (a hook runs with the user's
//! project there, so a repository could plant `git.exe` or `claude.bat`). Functions with a `_for` twin take the
//! system as `windows: bool`, which the Python tests fake with `monkeypatch`.

#![expect(
    clippy::implicit_hasher,
    reason = "a `HashMap` with the default hasher is what callers hold; a generic hasher would only add noise"
)]

use super::{WINDOWS, processes, safe_io};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

pub const SCRIPT_SUFFIXES: [&str; 2] = [".cmd", ".bat"];
const SUFFIXES: [&str; 3] = [".exe", ".cmd", ".bat"];
/// `NoDefaultCurrentDirectoryInExePath`, upper case: Windows folds variable names to upper case.
pub const NO_CWD_EXE: &str = "NODEFAULTCURRENTDIRECTORYINEXEPATH";
const CMD_SPECIAL: &str = "&|<>^%!\"\n\r";
/// `hooks/find_claude.py` `ENV_VARIABLE`.
pub const CLAUDE_ENV_VARIABLE: &str = "CLAUDE_CODE_EXECPATH";

#[must_use]
pub fn candidates(name: &str, allow_script: bool) -> Vec<String> {
    candidates_for(WINDOWS, name, allow_script)
}

/// `candidates`: the file names a program `name` can have in one folder, in preference order (without
/// `.cmd`/`.bat` when `allow_script` is false).
#[must_use]
pub fn candidates_for(windows: bool, name: &str, allow_script: bool) -> Vec<String> {
    if !windows {
        return vec![name.to_owned()];
    }
    SUFFIXES
        .iter()
        .filter(|suffix| allow_script || !SCRIPT_SUFFIXES.contains(suffix))
        .map(|suffix| format!("{name}{suffix}"))
        .collect()
}

fn lower_suffix(path: &Path) -> String {
    path.extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// `is_executable`: `path` is a file the system can run: an execute bit on Unix, an `.exe`/`.cmd`/`.bat` name on
/// Windows. Unix asks `access(2)` with `X_OK`, as Python's `os.access` does (an execute bit
/// of another user or a `noexec` mount counts the same way).
#[must_use]
pub fn is_executable(path: &Path) -> bool {
    is_executable_for(WINDOWS, path)
}

#[must_use]
pub fn is_executable_for(windows: bool, path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if windows {
        return SUFFIXES.contains(&lower_suffix(path).as_str());
    }
    #[cfg(unix)]
    {
        rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        true // no execute bit: a faked "POSIX" answer on Windows accepts any file, as `os.access` does there
    }
}

/// `find_in`: the executable `name` in the absolute `folder` (`mem` there is `mem.exe` on Windows), or `None`. A
/// folder that is not absolute is never searched.
#[must_use]
pub fn find_in(folder: &Path, name: &str, allow_script: bool) -> Option<PathBuf> {
    find_in_for(WINDOWS, folder, name, allow_script)
}

#[must_use]
pub fn find_in_for(
    windows: bool,
    folder: &Path,
    name: &str,
    allow_script: bool,
) -> Option<PathBuf> {
    // On Windows `\bin` and `C:bin` are not absolute: both need a drive and a root.
    if !folder.is_absolute() {
        return None;
    }
    candidates_for(windows, name, allow_script)
        .into_iter()
        .map(|file_name| folder.join(file_name))
        .find(|found| is_executable_for(windows, found))
}

/// `resolve`: the absolute path of program `name`, found only in the absolute entries of `path` (the `PATH`
/// variable when `None`), or `None`. The current folder and relative entries (`.`, `bin`, an empty entry) are
/// never searched. A Windows `.cmd`/`.bat` matches only with `allow_script`: `cmd.exe` re-reads `& | ^` in an
/// argument, so only a launch that goes through `refuse_unsafe_script` (claude, codex) asks for one.
#[must_use]
pub fn resolve(name: &str, path: Option<&str>, allow_script: bool) -> Option<String> {
    resolve_for(WINDOWS, name, &path_or_process(path), allow_script)
}

/// `path`, or the process's `PATH` when `None`: the one place `resolve` and `program` read the environment.
fn path_or_process(path: Option<&str>) -> Cow<'_, str> {
    path.map_or_else(
        || {
            Cow::Owned(
                std::env::var_os("PATH")
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
        },
        Cow::Borrowed,
    )
}

/// [`resolve`] over the `PATH` value `entries`, with the platform's rules chosen by `windows`.
#[must_use]
pub fn resolve_for(windows: bool, name: &str, entries: &str, allow_script: bool) -> Option<String> {
    split_path(windows, entries).find_map(|entry| {
        let found = find_in_for(windows, Path::new(&entry), name, allow_script)?;
        Some(found.to_string_lossy().into_owned())
    })
}

/// The entries of a PATH value, split on the platform's separator (`os.pathsep`, which follows the real system:
/// a faked Windows flag keeps `:` on Unix, as Python's does), without the quotes Windows entries may carry;
/// empty entries are dropped.
fn split_path(windows: bool, entries: &str) -> impl Iterator<Item = String> + '_ {
    let separator = if WINDOWS { ';' } else { ':' };
    entries.split(separator).filter_map(move |raw| {
        let entry = if windows { raw.trim_matches('"') } else { raw };
        (!entry.is_empty()).then(|| entry.to_owned())
    })
}

/// `program`: `resolve`, or a `NotFound` error where a bare name that is missing would raise the same.
///
/// # Errors
/// `NotFound`.
pub fn program(name: &str, path: Option<&str>, allow_script: bool) -> io::Result<String> {
    program_for(WINDOWS, name, &path_or_process(path), allow_script)
}

/// # Errors
/// `NotFound`.
pub fn program_for(
    windows: bool,
    name: &str,
    entries: &str,
    allow_script: bool,
) -> io::Result<String> {
    resolve_for(windows, name, entries, allow_script).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("program not found on an absolute PATH entry: {name}"),
        )
    })
}

/// `system_program`: the Windows system program `name` (`taskkill`) in `%SystemRoot%\System32`, never searched
/// for.
#[must_use]
pub fn system_program(name: &str) -> PathBuf {
    let root = ["SYSTEMROOT", "WINDIR"].iter().find_map(|variable| {
        std::env::var(variable)
            .ok()
            .filter(|value| !value.is_empty())
    });
    system_program_in(root.as_deref(), name)
}

/// [`system_program`] under the system folder `root` (`SYSTEMROOT`, else `WINDIR`; `C:\Windows` when neither is set).
#[must_use]
pub fn system_program_in(root: Option<&str>, name: &str) -> PathBuf {
    Path::new(root.unwrap_or(r"C:\Windows"))
        .join("System32")
        .join(format!("{name}.exe"))
}

/// `harden_env`: `env` with `NoDefaultCurrentDirectoryInExePath=1` on Windows, so a `cmd.exe` the child runs does
/// not look in the current folder first for a program; unchanged on Unix.
pub fn harden_env(env: &mut HashMap<String, String>) -> &mut HashMap<String, String> {
    harden_env_for(WINDOWS, env)
}

pub fn harden_env_for(
    windows: bool,
    env: &mut HashMap<String, String>,
) -> &mut HashMap<String, String> {
    if windows {
        env.insert(NO_CWD_EXE.to_owned(), "1".to_owned());
    }
    env
}

/// `script_unsafe_char`: the first character in `args` that `cmd.exe` would re-read when it runs a
/// `.cmd`/`.bat` (`& | < > ^ % ! "` or a newline), or `None`.
#[must_use]
pub fn script_unsafe_char<S: AsRef<str>>(args: &[S]) -> Option<char> {
    args.iter()
        .flat_map(|arg| arg.as_ref().chars())
        .find(|ch| CMD_SPECIAL.contains(*ch))
}

/// `is_script`: `path` names a Windows `.cmd` or `.bat` script (false on Unix).
#[must_use]
pub fn is_script(path: &Path) -> bool {
    is_script_for(WINDOWS, path)
}

#[must_use]
pub fn is_script_for(windows: bool, path: &Path) -> bool {
    windows && SCRIPT_SUFFIXES.contains(&lower_suffix(path).as_str())
}

/// `refuse_unsafe_script`: an error when `cmd` runs a Windows `.cmd`/`.bat` and the program path or an argument
/// holds a character that `cmd.exe` would re-read as syntax; any other `cmd` passes.
///
/// # Errors
/// The refusal, with the character.
pub fn refuse_unsafe_script(cmd: &[String]) -> io::Result<()> {
    refuse_unsafe_script_for(WINDOWS, cmd)
}

/// # Errors
/// The refusal, with the character.
pub fn refuse_unsafe_script_for(windows: bool, cmd: &[String]) -> io::Result<()> {
    let Some(program) = cmd.first() else {
        return Ok(());
    };
    if is_script_for(windows, Path::new(program))
        && let Some(ch) = script_unsafe_char(cmd)
    {
        return Err(io::Error::other(format!(
            "cannot launch {program} through cmd.exe: its path or an argument holds {ch:?}, which cmd.exe would re-read as syntax; \
             use a native .exe instead of the npm .cmd launcher (claude: install the native claude.exe, https://claude.ai/install.ps1)"
        )));
    }
    Ok(())
}

/// `write_python_launcher`: write a program `name` in `folder` that runs `source` with `interpreter` (Python's
/// `sys.executable`); return the path to run.
///
/// The code sits in `name.py`. Unix gets a `/bin/sh` file `name` that execs the interpreter (a `#!` line would
/// break on an interpreter path with a space); Windows gets `name.cmd`, which runs it from `%~dp0`. Both are
/// written through `safe_io::replace_file`, so a planted link at either name is replaced, never written through.
///
/// # Errors
/// Any write error.
pub fn write_python_launcher(
    folder: &Path,
    name: &str,
    interpreter: &Path,
    source: &str,
) -> io::Result<PathBuf> {
    write_launcher_for(WINDOWS, folder, name, interpreter, source)
}

/// # Errors
/// Any write error.
pub fn write_launcher_for(
    windows: bool,
    folder: &Path,
    name: &str,
    interpreter: &Path,
    source: &str,
) -> io::Result<PathBuf> {
    safe_io::replace_file(&folder.join(format!("{name}.py")), source.as_bytes(), None)?;
    let interpreter = interpreter.display();
    if windows {
        let launcher = folder.join(format!("{name}.cmd"));
        // `cmd.exe` wants CRLF line ends
        let text = format!("@\"{interpreter}\" \"%~dp0{name}.py\" %*\r\n");
        safe_io::replace_file(&launcher, text.as_bytes(), None)?;
        return Ok(launcher);
    }
    let launcher = folder.join(name);
    let text = format!("#!/bin/sh\nexec \"{interpreter}\" \"$0.py\" \"$@\"\n");
    safe_io::replace_file(&launcher, text.as_bytes(), Some(0o755))?;
    Ok(launcher)
}

/// `find_claude`: `CLAUDE_CODE_EXECPATH`, else the parent process's executable when it is `claude`, else the
/// `claude` command on the path; "" when there is none. Call it from the hook's own process: it reads the
/// parent's. `env` is the hook's environment.
#[must_use]
pub fn find_claude(env: &HashMap<String, String>) -> String {
    find_claude_with(WINDOWS, env, processes::parent_executable())
}

/// `find_claude` with the system and the parent's executable given.
#[must_use]
pub fn find_claude_with(
    windows: bool,
    env: &HashMap<String, String>,
    parent: Option<String>,
) -> String {
    if let Some(found) = env
        .get(CLAUDE_ENV_VARIABLE)
        .filter(|value| !value.is_empty())
    {
        return found.clone();
    }
    if let Some(parent) = parent.filter(|parent| {
        // `Path::file_name` splits on `\` only on Windows, and Python's `Path` does as the real system does
        let separators: &[char] = if windows { &['/', '\\'] } else { &['/'] };
        let name = parent.rsplit(separators).next().unwrap_or("");
        matches!(name, "claude" | "claude.exe")
    }) {
        return parent;
    }
    let path = env.get("PATH").map_or("", String::as_str);
    resolve_for(windows, "claude", path, true).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SEP: &str = if WINDOWS { ";" } else { ":" };

    fn plant(folder: &Path, file_name: &str) -> PathBuf {
        fs::create_dir_all(folder).unwrap();
        let planted = folder.join(file_name);
        fs::write(&planted, "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&planted, fs::Permissions::from_mode(0o755)).unwrap();
        }
        planted
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// Run `body` with the current folder set to `folder`: the folder is process-wide, so the tests that move it
    /// share one lock.
    fn in_folder(folder: &Path, body: impl FnOnce()) {
        static CWD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = CWD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = std::env::current_dir().unwrap();
        std::env::set_current_dir(folder).unwrap();
        body();
        std::env::set_current_dir(before).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn test_posix_executable_means_access_x_ok() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool");
        fs::write(&file, "x").unwrap();
        for (mode, expected) in [(0o644, false), (0o755, true)] {
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(is_executable_for(false, &file), expected, "{mode:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_posix_finds_only_an_executable_file_named_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("mem");
        fs::write(&plain, "x").unwrap();
        assert_eq!(find_in_for(false, dir.path(), "mem", true), None);
        let plain = plant(dir.path(), "mem");
        assert_eq!(find_in_for(false, dir.path(), "mem", true), Some(plain));
        plant(dir.path(), "other.exe");
        assert_eq!(find_in_for(false, dir.path(), "other", true), None);
        assert!(!is_script_for(false, &dir.path().join("claude.cmd")));
    }

    #[test]
    fn test_windows_finds_exe_cmd_and_bat() {
        for suffix in [".exe", ".cmd", ".bat"] {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(find_in_for(true, dir.path(), "mem", true), None);
            let found = dir.path().join(format!("mem{suffix}"));
            fs::write(&found, "x").unwrap(); // no execute bit: Windows has none
            assert_eq!(
                find_in_for(true, dir.path(), "mem", true),
                Some(found.clone())
            );
            assert_eq!(is_script_for(true, &found), suffix != ".exe");
            fs::write(dir.path().join("mem.txt"), "x").unwrap();
            assert!(!is_executable_for(true, &dir.path().join("mem.txt")));
        }
    }

    #[test]
    fn test_windows_prefers_exe_over_a_script() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["mem.cmd", "mem.exe"] {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        assert_eq!(
            find_in_for(true, dir.path(), "mem", true),
            Some(dir.path().join("mem.exe"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_the_python_launcher_runs_the_code_with_its_arguments() {
        // `sh` stands in for the interpreter, so no Python is needed: it runs `tool.py` as a shell script
        let dir = tempfile::tempdir().unwrap();
        let launcher =
            write_python_launcher(dir.path(), "tool", Path::new("/bin/sh"), "echo \"$1|$2\"\n")
                .unwrap();
        assert_eq!(launcher, dir.path().join("tool"));
        let done = std::process::Command::new(&launcher)
            .args(["a", "b"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), "a|b");
    }

    #[test]
    fn test_the_windows_launcher_is_a_crlf_cmd_next_to_its_script() {
        let dir = tempfile::tempdir().unwrap();
        let python = Path::new("C:/py/python.exe");
        let launcher = write_launcher_for(true, dir.path(), "tool", python, "print(1)\n").unwrap();
        assert_eq!(launcher, dir.path().join("tool.cmd"));
        assert!(dir.path().join("tool.py").is_file());
        assert_eq!(
            fs::read(&launcher).unwrap(),
            b"@\"C:/py/python.exe\" \"%~dp0tool.py\" %*\r\n"
        );
    }

    #[test]
    fn test_a_program_planted_in_the_current_folder_is_never_chosen() {
        let cases = [
            (false, "git"),
            (true, "git.exe"),
            (true, "claude.bat"),
            (true, "codex.cmd"),
        ];
        for (windows, planted) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (project, real) = (dir.path().join("project"), dir.path().join("real"));
            plant(&project, planted);
            fs::create_dir_all(&real).unwrap();
            let name = planted.split('.').next().unwrap();
            let scripts = is_script_for(true, Path::new(planted));
            let mixed = format!("{SEP}.{SEP}{}", real.display());
            in_folder(&project, || {
                assert_eq!(resolve_for(windows, name, &text(&real), scripts), None);
                assert_eq!(resolve_for(windows, name, &mixed, scripts), None);
                let found = plant(&real, planted);
                assert_eq!(
                    resolve_for(windows, name, &mixed, scripts),
                    Some(text(&found))
                );
            });
        }
    }

    #[test]
    fn test_a_relative_path_entry_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let tool = plant(&dir.path().join("bin"), "tool");
        in_folder(dir.path(), || {
            assert_eq!(resolve_for(false, "tool", "bin", false), None);
            assert_eq!(
                resolve_for(false, "tool", &text(&dir.path().join("bin")), false),
                Some(text(&tool))
            );
        });
    }

    #[test]
    fn test_resolve_takes_the_first_absolute_entry() {
        // Python also reads the PATH variable; the environment is process-wide, so the Rust test passes the value
        let dir = tempfile::tempdir().unwrap();
        let first = plant(&dir.path().join("a"), "tool");
        plant(&dir.path().join("b"), "tool");
        let path = format!(
            "{}{SEP}{}",
            dir.path().join("a").display(),
            dir.path().join("b").display()
        );
        assert_eq!(resolve_for(false, "tool", &path, false), Some(text(&first)));
        assert_eq!(resolve_for(false, "tool", "", false), None);
    }

    #[test]
    fn test_resolve_without_a_path_argument_reads_the_path_variable() {
        // read-only: the real PATH of the test run holds some program every system has
        let known = if cfg!(windows) { "cmd" } else { "sh" };
        let found = resolve(known, None, false).expect("the system shell is on PATH");
        assert!(Path::new(&found).is_absolute());
    }

    #[test]
    fn test_windows_finds_a_cmd_script_in_an_absolute_entry_and_prefers_exe() {
        let dir = tempfile::tempdir().unwrap();
        let script = plant(dir.path(), "codex.cmd");
        let entry = text(dir.path());
        assert_eq!(
            resolve_for(true, "codex", &entry, true),
            Some(text(&script))
        );
        let exe = plant(dir.path(), "codex.exe");
        assert_eq!(resolve_for(true, "codex", &entry, true), Some(text(&exe)));
    }

    #[test]
    fn test_program_raises_file_not_found_where_a_missing_bare_name_would() {
        let dir = tempfile::tempdir().unwrap();
        let error = program("no-such-program-xyz", Some(&text(dir.path())), false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn test_system_program_is_under_system32_whatever_the_path() {
        for root in [Some("D:/Win"), None] {
            let found = system_program_in(root, "taskkill");
            assert_eq!(
                found,
                Path::new(root.unwrap_or(r"C:\Windows"))
                    .join("System32")
                    .join("taskkill.exe")
            );
        }
    }

    #[test]
    fn test_a_script_is_chosen_only_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        plant(dir.path(), "git.cmd");
        plant(dir.path(), "claude.cmd");
        let entry = text(dir.path());
        assert_eq!(resolve_for(true, "git", &entry, false), None);
        assert!(program_for(true, "git", &entry, false).is_err());
        let claude = text(&dir.path().join("claude.cmd"));
        assert_eq!(
            resolve_for(true, "claude", &entry, true),
            Some(claude.clone())
        );
        assert_eq!(program_for(true, "claude", &entry, true).unwrap(), claude);
        let exe = plant(dir.path(), "git.exe");
        assert_eq!(program_for(true, "git", &entry, false).unwrap(), text(&exe));
    }

    #[test]
    fn test_find_in_never_searches_a_folder_that_is_not_absolute() {
        let dir = tempfile::tempdir().unwrap();
        plant(&dir.path().join("bin"), "tool");
        in_folder(dir.path(), || {
            assert_eq!(find_in_for(false, Path::new("bin"), "tool", false), None);
            assert!(find_in_for(false, &dir.path().join("bin"), "tool", false).is_some());
        });
    }

    #[test]
    fn test_cmd_special_characters_include_delayed_expansion_but_not_the_parentheses() {
        // `Read(//c/x)` permission rules sit in every claude argv: refusing `(` would refuse every `claude.cmd` run
        for ch in "!&|<>^%".chars() {
            assert_eq!(script_unsafe_char(&[format!("a{ch}")]), Some(ch));
        }
        assert_eq!(script_unsafe_char(&["Read(//c/x)"]), None);
    }

    #[test]
    fn test_harden_env_sets_the_cwd_exe_guard_on_windows_only() {
        let mut env = HashMap::new();
        assert!(!harden_env_for(false, &mut env).contains_key(NO_CWD_EXE));
        assert_eq!(harden_env_for(true, &mut env)[NO_CWD_EXE], "1");
    }

    #[test]
    fn test_refuse_unsafe_script_only_for_a_script_with_a_special_character() {
        let run = |program: &str, arg: &str| {
            refuse_unsafe_script_for(true, &[program.to_owned(), arg.to_owned()])
        };
        assert!(run("claude.cmd", "a&b").is_err());
        assert!(run("claude.cmd", "Read(//c/x)").is_ok());
        assert!(run("claude.exe", "a&b").is_ok());
        assert!(
            refuse_unsafe_script_for(false, &["claude.cmd".to_owned(), "a&b".to_owned()]).is_ok()
        );
    }

    // find_claude (tests/hooks/test_find_claude.py)

    fn env(pairs: &[(&str, String)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    fn claude_name() -> &'static str {
        if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        }
    }

    #[test]
    fn test_the_execpath_variable_wins_over_everything() {
        let dir = tempfile::tempdir().unwrap();
        plant(&dir.path().join("bin"), claude_name());
        let vars = env(&[
            ("CLAUDE_CODE_EXECPATH", "/x/claude".into()),
            ("PATH", text(&dir.path().join("bin"))),
        ]);
        let parent = Some("/opt/bin/claude".to_owned());
        assert_eq!(find_claude_with(WINDOWS, &vars, parent), "/x/claude");
    }

    #[test]
    fn test_a_claude_parent_process_is_taken() {
        for parent in ["/opt/bin/claude", "/opt/bin/claude.exe"] {
            assert_eq!(
                find_claude_with(WINDOWS, &HashMap::new(), Some(parent.to_owned())),
                parent
            );
        }
    }

    #[test]
    fn test_a_backslash_separates_the_parent_only_on_windows() {
        // Python: `Path("/x\\claude").name` is `x\\claude` on POSIX and `claude` on Windows
        let parent = Some("/x\\claude".to_owned());
        let path = env(&[("PATH", String::new())]);
        assert_eq!(find_claude_with(false, &path, parent.clone()), "");
        assert_eq!(find_claude_with(true, &path, parent), "/x\\claude");
    }

    #[test]
    fn test_another_parent_is_ignored_and_the_path_is_searched() {
        let dir = tempfile::tempdir().unwrap();
        let found = plant(&dir.path().join("bin"), claude_name());
        let path = format!(
            "{}{SEP}{}",
            dir.path().join("none").display(),
            dir.path().join("bin").display()
        );
        let got = find_claude_with(
            WINDOWS,
            &env(&[("PATH", path)]),
            Some("/usr/bin/bash".into()),
        );
        assert_eq!(got, text(&found));
    }

    #[test]
    fn test_the_path_is_searched_when_there_is_no_parent() {
        let dir = tempfile::tempdir().unwrap();
        let found = plant(&dir.path().join("bin"), claude_name());
        let got = find_claude_with(
            WINDOWS,
            &env(&[("PATH", text(&dir.path().join("bin")))]),
            None,
        );
        assert_eq!(got, text(&found));
    }

    #[test]
    fn test_the_result_is_empty_when_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            find_claude_with(WINDOWS, &env(&[("PATH", text(dir.path()))]), None),
            ""
        );
        assert_eq!(find_claude_with(WINDOWS, &HashMap::new(), None), "");
    }

    #[test]
    fn test_relative_path_entries_are_never_searched() {
        let dir = tempfile::tempdir().unwrap();
        plant(&dir.path().join("bin"), claude_name());
        in_folder(dir.path(), || {
            for path in ["bin", ".", "", &format!("bin{SEP}.")] {
                assert_eq!(
                    find_claude_with(WINDOWS, &env(&[("PATH", path.into())]), None),
                    ""
                );
            }
        });
    }

    #[test]
    fn test_an_absolute_entry_matches_after_a_relative_one() {
        let dir = tempfile::tempdir().unwrap();
        let found = plant(&dir.path().join("bin"), claude_name());
        let path = format!("bin{SEP}{}", dir.path().join("bin").display());
        assert_eq!(
            find_claude_with(WINDOWS, &env(&[("PATH", path)]), None),
            text(&found)
        );
    }

    #[test]
    fn test_a_windows_cmd_shim_is_found_when_no_exe_exists() {
        let dir = tempfile::tempdir().unwrap();
        let shim = plant(&dir.path().join("bin"), "claude.cmd");
        let path = text(&dir.path().join("bin"));
        assert_eq!(
            find_claude_with(true, &env(&[("PATH", path)]), None),
            text(&shim)
        );
    }

    #[test]
    fn test_a_windows_exe_is_preferred_to_the_cmd_shim() {
        let dir = tempfile::tempdir().unwrap();
        plant(&dir.path().join("bin"), "claude.cmd");
        let exe = plant(&dir.path().join("bin"), "claude.exe");
        let path = text(&dir.path().join("bin"));
        assert_eq!(
            find_claude_with(true, &env(&[("PATH", path)]), None),
            text(&exe)
        );
    }
}
