//! `mem-synthesize`: write syntheses for topics without one (`driver::synthesize`). Built and tested, not yet
//! registered: Python's entry stays the one users start (design note 2026-12-18, S2).

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(mem::driver::synthesize::answer(
        &args,
        &mem_core::config::Env::from_process(),
    ));
}
