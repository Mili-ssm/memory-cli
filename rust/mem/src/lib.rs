//! What the `mem` command and the driver binaries (`mem-settle`, ...) share: the way to the sibling Python engine of
//! the same installation. Everything else stays in the `mem` binary.

#![expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "the failure to start the engine and what a driver reports are told on the terminal"
)]

pub mod driver;
pub mod fallback;
pub mod installation;
pub mod protocol;
