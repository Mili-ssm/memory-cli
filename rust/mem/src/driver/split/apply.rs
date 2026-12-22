//! `apply`: the group reserved in the intent file, then `mem synthesis split --apply`, then the intent removed.

use super::reconcile::reconcile;
use super::run::{Run, said, text_field};
use crate::driver::jobs::new_group;
use crate::driver::{Step, os};
use mem_core::platform::safe_io;
use mem_core::py::json::value::PyValue;
use mem_core::split_auto::{INTENT_FILE, Intent, file_digest};
use std::path::Path;

/// `write_private`: an atomic replace, readable by the owner only.
pub(super) fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    safe_io::replace_file(path, text.as_bytes(), Some(0o600))
}

pub(super) fn apply(run: &mut Run, proposal: &PyValue, file: &Path) -> Step<()> {
    let group = new_group()?;
    let intent = Intent {
        group: group.clone(),
        part: text_field(proposal, "part")?.to_owned(),
        topic: text_field(proposal, "topic")?.to_owned(),
        digest: file_digest(&std::fs::read(file).map_err(os(file))?),
    };
    let path = run.folder.join(INTENT_FILE);
    write_private(&path, &intent.text()).map_err(os(&path))?;
    let found = run.mem(&["--apply", &file.to_string_lossy(), "--group", &group])?;
    if found.code == 0 {
        run.committed(&group)?;
        // the group stays reported; the next run reconciles a leftover intent as committed
        if let Err(error) = std::fs::remove_file(&path) {
            run.fail(&format!(
                "split intent of committed group {group} not removed: {error}"
            ))?;
        }
        return Ok(());
    }
    let detail = said(&found);
    // `false`: committed after all, or a failure is already recorded
    if reconcile(run)? {
        run.fail(&format!("mem synthesis split --apply failed: {detail}"))?;
    }
    Ok(())
}
