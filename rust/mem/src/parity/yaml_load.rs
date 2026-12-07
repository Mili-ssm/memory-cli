//! `mem __yaml-load --profile safe|hub`: a hidden, test-only entry for the differential tests (`tests/parity/test_yaml_load.py`, `test_roundtrip.py`).
//! It reads frontmatter YAML on stdin and prints its canonical JSON (`mem_core::yaml::to_json`); a text the loader
//! refuses prints the reason on stderr and exits 1, a usage error exits 2. Not in `--help`, not a supported command.

use mem_core::yaml::{self, Profile};
use std::ffi::OsString;
use std::io::Read;

/// The command word that selects this entry.
pub(super) const COMMAND: &str = "__yaml-load";

fn profile(args: &[OsString]) -> Option<Profile> {
    match args {
        [flag, name] if flag == "--profile" => match name.to_str()? {
            "safe" => Some(Profile::Safe),
            "hub" => Some(Profile::Hub),
            _ => None,
        },
        _ => None,
    }
}

/// Runs the entry with the arguments after the command word and returns the exit code.
pub(super) fn run(args: &[OsString]) -> i32 {
    let Some(profile) = profile(args) else {
        eprintln!("usage: mem __yaml-load --profile safe|hub < frontmatter");
        return 2;
    };
    let mut text = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut text) {
        eprintln!("cannot read standard input: {error}");
        return 2;
    }
    match yaml::load(&text, profile) {
        Ok(value) => {
            println!("{}", yaml::to_json(&value));
            0
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::profile;
    use mem_core::yaml::Profile;
    use std::ffi::OsString;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_known_profile_is_accepted() {
        assert_eq!(profile(&args(&["--profile", "safe"])), Some(Profile::Safe));
        assert_eq!(profile(&args(&["--profile", "hub"])), Some(Profile::Hub));
        assert_eq!(profile(&args(&["--profile", "x"])), None);
        assert_eq!(profile(&args(&[])), None);
    }
}
