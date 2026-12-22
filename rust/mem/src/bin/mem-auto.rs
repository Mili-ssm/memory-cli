//! `mem-auto`: the automatic curation run. Not routed yet: `driver::auto` answers it natively; `MEM_IMPL=python` and
//! an environment that is no text go to the Python entry before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = mem::driver::auto::answer(&args, &mem_core::config::Env::from_process()) {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-auto", &args));
}
