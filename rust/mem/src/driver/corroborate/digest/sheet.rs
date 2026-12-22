//! The review sheet (`_digest_sheet`): a Markdown row per heading asked and per line judged or refused, with
//! Python's columns.

use mem_core::memories::Memory;
use mem_core::memories::rules::{
    Digest, DigestPair, Heading, Proposal, Proposals, Verdicts, Work, heading_problem,
    line_problem, pairs,
};
use mem_core::py::squash;

const HEADER: &str = "| topic | heading | id | claim | short form | line | outcome | checker's reason |\n|---|---|---|---|---|---|---|---|\n";

/// What the rows are made of.
pub(super) struct Sheet<'a> {
    pub proposed: &'a Proposals,
    pub verdicts: &'a Verdicts,
    /// The digest as ruled.
    pub digest: &'a Digest,
    pub apply: bool,
}

/// What the rows of one topic share.
struct TopicView<'a, 'w> {
    work: &'a Work<'w>,
    proposed: Option<&'a Proposal>,
    paired: Vec<DigestPair<'w>>,
    head: Option<&'a str>,
}

/// One value as a table cell: one line, no bare `|`.
fn cell(text: &str) -> String {
    squash(text).replace('|', "\\|")
}

fn row(cells: [&str; 8]) -> String {
    format!("| {} |\n", cells.map(cell).join(" | "))
}

impl Sheet<'_> {
    pub(super) fn text(&self, works: &[Work<'_>]) -> String {
        let mut out = HEADER.to_owned();
        for w in works {
            out.push_str(&self.topic(w));
        }
        out
    }

    fn topic(&self, work: &Work<'_>) -> String {
        let proposed = self.proposed.get(&work.topic);
        let head = match &work.heading {
            Heading::Write => proposed.and_then(|p| p.heading.as_deref()),
            Heading::Keep(kept) => Some(kept.as_str()),
        };
        let view = TopicView {
            work,
            proposed,
            paired: pairs(std::slice::from_ref(work), self.proposed),
            head,
        };
        let mut out = String::new();
        if let (Heading::Write, Some(head)) = (&work.heading, head) {
            let (outcome, why) = self.heading_outcome(&view, head);
            out.push_str(&row([&work.topic, head, "", "", "", "", outcome, &why]));
        }
        for &m in &work.lessons {
            out.push_str(&self.lesson(&view, m).unwrap_or_default());
        }
        out
    }

    fn heading_outcome(&self, view: &TopicView<'_, '_>, head: &str) -> (&'static str, String) {
        if let Some(problem) = heading_problem(head) {
            return ("refused_code", problem);
        }
        let outcome = if self.digest.stored_heading(&view.work.topic) == Some(head) {
            if self.apply {
                "written"
            } else {
                "would be written"
            }
        } else if view
            .paired
            .iter()
            .any(|p| self.verdicts.contains_key(&p.id))
        {
            "refused_check"
        } else {
            "unjudged"
        };
        (outcome, String::new())
    }

    /// The row of a lesson that was judged, or whose new line the code refused or could not have judged.
    fn lesson(&self, view: &TopicView<'_, '_>, m: &Memory) -> Option<String> {
        let topic = view.work.topic.as_str();
        let asked = view.work.write.iter().any(|w| w.handle == m.handle);
        let short = m.short.as_deref().unwrap_or_default();
        if let Some(pair) = view.paired.iter().find(|p| p.lesson.handle == m.handle) {
            let stored = self.digest.stored_line(topic, &m.handle);
            let outcome = if stored == Some(pair.line.as_str()) {
                match (asked, self.apply) {
                    (false, _) => "kept",
                    (true, true) => "written",
                    (true, false) => "would be written",
                }
            } else if self.verdicts.contains_key(&pair.id) {
                "refused_check"
            } else {
                "unjudged"
            };
            let reason = self
                .verdicts
                .get(&pair.id)
                .and_then(|v| v.reason.as_deref());
            return Some(row([
                topic,
                &pair.heading,
                &pair.id,
                &m.claim,
                short,
                &pair.line,
                outcome,
                reason.unwrap_or_default(),
            ]));
        }
        let text = view.proposed?.lines.get(&m.handle).filter(|_| asked)?;
        let head_passes = view.head.is_some_and(|h| heading_problem(h).is_none());
        let problem = head_passes.then(|| line_problem(text, m)).flatten();
        let (outcome, why) = match problem {
            Some(problem) => ("refused_code", problem),
            None => ("unjudged", "its heading was refused".to_owned()),
        };
        Some(row([
            topic,
            view.head.unwrap_or_default(),
            &format!("g:{}", m.handle),
            &m.claim,
            short,
            text,
            outcome,
            &why,
        ]))
    }
}
