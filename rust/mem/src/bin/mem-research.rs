//! `mem-research`: answer a question from memory, then (by depth) check it against the web (`driver::research`).
//! Built and tested, not yet registered: Python's entry stays the one users start (design note 2026-12-18, R2).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = mem::driver::research::answer(&args, &mem_core::config::Env::from_process())
    {
        std::process::exit(code);
    }
    std::process::exit(mem::driver::defer_to_python("mem-research", &args));
}
