//! The pure part of `mem new` (`commands/edit.py` `new_note` and its helpers, `notes/fields.py` schemas): from the
//! arguments, the known topics, the template body and the day to the note's path and text.
//!
//! The plan answers only what Python accepts. Every refusal of Python (a blank text, an unknown topic, a name that
//! breaks the rules, an author that is not ASCII, a name that reads as an instruction) and every input this port
//! cannot vouch for is `Err` with the reason, and the command hands the call over before it writes.

use super::super::topics::Topics;
use crate::frontmatter;
use crate::yaml::{Layout, Value, dump};

/// Imperatives that make a knowledge file name read as an instruction (`notes/fields.py` `_IMPERATIVES`).
const IMPERATIVES: [&str; 33] = [
    "add", "always", "apply", "ask", "avoid", "choose", "compare", "consider", "curate", "define",
    "do", "dont", "ensure", "fix", "give", "include", "isolate", "keep", "make", "never", "prefer",
    "put", "remove", "replace", "require", "show", "tell", "treat", "try", "use", "validate",
    "verify", "wrap",
];
const MAX_KNOWLEDGE_NAME: usize = 80;

/// Why no note is planned: Python refuses the call (the message says what to change), or this port cannot vouch for
/// what Python would do and the command hands the call over.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    Refuses(String),
    Unjudged(&'static str),
}

impl From<&'static str> for Refused {
    fn from(reason: &'static str) -> Self {
        Self::Unjudged(reason)
    }
}

fn refuses(message: impl Into<String>) -> Refused {
    Refused::Refuses(message.into())
}

/// What the command writes: the note's path below the store and its whole text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub rel: String,
    pub text: String,
}

/// The values of the options by name; `None` when the call did not give it.
pub(super) struct Args<'a>(pub &'a [(&'a str, &'a str)]);

impl<'a> Args<'a> {
    fn get(&self, name: &str) -> Result<&'a str, Refused> {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
            .ok_or(Refused::Unjudged("an option the call did not give"))
    }

    pub(super) fn find(&self, name: &str) -> Option<&'a str> {
        self.get(name).ok()
    }
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

/// A text that is not blank: Python's `strip()` and Rust's `trim()` agree once control characters are out.
fn non_blank<'a>(name: &str, value: &'a str) -> Result<&'a str, Refused> {
    if value.trim().is_empty() {
        return Err(refuses(format!("invalid value for '{name}': it is blank")));
    }
    Ok(value)
}

/// `[a-z0-9]+`
fn is_word(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// `NAME_PATTERNS["knowledge"]` without the extension: `[a-z][a-z0-9]*(-[a-z0-9]+)*`.
fn is_knowledge_stem(stem: &str) -> bool {
    stem.bytes().next().is_some_and(|b| b.is_ascii_lowercase()) && stem.split('-').all(is_word)
}

/// `NAME_PATTERNS["literature"]` without the extension: `[0-9]{4}-[a-z0-9]+-[a-z0-9]+(-[a-z0-9]+)*`.
fn is_literature_stem(stem: &str) -> bool {
    let tokens: Vec<&str> = stem.split('-').collect();
    tokens.len() >= 3
        && tokens[0].len() == 4
        && tokens[0].bytes().all(|b| b.is_ascii_digit())
        && tokens[1..].iter().copied().all(is_word)
}

/// `NAME_PATTERNS["research"]`: `[0-9]{4}-(0[1-9]|1[0-2])-[a-z0-9]+(-[a-z0-9]+)*`.
fn is_research_name(name: &str) -> bool {
    let tokens: Vec<&str> = name.split('-').collect();
    tokens.len() >= 3
        && tokens[0].len() == 4
        && tokens[0].bytes().all(|b| b.is_ascii_digit())
        && matches!(
            tokens[1],
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        )
        && tokens[2..].iter().copied().all(is_word)
}

/// `instruction_word`: the imperative at the start of a stem or right after a `so` or `then` token.
fn instruction_word(stem: &str) -> Option<&'static str> {
    let tokens: Vec<&str> = stem.split('-').collect();
    let after = tokens
        .iter()
        .enumerate()
        .take(tokens.len() - 1)
        .filter(|(_, token)| matches!(**token, "so" | "then"))
        .map(|(at, _)| at + 1);
    std::iter::once(0)
        .chain(after)
        .find_map(|at| IMPERATIVES.iter().copied().find(|word| *word == tokens[at]))
}

/// `note_files.slugify` of an ASCII text: its lowercase letters and digits.
fn slugify(text: &str) -> String {
    text.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

/// `_starts_with_author`: the slug's first tokens spell the author again.
fn repeats_author(slug: &str, first: &str) -> bool {
    let tokens: Vec<&str> = slug.split('-').collect();
    (1..=tokens.len()).any(|k| tokens[..k].concat() == first)
}

/// The topics a call lists (`--topics A,B`): trimmed, none blank.
pub(super) fn listed_topics(option: &str) -> Vec<&str> {
    option
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect()
}

/// The topics of the option (`--topics A,B`), each with its ancestors after the listed ones, and the domain
/// (the root topic of the first).
fn topics_and_domain<'a>(
    option: &'a str,
    known: &'a Topics,
) -> Result<(&'a str, Vec<&'a str>), Refused> {
    let listed = listed_topics(option);
    let first = *listed.first().ok_or("no topic")?;
    if let Some(unknown) = listed.iter().find(|topic| !known.contains(topic)) {
        return Err(refuses(format!(
            "unknown topic '{unknown}': use an id from topics.yaml or add it there"
        )));
    }
    let domain = known.root_of(first);
    if !known.domains().any(|d| d == domain) {
        return Err(refuses(format!(
            "topic '{first}' has no root topic (its parent chain ends at '{domain}'): fix its parent in topics.yaml"
        )));
    }
    let mut all = listed.clone();
    for topic in &listed {
        for ancestor in known.ancestors(topic) {
            if !all.contains(&ancestor) {
                all.push(ancestor);
            }
        }
    }
    Ok((domain, all))
}

fn list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|item| text(item)).collect())
}

fn pairs(fields: Vec<(&str, Value)>) -> Value {
    Value::Map(
        fields
            .into_iter()
            .map(|(key, value)| (text(key), value))
            .collect(),
    )
}

/// The year option: four ASCII digits that start with no zero, so Python's `int` and its name rule agree.
fn year(value: &str) -> Result<&str, Refused> {
    let digits = value.len() == 4 && value.bytes().all(|b| b.is_ascii_digit());
    if digits && !value.starts_with('0') {
        Ok(value)
    } else {
        Err("a year this port does not read like Python".into())
    }
}

struct Target {
    rel: String,
    meta: Value,
}

fn literature(args: &Args, today: &str, domain: &str, topics: &[&str]) -> Result<Target, Refused> {
    let (title, author, url) = (
        non_blank("title", args.get("title")?)?,
        args.get("author")?,
        args.get("url")?,
    );
    let (year, slug) = (year(args.get("year")?)?, args.get("slug")?);
    let names: Vec<&str> = author
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    let first = names.first().ok_or("no author")?;
    if !first.is_ascii() {
        return Err("an author that needs Unicode folding".into());
    }
    let first = slugify(first);
    if first.is_empty() || repeats_author(slug, &first) || slug.split('-').next() == Some(year) {
        return Err("a slug that repeats the author or the year".into());
    }
    let name = format!("{year}-{first}-{slug}");
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(refuses(format!(
            "invalid value for 'url': '{url}' must start with http:// or https://"
        )));
    }
    if !is_literature_stem(&name) {
        return Err(refuses(format!(
            "invalid name '{name}.md': rename to year-firstauthor-slug.md"
        )));
    }
    let meta = pairs(vec![
        ("title", text(title)),
        ("authors", list(&names)),
        ("year", Value::Int(year.to_owned())),
        ("kind", text(args.get("kind")?)),
        ("level", text(args.get("level")?)),
        ("url", text(url)),
        ("topics", list(topics)),
        ("added", text(today)),
    ]);
    Ok(Target {
        rel: format!("literature/{domain}/{name}.md"),
        meta,
    })
}

fn knowledge(args: &Args, today: &str, domain: &str, topics: &[&str]) -> Result<Target, Refused> {
    let (claim, slug) = (non_blank("claim", args.get("claim")?)?, args.get("slug")?);
    if let Some(word) = instruction_word(slug) {
        return Err(refuses(format!(
            "knowledge name reads as an instruction (\"{word}-...\"): name the claim as a statement, not an order"
        )));
    }
    // `len(stem)` counts characters, not bytes
    let length = slug.chars().count();
    if length > MAX_KNOWLEDGE_NAME {
        return Err(refuses(format!(
            "knowledge name too long ({length} characters): shorten the filename to at most {MAX_KNOWLEDGE_NAME} characters (keep the full sentence in `claim`)"
        )));
    }
    if !is_knowledge_stem(slug) {
        return Err(refuses(format!(
            "invalid name '{slug}.md': rename to lowercase-words-with-hyphens.md, starting with a letter"
        )));
    }
    let mut fields = vec![
        ("claim", text(claim)),
        ("topics", list(topics)),
        ("confidence", text(args.get("confidence")?)),
        ("level", text(args.get("level")?)),
        ("origin", text(args.get("origin")?)),
        ("updated", text(today)),
    ];
    // `--part-of`: the call adds the link and its stamp as two more options (the schema keeps them last)
    if let Some(part_of) = args.find("part_of") {
        fields.push(("part_of", text(part_of)));
        fields.push(("part_of_hash", text(args.get("part_of_hash")?)));
    }
    let meta = pairs(fields);
    Ok(Target {
        rel: format!("knowledge/{domain}/{slug}.md"),
        meta,
    })
}

fn research(args: &Args, today: &str, topics: &[&str]) -> Result<Target, Refused> {
    let (title, question) = (
        non_blank("title", args.get("title")?)?,
        non_blank("question", args.get("question")?)?,
    );
    let month = today.get(..7).ok_or("a day that is not a date")?;
    let name = format!("{month}-{}", args.get("slug")?);
    if !is_research_name(&name) {
        return Err(refuses(format!(
            "invalid name '{name}': rename the folder to YYYY-MM-slug"
        )));
    }
    let meta = pairs(vec![
        ("title", text(title)),
        ("question", text(question)),
        ("status", text("idea")),
        ("started", text(month)),
        ("topics", list(topics)),
    ]);
    Ok(Target {
        rel: format!("research/{name}/README.md"),
        meta,
    })
}

/// The plan of a note of `kind` (`literature`, `knowledge` or `research`).
pub(super) fn plan(
    kind: &str,
    args: &Args,
    known: &Topics,
    template_body: &str,
    today: &str,
) -> Result<Plan, Refused> {
    if args
        .0
        .iter()
        .any(|(_, value)| value.chars().any(char::is_control))
    {
        return Err("a control character in a text".into());
    }
    let (domain, topics) = topics_and_domain(args.get("topics")?, known)?;
    let target = match kind {
        "literature" => literature(args, today, domain, &topics)?,
        "knowledge" => knowledge(args, today, domain, &topics)?,
        "research" => research(args, today, &topics)?,
        _ => return Err("a note type this port does not know".into()),
    };
    let head = dump(&target.meta, Layout::LeafFlow).map_err(|_| "a value the emitter refuses")?;
    Ok(Plan {
        rel: target.rel,
        text: frontmatter::join(&head, template_body, None),
    })
}

#[cfg(test)]
mod tests;
