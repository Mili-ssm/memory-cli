//! `mem-research`: answer a question from memory, then (by depth) check it against the web (`driver::research`).
//! Every depth, `--dry-run` and `--self-check` run natively; `MEM_IMPL=python` and an installation this port cannot
//! read go to the Python entry before anything is written (`driver::defer_to_python`).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = mem::driver::research::answer(&args, &mem_core::config::Env::from_process())
    {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-research", &args));
}
