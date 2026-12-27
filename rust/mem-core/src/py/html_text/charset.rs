//! The page's text encoding as `html_to_text` chooses it: a `<meta>` charset in the first 4,096 bytes through Python's
//! codec names (`bytes.decode(name)`), else UTF-8, and latin-1 when decoding fails or the name is not a Python codec.
//!
//! Python's codecs, not the WHATWG ones: `iso-8859-1` decodes 0x80 to 0x9F as U+0080 to U+009F, and a byte a code page
//! leaves undefined (0x81 in `cp1252`) is a decoding error that falls back to latin-1.

use super::data::codecs;
use encoding_rs::Encoding;
use std::borrow::Cow;
use std::fmt;

/// How far into the page Python looks for the charset.
const SNIFF_BYTES: usize = 4096;

/// A charset Python decodes but this port does not: EBCDIC code pages, `utf-7`, `hz`, `johab`, `iso2022_kr`, `idna`,
/// `punycode` and the escape codecs. The caller decides what to do with such a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedCharset {
    /// The codec's name as `codecs.lookup(..).name` gives it.
    pub codec: String,
}

impl fmt::Display for UnsupportedCharset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the page charset {} is not supported", self.codec)
    }
}

impl std::error::Error for UnsupportedCharset {}

/// The text of `data` in the page's charset.
pub(super) fn decode_page(data: &[u8]) -> Result<String, UnsupportedCharset> {
    let decoded = match sniff(&data[..data.len().min(SNIFF_BYTES)]) {
        Some(name) => decode_named(data, &name),
        None => Ok(decode_utf8(data)),
    };
    Ok(decoded?.unwrap_or_else(|| latin1(data)))
}

/// `raw.decode(name, errors="replace")` with the `LookupError` fallback to UTF-8 that `research/web.py` `_decode`
/// applies: a byte that is no character becomes U+FFFD. The charset comes from a `Content-Type` header the server
/// chose, so an unknown name reads as UTF-8 and the codecs this port does not decode are named, never guessed.
///
/// # Errors
/// [`UnsupportedCharset`] for a codec Python decodes and this port does not (the UTF-16 and UTF-32 families, EBCDIC,
/// `utf-7`, ...): the caller must not read the page as if it were checked.
pub fn decode_replacing(raw: &[u8], name: &str) -> Result<String, UnsupportedCharset> {
    let Some(codec) = codecs().lookup(&normalize(name)) else {
        return Ok(String::from_utf8_lossy(raw).into_owned());
    };
    Ok(match codec {
        "utf-8" => String::from_utf8_lossy(raw).into_owned(),
        "utf-8-sig" => {
            String::from_utf8_lossy(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw)).into_owned()
        }
        "ascii" => raw
            .iter()
            .map(|&b| {
                if b.is_ascii() {
                    char::from(b)
                } else {
                    char::REPLACEMENT_CHARACTER
                }
            })
            .collect(),
        "iso8859-1" | "charmap" => latin1(raw),
        _ => match codecs().high_half(codec) {
            Some(high) => raw
                .iter()
                .map(|&b| {
                    if b < 0x80 {
                        char::from(b)
                    } else {
                        high.get(usize::from(b) - 0x80)
                            .and_then(|&unit| (unit != 0xFFFE).then_some(unit))
                            .and_then(|unit| char::from_u32(u32::from(unit)))
                            .unwrap_or(char::REPLACEMENT_CHARACTER)
                    }
                })
                .collect(),
            None => multi_byte(codec)?
                .decode_without_bom_handling(raw)
                .0
                .into_owned(),
        },
    })
}

/// The decoder of a multi-byte East Asian codec of Python, as browsers read that charset: a superset of Python's
/// table, so every page Python decodes is decoded.
fn multi_byte(codec: &str) -> Result<&'static Encoding, UnsupportedCharset> {
    Ok(match codec {
        "shift_jis" | "shift_jis_2004" | "shift_jisx0213" | "cp932" => encoding_rs::SHIFT_JIS,
        "euc_jp" | "euc_jis_2004" | "euc_jisx0213" => encoding_rs::EUC_JP,
        _ if codec.starts_with("iso2022_jp") => encoding_rs::ISO_2022_JP,
        "euc_kr" | "cp949" => encoding_rs::EUC_KR,
        "gb2312" | "gbk" => encoding_rs::GBK,
        "gb18030" => encoding_rs::GB18030,
        "big5" | "big5hkscs" | "cp950" => encoding_rs::BIG5,
        _ => {
            return Err(UnsupportedCharset {
                codec: codec.to_owned(),
            });
        }
    })
}

/// `charset\s*=\s*["']?([\w.:-]+)` (ignoring case) over the bytes: the first name.
fn sniff(head: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"charset";
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-');
    (0..head.len()).find_map(|start| {
        let key = head.get(start..start + KEY.len())?;
        if !key.eq_ignore_ascii_case(KEY) {
            return None;
        }
        let mut at = start + KEY.len();
        while head.get(at).is_some_and(|b| space(*b)) {
            at += 1;
        }
        if head.get(at) != Some(&b'=') {
            return None;
        }
        at += 1;
        while head.get(at).is_some_and(|b| space(*b)) {
            at += 1;
        }
        if matches!(head.get(at), Some(b'"' | b'\'')) {
            at += 1;
        }
        let length = head[at.min(head.len())..]
            .iter()
            .take_while(|b| word(**b))
            .count();
        (length > 0).then(|| String::from_utf8_lossy(&head[at..at + length]).into_owned())
    })
}

/// `encodings.normalize_encoding` over a name `bytes.decode` lowercased: runs of other characters become one `_`
/// (none at the ends).
fn normalize(name: &str) -> String {
    let mut out = String::new();
    let mut separated = false;
    for c in name.to_ascii_lowercase().chars() {
        if c.is_alphanumeric() || c == '.' {
            if separated && !out.is_empty() {
                out.push('_');
            }
            out.push(c);
            separated = false;
        } else {
            separated = true;
        }
    }
    out
}

/// `data.decode(name)`: `Ok(None)` is a `UnicodeDecodeError` or a `LookupError` (the caller falls back to latin-1).
fn decode_named(data: &[u8], name: &str) -> Result<Option<String>, UnsupportedCharset> {
    let Some(codec) = codecs().lookup(&normalize(name)) else {
        return Ok(None);
    };
    Ok(match codec {
        "utf-8" => std::str::from_utf8(data).ok().map(str::to_owned),
        "utf-8-sig" => std::str::from_utf8(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data))
            .ok()
            .map(str::to_owned),
        "ascii" => data.is_ascii().then(|| latin1(data)),
        "iso8859-1" | "charmap" => Some(latin1(data)),
        "utf-16" => utf16(data),
        "utf-16-le" => utf16_units(data, false),
        "utf-16-be" => utf16_units(data, true),
        "utf-32" => utf32(data),
        "utf-32-le" => utf32_units(data, false),
        "utf-32-be" => utf32_units(data, true),
        _ => match codecs().high_half(codec) {
            Some(high) => single_byte(data, high),
            None => multi_byte(codec)?
                .decode_without_bom_handling_and_without_replacement(data)
                .map(Cow::into_owned),
        },
    })
}

fn decode_utf8(data: &[u8]) -> Option<String> {
    std::str::from_utf8(data).ok().map(str::to_owned)
}

fn latin1(data: &[u8]) -> String {
    data.iter().map(|b| char::from(*b)).collect()
}

fn single_byte(data: &[u8], high: &[u16]) -> Option<String> {
    data.iter()
        .map(|&b| {
            if b < 0x80 {
                Some(char::from(b))
            } else {
                high.get(usize::from(b) - 0x80)
                    .and_then(|&unit| (unit != 0xFFFE).then_some(unit))
                    .and_then(|unit| char::from_u32(u32::from(unit)))
            }
        })
        .collect()
}

/// `utf-16`: a byte order mark picks the order and is dropped; none means the machine's (little-endian).
fn utf16(data: &[u8]) -> Option<String> {
    match data {
        [0xFF, 0xFE, rest @ ..] => utf16_units(rest, false),
        [0xFE, 0xFF, rest @ ..] => utf16_units(rest, true),
        _ => utf16_units(data, false),
    }
}

fn utf16_units(data: &[u8], big: bool) -> Option<String> {
    let (pairs, odd) = data.as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    let units = pairs.iter().map(|pair| {
        if big {
            u16::from_be_bytes(*pair)
        } else {
            u16::from_le_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

/// `utf-32`, as `utf-16`.
fn utf32(data: &[u8]) -> Option<String> {
    match data {
        [0xFF, 0xFE, 0, 0, rest @ ..] => utf32_units(rest, false),
        [0, 0, 0xFE, 0xFF, rest @ ..] => utf32_units(rest, true),
        _ => utf32_units(data, false),
    }
}

fn utf32_units(data: &[u8], big: bool) -> Option<String> {
    let (quads, odd) = data.as_chunks::<4>();
    if !odd.is_empty() {
        return None;
    }
    quads
        .iter()
        .map(|quad| {
            char::from_u32(if big {
                u32::from_be_bytes(*quad)
            } else {
                u32::from_le_bytes(*quad)
            })
        })
        .collect()
}
