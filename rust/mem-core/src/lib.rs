//! Engine logic shared by the `mem` binary; ported module by module from `memory_cli`.

pub mod capture;
pub mod config;
pub mod corroborate;
pub mod files;
pub mod frontmatter;
pub mod headless;
pub mod integrate;
pub mod memories;
pub mod net;
pub mod notes;
mod parallel;
pub mod platform;
pub mod py;
pub mod research;
pub mod runner;
pub mod session;
pub mod split_auto;
pub mod store_history;
pub mod synthesize;
pub mod usage;
pub mod yaml;

/// The crate version, which CI keeps equal to `pyproject.toml`.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_semver_shaped() {
        assert_eq!(version().split('.').count(), 3);
    }
}
