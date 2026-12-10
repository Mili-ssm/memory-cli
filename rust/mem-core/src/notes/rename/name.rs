//! The name a note may be renamed to (`commands/edit.py` `_rename_check_name`, `_rename_keep_literature_prefix`).

use super::super::check::{
    authors_ok, is_knowledge_name, knowledge_name_problem, literature_name, name_fix, slug,
    starts_with_author,
};
use super::Unjudged;
use crate::yaml::Value;

/// `NAME_PATTERNS` and `_knowledge_name_problem`: why `stem` is no name for a note of `kind`, if it is not.
pub(super) fn naming_problem(kind: &str, stem: &str) -> Option<String> {
    let name = format!("{stem}.md");
    let fits = if kind == "literature" {
        literature_name(&name)
    } else {
        is_knowledge_name(&name)
    };
    if !fits {
        return Some(format!("invalid name '{name}': {}", name_fix(kind)));
    }
    if kind == "knowledge" {
        return knowledge_name_problem(stem);
    }
    None
}

/// A stem Windows reads as a device (`con.md` is `CON`): what Python does there is left to Python.
pub(super) fn windows_device(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|device| {
            lower
                .strip_prefix(device)
                .is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
        })
}

/// The first `n` items of `items`, or all of them.
fn head<'a>(items: &'a [&'a str], n: usize) -> &'a [&'a str] {
    &items[..n.min(items.len())]
}

/// `_rename_keep_literature_prefix`: why `stem` drops the `<year>-<author>-` prefix of the literature note named
/// `old` (its frontmatter has the `authors`) or repeats it after it, if it does.
///
/// # Errors
/// [`Unjudged`] for a prefix this port cannot work out as Python does: an author that is not ASCII, a name with no
/// prefix to keep.
pub(super) fn prefix_problem(
    old: &str,
    stem: &str,
    authors: Option<&Value>,
) -> Result<Option<String>, Unjudged> {
    let unjudged = Unjudged("a literature name Python judges in its own way");
    let parts: Vec<&str> = old.split('-').collect();
    let (year, tokens) = (parts[0], &parts[1..]);
    let author = match authors {
        Some(list @ Value::List(items)) if authors_ok(list) => match items.first() {
            Some(Value::Str(first)) => slug(first).ok_or(unjudged)?,
            _ => return Err(unjudged),
        },
        _ => (*tokens.first().ok_or(unjudged)?).to_owned(),
    };
    // as rule_consistency: the author may span tokens
    let n = (1..tokens.len())
        .find(|k| tokens[..*k].concat() == author)
        .unwrap_or(1);
    let new: Vec<&str> = stem.split('-').collect();
    let (new_year, new_tokens) = (new[0], &new[1..]);
    if new_year != year || head(tokens, n) != head(new_tokens, n) {
        let kept = [&[year], head(tokens, n)].concat().join("-");
        return Ok(Some(format!("the name must keep the prefix {kept}-")));
    }
    let rest = new_tokens.get(n..).unwrap_or_default();
    if rest
        .first()
        .is_some_and(|first| starts_with_author(rest, &author) || *first == year)
    {
        return Ok(Some(
            "the name repeats the author or the year after the prefix".to_owned(),
        ));
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
