//! `mem-synthesize`: write syntheses for topics without one. The topic forms, `--backfill` and `--self-check` run
//! natively (`driver::synthesize`); `MEM_IMPL=python`, an environment that is no text and an installation this port
//! cannot read go to the Python entry before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) =
        mem::driver::synthesize::answer(&args, &mem_core::config::Env::from_process())
    {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-synthesize", &args));
}
