//! The `mem` command. Handles `--version` itself; every other argv runs the Python engine of the same installation
//! (`python -P -m memory_cli <argv>`) until its command is ported.

mod fallback;

use std::ffi::OsString;

use clap::Parser;

/// Only `--version` is parsed here: `--help`, options and commands belong to the Python engine, so they are captured
/// untouched in `args`.
#[derive(Parser)]
#[command(
    name = "mem",
    version = mem_core::version(),
    disable_help_flag = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
    args: Vec<OsString>,
}

fn main() {
    let cli = Cli::parse();
    std::process::exit(fallback::run(&cli.args));
}
