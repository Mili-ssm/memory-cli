//! The briefs of `run.py` that fill, reword and digest send, as `str.format` templates. The files are Python's
//! constants, which `tests/parity/test_corroborate_briefs.py` holds them to.

pub const FILL_BRIEF: &str = include_str!("briefs/fill.md");
pub const CHECK_BRIEF: &str = include_str!("briefs/check.md");
pub const REWORD_BRIEF: &str = include_str!("briefs/reword.md");
pub const DIGEST_BRIEF: &str = include_str!("briefs/digest.md");
pub const DIGEST_CHECK_BRIEF: &str = include_str!("briefs/digest-check.md");
