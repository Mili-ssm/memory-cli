//! The final ruling (`decide`): what of the writer's answer is written, after the form rules and the checker.

use super::answer::{DigestPair, topic_pairs};
use super::{
    Digest, DigestState, Heading, Proposal, Proposals, StoredLine, Topic, Unhashable, Verdicts,
    Work, heading_key, heading_print, heading_problem, line_key, line_print, line_problem,
};
use crate::memories::Memory;
use std::collections::{HashMap, HashSet};

/// What a ruling did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub headings_written: usize,
    pub lines_written: usize,
    pub refused_code: usize,
    pub refused_check: usize,
    pub missing: usize,
    pub unjudged: usize,
}

/// The new digest, the new state and the counts.
#[derive(Debug, Clone, PartialEq)]
pub struct Ruled {
    pub digest: Digest,
    pub state: DigestState,
    pub counts: Counts,
}

#[derive(Clone, Copy)]
enum Refusal {
    Code,
    Check,
    Missing,
}

/// What the ruling keeps while it rules on the works.
struct Ruling<'a> {
    verdicts: &'a Verdicts,
    ruled: Ruled,
}

impl Ruling<'_> {
    fn refuse(&mut self, key: String, why: Refusal) {
        self.ruled.state.count_try(key);
        let counts = &mut self.ruled.counts;
        match why {
            Refusal::Code => counts.refused_code += 1,
            Refusal::Check => counts.refused_check += 1,
            Refusal::Missing => counts.missing += 1,
        }
    }

    fn fits(&self, id: &str) -> bool {
        self.verdicts.get(id).is_some_and(|v| v.fits)
    }

    fn fits_and_faithful(&self, id: &str) -> bool {
        self.verdicts.get(id).is_some_and(|v| v.fits && v.faithful)
    }

    /// The ids of the pairs the checker answered; counts the others as unjudged (an answer that leaves a lesson out
    /// is no judgment of it).
    fn judged<'p>(&mut self, pairs: &'p [DigestPair<'_>]) -> HashSet<&'p str> {
        let got: HashSet<&str> = pairs.iter().map(|p| p.id.as_str()).collect();
        let judged: HashSet<&str> = got
            .iter()
            .copied()
            .filter(|id| self.verdicts.contains_key(*id))
            .collect();
        self.ruled.counts.unjudged += got.len() - judged.len();
        judged
    }

    /// The entry for a heading that was written and passed, or `None` (refused, or not judged yet).
    fn new_heading(
        &mut self,
        w: &Work<'_>,
        proposed: Option<&Proposal>,
        paired: bool,
        judged: &HashSet<&str>,
    ) -> Result<Option<Topic>, Unhashable> {
        let key = heading_key(&w.topic, &w.lessons)?;
        let Some(text) = proposed.and_then(|p| p.heading.as_deref()) else {
            self.refuse(key, Refusal::Missing);
            return Ok(None);
        };
        if heading_problem(text).is_some() || !paired {
            self.refuse(key, Refusal::Code);
        } else if judged.is_empty() {
        } else if !judged.iter().all(|id| self.fits(id)) {
            self.refuse(key, Refusal::Check);
        } else {
            self.ruled.counts.headings_written += 1;
            return Ok(Some(Topic {
                heading: text.to_owned(),
                of: heading_print(&w.lessons)?,
                lines: HashMap::new(),
            }));
        }
        Ok(None)
    }

    /// Carries over the stored lines of a rewritten heading whose lesson the checker still finds faithful.
    fn keep_lines(&self, w: &Work<'_>, entry: &mut Topic) -> Result<(), Unhashable> {
        if w.heading != Heading::Write {
            return Ok(());
        }
        for &m in &w.lessons {
            let Some(text) = w.keep.get(&m.handle) else {
                continue;
            };
            if self.fits_and_faithful(&format!("g:{}", m.handle)) {
                store(entry, m, text)?;
            }
        }
        Ok(())
    }

    /// Rules on each line asked for: writes it into `entry`, or refuses it and counts a try.
    fn write_lines(
        &mut self,
        w: &Work<'_>,
        entry: &mut Topic,
        proposed: Option<&Proposal>,
        judged: &HashSet<&str>,
    ) -> Result<(), Unhashable> {
        for &m in &w.write {
            let id = format!("g:{}", m.handle);
            let refusal = match proposed.and_then(|p| p.lines.get(&m.handle)) {
                None => Refusal::Missing,
                Some(text) if line_problem(text, m).is_some() => Refusal::Code,
                Some(_) if !judged.contains(id.as_str()) => continue,
                Some(_) if !self.fits_and_faithful(&id) => Refusal::Check,
                Some(text) => {
                    store(entry, m, text)?;
                    self.ruled.counts.lines_written += 1;
                    continue;
                }
            };
            self.refuse(line_key(m, &w.lessons)?, refusal);
        }
        Ok(())
    }

    fn topic(&mut self, w: &Work<'_>, proposed: Option<&Proposal>) -> Result<(), Unhashable> {
        let pairs = topic_pairs(w, proposed);
        let judged = self.judged(&pairs);
        let entry = match w.heading {
            Heading::Write => self.new_heading(w, proposed, !pairs.is_empty(), &judged)?,
            // `work` keeps a heading only when the digest holds it
            Heading::Keep(_) => self.ruled.digest.topics.remove(&w.topic),
        };
        let Some(mut entry) = entry else {
            return Ok(());
        };
        self.keep_lines(w, &mut entry)?;
        self.write_lines(w, &mut entry, proposed, &judged)?;
        self.ruled.digest.topics.insert(w.topic.clone(), entry);
        Ok(())
    }
}

fn store(entry: &mut Topic, m: &Memory, text: &str) -> Result<(), Unhashable> {
    let line = StoredLine {
        text: text.to_owned(),
        of: line_print(m)?,
        under: entry.of.clone(),
    };
    entry.lines.insert(m.handle.clone(), line);
    Ok(())
}

/// `decide`: rules on the answers for `works`, over the digest and state they were computed from.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn decide(
    works: &[Work<'_>],
    proposed: &Proposals,
    verdicts: &Verdicts,
    digest: &Digest,
    state: &DigestState,
) -> Result<Ruled, Unhashable> {
    let mut ruling = Ruling {
        verdicts,
        ruled: Ruled {
            digest: digest.clone(),
            state: state.clone(),
            counts: Counts::default(),
        },
    };
    for w in works {
        ruling.topic(w, proposed.get(&w.topic))?;
    }
    Ok(ruling.ruled)
}
