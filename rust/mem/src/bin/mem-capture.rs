//! `mem-capture`: memory capture from session transcripts. Not routed yet: `run` runs natively (`driver::capture`)
//! and `auto`, `sweep`, `exclude` and `ack` are refused; `MEM_IMPL=python`, an environment that is no text and a
//! case this port cannot read go to the Python entry before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = mem::driver::capture::answer(&args, &mem_core::config::Env::from_process())
    {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-capture", &args));
}
