//! The `mem` command. No command is ported yet, so every argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.

mod fallback;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(fallback::run(&args));
}
