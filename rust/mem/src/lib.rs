//! What the `mem` command and the driver binaries (`mem-settle`, ...) share: the way to the sibling Python engine of
//! the same installation. Everything else stays in the `mem` binary.

#![expect(
    clippy::print_stderr,
    reason = "the failure to start the engine is told on the terminal"
)]

pub mod driver;
pub mod fallback;
pub mod installation;
pub mod protocol;
