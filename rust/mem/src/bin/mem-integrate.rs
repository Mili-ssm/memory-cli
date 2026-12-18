//! `mem-integrate`: join loose notes to the parts of syntheses. Not routed yet: `status`, `undo`, `run --dry-run`
//! and the recovery of a killed run run natively (`driver::integrate`); `MEM_IMPL=python`, an environment that is no
//! text and an installation this port cannot read go to the Python entry before anything is written
//! (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) =
        mem::driver::integrate::answer(&args, &mem_core::config::Env::from_process())
    {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-integrate", &args));
}
