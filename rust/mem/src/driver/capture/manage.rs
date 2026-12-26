//! The owner's commands (`cmd_exclude`, `cmd_ack`): keep a transcript out of automatic capture, and clear the
//! failure line of a background run.

use super::NAME;
use super::auto::take_lock;
use super::cli::Parsed;
use crate::driver::jobs;
use crate::driver::run as kit;
use mem_core::capture::background::LOCK_WAIT_SECONDS;
use mem_core::capture::state;
use mem_core::config::{Env, expand_user, state_dir};
use mem_core::platform::text_mode;
use std::path::Path;

const EXIT_FAILED: i32 = 1;

pub(super) fn answer(command: &Parsed, env: &Env) -> Option<i32> {
    let data = state_dir(env)?;
    match command {
        Parsed::Exclude(transcript) => {
            let transcript = expand_user(transcript, env).ok()?;
            Some(exclude(env, &data, &transcript))
        }
        _ => Some(ack(&data)),
    }
}

fn failed(message: &str) -> i32 {
    text_mode::write_stderr(&format!("{NAME}: {message}\n"));
    EXIT_FAILED
}

/// Wait for a capture in flight, then record the exclusion under the same lock.
fn exclude(env: &Env, data: &Path, transcript: &Path) -> i32 {
    let held = take_lock(env, &state::capture_dir(data), LOCK_WAIT_SECONDS);
    let recorded = match held {
        Ok(Some(_lock)) => state::exclude(data, transcript),
        Ok(None) => return failed("capture lock timed out; exclusion was not recorded"),
        Err(stop) => Err(stop.error()),
    };
    match recorded {
        Ok(()) => {
            text_mode::write_stdout("Automatic capture excluded for this transcript.\n");
            0
        }
        Err(error) => failed(&format!("could not record exclusion: {}", error.message)),
    }
}

fn ack(data: &Path) -> i32 {
    match kit::ack(&state::capture_dir(data), jobs::now(), false) {
        Ok(()) => {
            text_mode::write_stdout("acknowledged: the failure line is cleared\n");
            0
        }
        Err(error) => failed(&format!(
            "cannot clear the failure line: {}",
            error.error().message
        )),
    }
}
