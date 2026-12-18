//! The scope guard (`guard_parts`, `_put_back`): a fixer may change only the parts its report names; what it changed
//! elsewhere is put back through `mem synthesis edit`, so the undo log and `mem check` stay consistent.

use crate::driver::Step;
use crate::driver::mem_child::Mem;
use mem_core::platform::interrupt;
use mem_core::py::{self, PyError};
use mem_core::synthesize::sections::{changed_outside, section_handle, split_parts};

/// What the guard found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Guarded {
    /// The parts changed outside the allowed ones.
    pub violations: Vec<String>,
    /// The violations put back.
    pub reverted: Vec<String>,
    /// A violation that `mem synthesis edit` cannot put back because the heading is repeated: the topic stops.
    pub repeated: Option<String>,
}

/// The handles that two or more `## ` headings of `text` give: `mem` refuses to edit such a part.
fn repeated_handles(text: &str) -> Vec<String> {
    let text = py::universal_newlines(text);
    let mut seen: Vec<String> = Vec::new();
    let mut repeated: Vec<String> = Vec::new();
    for heading in text.split('\n').filter_map(|line| line.strip_prefix("## ")) {
        let handle = section_handle(heading);
        if seen.contains(&handle) {
            repeated.push(handle);
        } else {
            seen.push(handle);
        }
    }
    repeated
}

/// `_put_back`: the part's old text through `mem synthesis edit --shrink`.
///
/// An interrupt cannot cut it: the caller asked the flag before the first put-back, and a put-back that has begun is
/// completed with the ones after it, so no part is left with its neighbours still changed.
fn put_back(mem: &Mem, topic: &str, handle: &str, old_part: &str) -> Step<bool> {
    let text = old_part
        .split_once('\n')
        .map_or("", |(_, rest)| rest.trim_matches('\n'));
    let target = format!("s:{topic}#{handle}");
    let args = [
        "synthesis",
        "edit",
        &target,
        "--body-file",
        "-",
        "--shrink",
        "--drop-references",
    ];
    let done = mem.call_finishing(&args, Some(&format!("{text}\n")))?;
    Ok(done.code == 0)
}

/// `guard_parts`: the parts changed outside `allowed` and those put back to their text in `before`. A part the fixer
/// removed or added cannot be put back by `edit`: it stays in the violations only. A violation on a repeated heading
/// cannot be put back either, and is the reason to stop the topic.
pub(super) fn guard(
    mem: &Mem,
    topic: &str,
    (before, after): (&str, &str),
    allowed: &[String],
) -> Step<Guarded> {
    let violations = changed_outside(before, after, allowed);
    let (old, new) = (split_parts(before), split_parts(after));
    let twice: Vec<String> = [repeated_handles(before), repeated_handles(after)].concat();
    let mut found = Guarded::default();
    let mut begun = false;
    for handle in &violations {
        let texts = |parts: &[(String, String)]| {
            parts
                .iter()
                .find(|(name, _)| name == handle)
                .map(|(_, text)| text.clone())
        };
        if twice.contains(handle) {
            found.repeated.get_or_insert_with(|| handle.clone());
        } else if let (Some(was), Some(_)) = (texts(&old), texts(&new)) {
            if !begun {
                interrupt::check()
                    .map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))?;
                begun = true;
            }
            if put_back(mem, topic, handle, &was)? {
                found.reverted.push(handle.clone());
            }
        }
    }
    found.violations = violations;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::repeated_handles;

    #[test]
    fn a_heading_twice_is_repeated() {
        let text = "---\n---\n## Summary\n\nx\n\n## Alpha\n\n## Beta\n\n## alpha!\n";
        assert_eq!(repeated_handles(text), ["alpha"]);
        assert_eq!(repeated_handles("## A\n\n## B\n"), Vec::<String>::new());
    }
}
