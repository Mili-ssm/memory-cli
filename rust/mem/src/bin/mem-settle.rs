//! `mem-settle`: one bounded settling run in the background. `run`, `status` and `ack` run natively
//! (`driver::settle`); every other argv, and every case the native code leaves to Python, goes to the Python entry
//! before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = mem::driver::settle::answer(&args, &mem_core::config::Env::from_process()) {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-settle", &args));
}
