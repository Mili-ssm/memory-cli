use super::{
    Env, StoreSource, account_home, config_dir_for, data_dir_for, default_store_path_for,
    expanduser, is_day, resolve_store_for, state_dir_for, store_source_for, today,
};
use std::path::PathBuf;

fn env<'a>(pairs: &[(&'a str, &'a str)]) -> Env {
    Env::from_pairs(pairs.iter().copied())
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the expected value of a function that returns an `Option`"
)]
fn p(text: &str) -> Option<PathBuf> {
    Some(PathBuf::from(text))
}

#[test]
fn config_dir_prefers_xdg_then_local_app_data_on_windows_then_home() {
    let all = env(&[
        ("XDG_CONFIG_HOME", "/x"),
        ("LOCALAPPDATA", "/l"),
        ("HOME", "/h"),
    ]);
    assert_eq!(config_dir_for(false, &all), p("/x/agent-memory"));
    let no_xdg = env(&[("LOCALAPPDATA", "/l"), ("HOME", "/h")]);
    assert_eq!(config_dir_for(true, &no_xdg), p("/l/agent-memory/config"));
    assert_eq!(config_dir_for(false, &no_xdg), p("/h/.config/agent-memory"));
    assert_eq!(config_dir_for(false, &env(&[])), None);
    assert_eq!(config_dir_for(true, &env(&[("XDG_CONFIG_HOME", "")])), None);
}

#[test]
fn data_dir_prefers_mem_data_then_xdg_state_then_local_app_data_then_home() {
    let all = env(&[
        ("MEM_DATA", "/d"),
        ("XDG_STATE_HOME", "/s"),
        ("LOCALAPPDATA", "/l"),
        ("HOME", "/h"),
    ]);
    assert_eq!(data_dir_for(false, &all), p("/d"));
    let no_data = env(&[
        ("XDG_STATE_HOME", "/s"),
        ("LOCALAPPDATA", "/l"),
        ("HOME", "/h"),
    ]);
    assert_eq!(data_dir_for(false, &no_data), p("/s/agent-memory"));
    let no_xdg = env(&[("LOCALAPPDATA", "/l"), ("HOME", "/h")]);
    assert_eq!(data_dir_for(true, &no_xdg), p("/l/agent-memory/state"));
    assert_eq!(
        data_dir_for(false, &no_xdg),
        p("/h/.local/state/agent-memory")
    );
    assert_eq!(data_dir_for(false, &env(&[])), None);
}

#[test]
fn default_store_path_follows_xdg_data_then_local_app_data_then_home() {
    let xdg = env(&[("XDG_DATA_HOME", "/dd"), ("HOME", "/h")]);
    assert_eq!(
        default_store_path_for(false, &xdg),
        p("/dd/agent-memory/store")
    );
    let local = env(&[("LOCALAPPDATA", "/l"), ("HOME", "/h")]);
    assert_eq!(
        default_store_path_for(true, &local),
        p("/l/agent-memory/data/store")
    );
    assert_eq!(
        default_store_path_for(false, &local),
        p("/h/.local/share/agent-memory/store")
    );
    assert_eq!(default_store_path_for(false, &env(&[])), None);
}

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, rest: &str) -> PathBuf {
        self.dir.path().join(rest)
    }

    fn write(&self, rest: &str, text: &[u8]) {
        let path = self.path(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn env(&self, extra: &[(&str, &str)]) -> Env {
        let home = self.dir.path().to_str().unwrap();
        let mut pairs = vec![("HOME", home)];
        pairs.extend_from_slice(extra);
        Env::from_pairs(pairs)
    }
}

#[test]
fn the_root_argument_beats_the_environment_and_the_config_file() {
    let home = Home::new();
    home.write(".config/agent-memory/store", b"/from/file\n");
    let env = home.env(&[("MEM_STORE", "/from/env")]);
    assert_eq!(
        store_source_for(false, Some("/arg"), &env),
        Some(StoreSource::Root)
    );
    assert_eq!(resolve_store_for(false, Some("/arg"), &env), Ok(p("/arg")));
    // an empty argument counts as unset
    assert_eq!(
        store_source_for(false, Some(""), &env),
        Some(StoreSource::MemStore)
    );
    assert_eq!(resolve_store_for(false, None, &env), Ok(p("/from/env")));
}

#[test]
fn an_empty_mem_store_falls_through_to_the_config_file_first_line_stripped() {
    let home = Home::new();
    home.write(".config/agent-memory/store", b"  /from/file  \nignored\n");
    let env = home.env(&[("MEM_STORE", "")]);
    assert_eq!(
        store_source_for(false, None, &env),
        Some(StoreSource::ConfigFile)
    );
    assert_eq!(resolve_store_for(false, None, &env), Ok(p("/from/file")));
}

#[test]
fn a_blank_config_file_or_one_that_is_not_utf8_names_no_store() {
    let home = Home::new();
    home.write(".config/agent-memory/store", b"   \n/second\n");
    assert_eq!(store_source_for(false, None, &home.env(&[])), None);
    home.write(".config/agent-memory/store", &[0xff, 0xfe, b'\n']);
    assert_eq!(store_source_for(false, None, &home.env(&[])), None);
}

#[test]
fn the_default_store_counts_only_when_it_holds_the_marker() {
    let home = Home::new();
    let env = home.env(&[]);
    std::fs::create_dir_all(home.path(".local/share/agent-memory/store")).unwrap();
    assert_eq!(resolve_store_for(false, None, &env), Ok(None));
    home.write(
        ".local/share/agent-memory/store/mem-store.yaml",
        b"format: 1\n",
    );
    assert_eq!(
        store_source_for(false, None, &env),
        Some(StoreSource::Default)
    );
    assert_eq!(
        resolve_store_for(false, None, &env),
        Ok(Some(home.path(".local/share/agent-memory/store")))
    );
}

#[test]
fn a_named_store_is_not_checked_for_existence() {
    let env = env(&[("MEM_STORE", "/does/not/exist")]);
    assert_eq!(
        resolve_store_for(false, None, &env),
        Ok(p("/does/not/exist"))
    );
}

#[test]
fn no_variables_and_no_arguments_name_no_store() {
    assert_eq!(resolve_store_for(false, None, &env(&[])), Ok(None));
}

#[test]
fn a_tilde_expands_from_home_and_a_user_form_is_left_to_python() {
    let env = env(&[("MEM_STORE", "~/notes"), ("HOME", "/h/")]);
    assert_eq!(resolve_store_for(false, None, &env), Ok(p("/h/notes")));
    let bare = Env::from_pairs([("MEM_STORE", "~"), ("HOME", "/h")]);
    assert_eq!(resolve_store_for(false, None, &bare), Ok(p("/h")));
    let user = Env::from_pairs([("MEM_STORE", "~bob/x"), ("HOME", "/h")]);
    assert!(resolve_store_for(false, None, &user).is_err());
    let nohome = Env::from_pairs([("MEM_STORE", "~/x")]);
    assert!(resolve_store_for(false, None, &nohome).is_err());
    let win = Env::from_pairs([("MEM_STORE", "~\\x"), ("USERPROFILE", "C:\\u")]);
    assert_eq!(resolve_store_for(true, None, &win), Ok(p("C:\\u/x")));
}

#[test]
fn expanduser_follows_posixpath_for_a_home_of_the_root() {
    let at = |home: &str, raw: &str| expanduser(false, raw, &env(&[("HOME", home)])).ok();
    assert_eq!(at("/", "~/x"), p("/x"));
    assert_eq!(at("/", "~"), p("/"));
    assert_eq!(at("/h/", "~/x/y"), p("/h/x/y"));
    assert_eq!(at("/h", "~"), p("/h"));
}

#[test]
fn state_dir_is_the_data_dir_or_the_home_the_account_gives() {
    assert_eq!(state_dir_for(false, &env(&[("MEM_DATA", "/d")])), p("/d"));
    assert_eq!(
        state_dir_for(false, &env(&[("HOME", "/h/")])),
        p("/h/.local/state/agent-memory")
    );
    // a variable that exists but is empty is the root, as `Path.home()` reads it
    assert_eq!(
        state_dir_for(false, &env(&[("HOME", "")])),
        p("/.local/state/agent-memory")
    );
    assert_eq!(
        state_dir_for(true, &env(&[("USERPROFILE", "C:\\u")])),
        p("C:\\u/.local/state/agent-memory")
    );
    assert_eq!(account_home(true, &env(&[])), None);
    assert_eq!(
        account_home(true, &env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\u")])),
        p("C:\\u")
    );
}

#[test]
fn a_windows_home_path_joins_as_ntpath_does() {
    let home = |drive: &str, path: &str| {
        account_home(true, &env(&[("HOMEDRIVE", drive), ("HOMEPATH", path)]))
    };
    // a bare drive letter takes a relative path as it is
    assert_eq!(home("C:", "Users\\x"), p("C:Users\\x"));
    assert_eq!(home("C:\\", "Users\\x"), p("C:\\Users\\x"));
    assert_eq!(home("D:\\h", "u"), p("D:\\h\\u"));
    assert_eq!(home("D:\\h\\", "u"), p("D:\\h\\u"));
    assert_eq!(home("", "Users\\x"), p("Users\\x"));
}

#[test]
fn windows_names_are_upper_cased_as_os_environ_keys_them() {
    let vars = || {
        [("LocalAppData", "C:\\l"), ("Path", "x")]
            .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)))
    };
    let windows = Env::from_vars(true, vars());
    assert_eq!(state_dir_for(true, &windows), p("C:\\l/agent-memory/state"));
    assert_eq!(windows.get("PATH"), Some("x"));
    let posix = Env::from_vars(false, vars());
    assert_eq!(posix.get("LOCALAPPDATA"), None);
    assert_eq!(posix.get("LocalAppData"), Some("C:\\l"));
}

#[cfg(unix)]
#[test]
fn without_home_the_account_gives_one() {
    let home = account_home(false, &env(&[])).expect("the test account has a home");
    assert!(home.is_absolute(), "{home:?}");
}

#[test]
fn a_clock_pin_is_taken_only_as_an_existing_day() {
    for ok in ["2026-12-05", "2024-02-29", "0001-01-01"] {
        assert!(is_day(ok), "{ok}");
    }
    for bad in [
        "2026-02-29",
        "2026-13-01",
        "20261205",
        "2026-1-05",
        "0000-01-01",
        "x",
        "+026-12-05",
        "2026-12-05 ",
    ] {
        assert!(!is_day(bad), "{bad}");
    }
}

#[test]
fn an_empty_day_pin_is_no_pin_as_in_python() {
    let pinned = env(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "2026-01-02")]);
    assert_eq!(today(&pinned), "2026-01-02");
    let empty = today(&env(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "")]));
    assert!(is_day(&empty), "{empty:?}");
}

#[cfg(unix)]
#[test]
fn a_value_that_is_not_text_is_unset_but_known_as_unreadable() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let env = Env::from_vars(
        false,
        [
            ("BAD".into(), OsString::from_vec(vec![0xff])),
            ("GOOD".into(), "x".into()),
        ],
    );
    assert_eq!(env.get("BAD"), None);
    assert!(env.is_unreadable("BAD"));
    assert!(!env.is_unreadable("GOOD"));
    assert!(!env.is_unreadable("MISSING"));
}
