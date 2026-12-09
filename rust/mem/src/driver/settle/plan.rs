//! What a `mem-settle status` or `ack` call decides before it touches anything: which store and where its state
//! lives. Each decision reads the world (environment, files) and writes nothing; `None` hands the call to Python.

use super::cli::Args;
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{is_file, resolve};
use std::path::{Path, PathBuf};

/// The store a call is about.
pub(super) enum Store {
    Found(PathBuf),
    /// No store, or a folder without the marker: what `no store at` shows (`None` prints as `None`).
    Missing(Option<String>),
}

/// A path as Python's `str(Path(...))` prints it: absolute and already in its normal form.
fn plain(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let normal: PathBuf = path.components().collect();
    (path.is_absolute() && normal.as_os_str() == path.as_os_str()).then_some(text)
}

/// `_requested_store` and the marker check of `main`; `None` for a path this port does not read the way Python does.
pub(super) fn store_of(args: &Args, env: &Env) -> Option<Store> {
    let store = match &args.store {
        Some(raw) => Some(resolve(&config::expand_user(raw, env).ok()?)),
        None => config::resolve_store(None, env).ok()?,
    };
    let Some(store) = store else {
        return Some(Store::Missing(None));
    };
    let shown = plain(&store)?.to_owned();
    Some(if is_file(&store.join(STORE_MARKER)) {
        Store::Found(store)
    } else {
        Store::Missing(Some(shown))
    })
}

/// `jobs.state_dir()` and `settle_dir`: where this store's settling runs keep their files.
pub(super) fn state_of(store: &Path, env: &Env) -> Option<PathBuf> {
    mem_core::session::store_dir(&config::state_dir(env)?, "settle", store).ok()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::plain;
    #[cfg(unix)]
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn a_path_is_plain_when_python_prints_it_unchanged() {
        assert_eq!(plain(Path::new("/a/b")), Some("/a/b"));
        for odd in ["/a//b", "/a/./b", "/a/b/", "rel"] {
            assert_eq!(plain(Path::new(odd)), None, "{odd}");
        }
    }
}
