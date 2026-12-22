//! `mem-integrate --undo RUN` (`cmd_undo`): undoes the groups of a run under the store's run lock; exit 2 on a refusal
//! (stderr names the file) or an unknown run.

use super::{Child, NAME, Places};
use crate::driver::jobs;
use mem_core::config::Env;
use mem_core::integrate::undo::{MemDone, undo};
use mem_core::platform::locks;
use mem_core::platform::text_mode::{write_stderr, write_stdout};

const REFUSED: i32 = 2;

fn say(text: &str) {
    write_stdout(&format!("{text}\n"));
}

fn complain(text: &str) {
    write_stderr(&format!("{NAME}: {text}\n"));
}

pub(super) fn command(places: &Places, env: &Env, run_id: &str) -> i32 {
    let Some(child) = Child::of(env, places.store) else {
        return REFUSED;
    };
    let lock = match jobs::take_lock(&places.auto) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            complain("a run holds the lock; nothing was undone");
            return REFUSED;
        }
        Err(error) => {
            complain(&error.text());
            return 1;
        }
    };
    let mem = child.mem(places.store);
    let mut call = |args: &[&str]| {
        mem.call(args)
            .map(|done| MemDone {
                code: done.code,
                stdout: done.stdout,
                stderr: done.stderr,
            })
            .map_err(|error| error.text())
    };
    let result = undo(places.store, &places.folder, run_id, &mut call);
    locks::release(lock);
    match result {
        Err(stopped) => {
            if stopped.undone > 0 {
                say(&format!("undone: {}", stopped.undone));
            }
            complain(&stopped.text);
            REFUSED
        }
        Ok(result) => {
            for group in &result.already_restored {
                say(&format!("already restored: group {group}"));
            }
            say(&format!("undone: {}", result.undone));
            say(&format!("remaining: {}", result.remaining));
            match result.refusal {
                Some(refusal) => {
                    complain(&refusal);
                    REFUSED
                }
                None => 0,
            }
        }
    }
}
