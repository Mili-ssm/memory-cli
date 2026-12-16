//! The generated tables (`data/*.tsv`, written by `scripts/gen_html_text_data.py` from Python 3.12): HTML entities and
//! codec names. Parsed once, on first use.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const ENTITIES: &str = include_str!("data/entities.tsv");
const CODECS: &str = include_str!("data/codecs.tsv");

/// `html.entities.html5` and the numeric-reference rules of `html.unescape`.
pub(super) struct Entities {
    /// `amp;` and `amp` style names (the table keeps both spellings) to their text.
    pub(super) named: HashMap<&'static str, String>,
    /// `html._invalid_charrefs`: a number with a replacement text.
    pub(super) replaced: HashMap<u32, String>,
    /// `html._invalid_codepoints`: a number that is dropped.
    pub(super) dropped: HashSet<u32>,
}

/// `codecs.lookup` over the names a `<meta>` can give, and the code pages Rust decodes from a table.
pub(super) struct Codecs {
    aliases: HashMap<&'static str, &'static str>,
    modules: HashMap<&'static str, &'static str>,
    tables: HashMap<&'static str, Vec<u16>>,
}

fn text_of(hex: &str) -> String {
    hex.split(' ')
        .filter_map(|code| u32::from_str_radix(code, 16).ok().and_then(char::from_u32))
        .collect()
}

fn rows(table: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    table
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| line.split('\t').collect())
}

pub(super) fn entities() -> &'static Entities {
    static TABLE: OnceLock<Entities> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Entities {
            named: HashMap::new(),
            replaced: HashMap::new(),
            dropped: HashSet::new(),
        };
        for row in rows(ENTITIES) {
            let number = row.get(1).and_then(|n| u32::from_str_radix(n, 16).ok());
            match (row[0], number) {
                ("N", _) => {
                    table.named.insert(row[1], text_of(row[2]));
                }
                ("C", Some(number)) => {
                    table.replaced.insert(number, text_of(row[2]));
                }
                ("D", Some(number)) => {
                    table.dropped.insert(number);
                }
                _ => {}
            }
        }
        table
    })
}

pub(super) fn codecs() -> &'static Codecs {
    static TABLE: OnceLock<Codecs> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Codecs {
            aliases: HashMap::new(),
            modules: HashMap::new(),
            tables: HashMap::new(),
        };
        for row in rows(CODECS) {
            match row[0] {
                "A" => {
                    table.aliases.insert(row[1], row[2]);
                }
                "M" => {
                    table.modules.insert(row[1], row[2]);
                }
                "S" => {
                    let high = row[2]
                        .split(' ')
                        .filter_map(|code| u16::from_str_radix(code, 16).ok())
                        .collect();
                    table.tables.insert(row[1], high);
                }
                _ => {}
            }
        }
        table
    })
}

impl Codecs {
    /// `encodings.search_function` for a normalized name: an alias (also with `.` read as `_`), else a module name
    /// that has no `.`. The codec's name as `codecs.lookup(..).name` gives it; `None` is Python's `LookupError`.
    pub(super) fn lookup(&self, normalized: &str) -> Option<&'static str> {
        let alias = self
            .aliases
            .get(normalized)
            .or_else(|| self.aliases.get(normalized.replace('.', "_").as_str()));
        alias
            .or_else(|| {
                if normalized.contains('.') {
                    None
                } else {
                    self.modules.get(normalized)
                }
            })
            .copied()
    }

    /// The values of bytes 0x80 to 0xFF of an ASCII-compatible single-byte code page (`0xFFFE` where undefined).
    pub(super) fn high_half(&self, codec: &str) -> Option<&[u16]> {
        self.tables.get(codec).map(Vec::as_slice)
    }
}
