//! What `find` and `search` share: the note filters and output options, and how argparse's `int()` and `--detail`
//! read. As `memory_cli/commands/read.py`, which holds both commands' options.

use clap::{Arg, ArgAction, Command, builder::PossibleValuesParser};
use mem_core::notes::Detail;

fn choice(name: &'static str, label: &'static str, values: &'static [&'static str]) -> Arg {
    Arg::new(name)
        .long(name)
        .value_name(label)
        .value_parser(PossibleValuesParser::new(values))
}

/// The note filters and the output options `find` and `search` share, in the order argparse lists them.
pub(crate) fn filter_arguments(command: Command) -> Command {
    command
        .arg(choice("type", "TYPE", &["literature", "knowledge", "research"]))
        .arg(Arg::new("topic").long("topic").value_name("TOPIC"))
        .arg(choice("kind", "KIND",
            &["paper", "book", "article", "web", "talk", "repo", "dataset"],
        ))
        .arg(choice("status", "STATUS",
            &["idea", "active", "paused", "done", "abandoned"],
        ))
        .arg(choice("confidence", "CONFIDENCE", &["high", "medium", "low"]))
        .arg(choice("level", "LEVEL",
            &[
                "basic",
                "beginner",
                "intermediate",
                "advanced",
                "expert",
                "niche",
            ],
        ))
        .arg(
            Arg::new("superseded")
                .long("superseded")
                .action(ArgAction::SetTrue)
                .help("also list notes that a unified note replaced"),
        )
        .arg(
            Arg::new("handles")
                .long("handles")
                .action(ArgAction::SetTrue)
                .help("print a short handle in place of each path (accepted wherever a note is named)"),
        )
        .arg(
            choice("detail", "DETAIL",
                &["paths", "titles", "facts", "snippet", "summary"],
            )
            .default_value("titles")
            .help("per result: path only, title, key facts, a matching line, or the lead section"),
        )
}

/// A count as argparse's `int()` takes it, in the plain form only (ASCII digits); `None` for anything else, which
/// Python judges (a sign, spaces, underscores, other scripts' digits, a number past the machine's range).
pub(crate) fn count(text: Option<&String>, default: usize) -> Option<usize> {
    match text {
        None => Some(default),
        Some(t) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => t.parse().ok(),
        Some(_) => None,
    }
}

pub(crate) fn detail(name: &str) -> Detail {
    match name {
        "paths" => Detail::Paths,
        "facts" => Detail::Facts,
        "snippet" => Detail::Snippet,
        "summary" => Detail::Summary,
        _ => Detail::Titles,
    }
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn a_count_is_plain_digits_and_anything_else_is_pythons_to_judge() {
        let text = |s: &str| Some(s.to_owned());
        assert_eq!(count(None, 50), Some(50));
        assert_eq!(count(text("007").as_ref(), 50), Some(7));
        for odd in [
            "",
            "-1",
            "+4",
            "1_0",
            " 4",
            "\u{663}",
            "99999999999999999999999",
        ] {
            assert_eq!(count(text(odd).as_ref(), 50), None, "{odd:?}");
        }
    }
}
