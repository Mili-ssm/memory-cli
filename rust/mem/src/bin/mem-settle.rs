//! `mem-settle`: one bounded settling run in the background. Every argv goes to the Python entry for now
//! (`driver::defer_to_python`); the native run comes in later steps of Task 14.

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(mem::driver::defer_to_python("mem-settle", &args));
}
