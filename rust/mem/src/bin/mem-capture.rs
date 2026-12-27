//! `mem-capture`: memory capture from session transcripts. `driver::capture` answers it natively; `MEM_IMPL=python`,
//! an environment that is no text and a case this port cannot read go to the Python entry before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(mem::driver::capture::answer(
        &args,
        &mem_core::config::Env::from_process(),
    ));
}
