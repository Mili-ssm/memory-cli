//! `mem-integrate --self-check`.

use super::NAME;
use mem_core::config::Env;

#[expect(
    clippy::unnecessary_wraps,
    reason = "the real check may hand a call to Python"
)]
pub(super) fn answer(_env: &Env) -> Option<i32> {
    Some(crate::driver::refuse(NAME, "not yet"))
}
