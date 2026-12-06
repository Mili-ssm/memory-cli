//! YAML 1.1 scalar resolution and construction as PyYAML does it (`yaml.resolver`, `yaml.constructor`).
//!
//! Only plain scalars are resolved implicitly; the tables below are PyYAML's regular expressions, in its order.

use super::{Error, Profile, Value};
use regex::Regex;
use std::fmt::Write;
use std::sync::LazyLock;

/// The type a plain scalar resolves to. `Merge` and `Value` (`<<`, `=`) exist in both profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Bool,
    Float,
    Int,
    Merge,
    Null,
    Timestamp,
    Value,
    Str,
}

struct Resolver {
    kind: Kind,
    pattern: Regex,
}

fn resolver(kind: Kind, pattern: &str) -> Resolver {
    Resolver {
        kind,
        pattern: Regex::new(pattern).expect("a literal pattern"),
    }
}

// PyYAML's `$` also matches before a final newline; a plain scalar never ends in one, so `$` is end of text.
static RESOLVERS: LazyLock<Vec<Resolver>> = LazyLock::new(|| {
    vec![
        resolver(
            Kind::Bool,
            "^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$",
        ),
        resolver(
            Kind::Float,
            r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
        ),
        resolver(
            Kind::Int,
            r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$",
        ),
        resolver(Kind::Merge, "^(?:<<)$"),
        resolver(Kind::Null, "^(?:~|null|Null|NULL|)$"),
        resolver(
            Kind::Timestamp,
            r"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?(?:[Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$",
        ),
        resolver(Kind::Value, "^(?:=)$"),
    ]
});

static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        "^(?P<year>[0-9][0-9][0-9][0-9])-(?P<month>[0-9][0-9]?)-(?P<day>[0-9][0-9]?)",
        "(?:(?:[Tt]|[ \\t]+)(?P<hour>[0-9][0-9]?):(?P<minute>[0-9][0-9]):(?P<second>[0-9][0-9])",
        "(?:\\.(?P<fraction>[0-9]*))?",
        "(?:[ \\t]*(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)(?::(?P<tz_minute>[0-9][0-9]))?))?)?$",
    ))
    .expect("a literal pattern")
});

/// First bytes a typed scalar can start with. Every `RESOLVERS` pattern must be reachable from this set: a new
/// or changed resolver that can start with another byte needs it added here (a test checks the known samples).
const FIRST_BYTES: &[u8] = b"yYnNtTfFoO0123456789+-.<~=";

/// The type of a plain scalar. `Hub` drops the timestamp and bool resolvers (`notes.note.HubLoader`).
pub(super) fn resolve(text: &str, profile: Profile) -> Kind {
    // Every pattern above is anchored and needs one of these first characters (or no text at all, for null), so
    // most words skip the regular expressions.
    if text
        .as_bytes()
        .first()
        .is_some_and(|b| !FIRST_BYTES.contains(b))
    {
        return Kind::Str;
    }
    resolve_by_patterns(text, profile)
}

fn resolve_by_patterns(text: &str, profile: Profile) -> Kind {
    RESOLVERS
        .iter()
        .filter(|r| profile == Profile::Safe || !matches!(r.kind, Kind::Bool | Kind::Timestamp))
        .find(|r| r.pattern.is_match(text))
        .map_or(Kind::Str, |r| r.kind)
}

/// The value of a scalar of the given kind (`Merge` and `Value` have no constructor of their own).
pub(super) fn construct(kind: Kind, text: &str) -> Result<Value, Error> {
    match kind {
        Kind::Null => Ok(Value::Null),
        Kind::Bool => bool_value(text),
        Kind::Int => int_value(text).map(Value::Int),
        Kind::Float => float_value(text).map(Value::Float),
        Kind::Timestamp => timestamp_value(text),
        Kind::Str => Ok(Value::Str(text.to_owned())),
        Kind::Merge | Kind::Value => Err(Error::new(format!(
            "could not determine a constructor for the tag of {text:?}"
        ))),
    }
}

fn bool_value(text: &str) -> Result<Value, Error> {
    match text.to_lowercase().as_str() {
        "yes" | "true" | "on" => Ok(Value::Bool(true)),
        "no" | "false" | "off" => Ok(Value::Bool(false)),
        _ => Err(Error::new(format!("not a bool: {text:?}"))),
    }
}

/// An unsigned integer in base 1e9, enough for what Python's `int` gives without a bigint crate.
struct Big(Vec<u32>);

impl Big {
    const BASE: u64 = 1_000_000_000;

    fn zero() -> Self {
        Big(vec![0])
    }

    fn mul_add(&mut self, mul: u32, add: u32) {
        let mut carry = u64::from(add);
        for limb in &mut self.0 {
            let v = u64::from(*limb) * u64::from(mul) + carry;
            *limb = u32::try_from(v % Self::BASE).expect("below 1e9");
            carry = v / Self::BASE;
        }
        while carry > 0 {
            self.0
                .push(u32::try_from(carry % Self::BASE).expect("below 1e9"));
            carry /= Self::BASE;
        }
    }

    fn parse(digits: &str, radix: u32) -> Result<Self, Error> {
        if digits.is_empty() {
            return Err(Error::new("an integer with no digits"));
        }
        let mut big = Big::zero();
        for c in digits.chars() {
            let digit = c
                .to_digit(radix)
                .ok_or_else(|| Error::new(format!("invalid digit {c:?} in an integer")))?;
            big.mul_add(radix, digit);
        }
        Ok(big)
    }

    fn is_zero(&self) -> bool {
        self.0.iter().all(|&limb| limb == 0)
    }

    fn decimal(&self) -> String {
        let mut limbs = self.0.iter().rev().skip_while(|&&limb| limb == 0);
        let Some(first) = limbs.next() else {
            return "0".to_owned();
        };
        let mut out = first.to_string();
        for limb in limbs {
            write!(out, "{limb:09}").expect("a String accepts writes");
        }
        out
    }
}

/// `value` split into its sign and the rest, as `construct_yaml_int` and `construct_yaml_float` do.
fn sign_of(value: &str) -> Result<(bool, &str), Error> {
    match value.as_bytes().first() {
        None => Err(Error::new("an empty number")),
        Some(b'-') => Ok((true, &value[1..])),
        Some(b'+') => Ok((false, &value[1..])),
        Some(_) => Ok((false, value)),
    }
}

/// Python's limit for converting an integer to or from decimal text; PyYAML's `int(...)` or the later `str` fails above it.
const MAX_INT_DIGITS: usize = 4300;

/// `construct_yaml_int`: binary, octal and hexadecimal prefixes, `_` separators, sexagesimal `1:30`. The decimal
/// string keeps PyYAML's arbitrary precision.
fn int_value(text: &str) -> Result<String, Error> {
    let cleaned = text.replace('_', "");
    let (negative, rest) = sign_of(&cleaned)?;
    let magnitude = if rest == "0" {
        Big::zero()
    } else if let Some(digits) = rest.strip_prefix("0b") {
        Big::parse(digits, 2)?
    } else if let Some(digits) = rest.strip_prefix("0x") {
        Big::parse(digits, 16)?
    } else if rest.starts_with('0') {
        Big::parse(rest, 8)?
    } else if rest.contains(':') {
        let mut parts = rest.split(':');
        let mut big = Big::parse(parts.next().unwrap_or_default(), 10)?;
        for part in parts {
            let digit = part
                .parse::<u32>()
                .map_err(|_| Error::new("invalid sexagesimal part"))?;
            big.mul_add(60, digit);
        }
        big
    } else {
        Big::parse(rest, 10)?
    };
    let sign = if negative && !magnitude.is_zero() {
        "-"
    } else {
        ""
    };
    let digits = magnitude.decimal();
    if digits.len() > MAX_INT_DIGITS {
        return Err(Error::new("integer exceeds the limit of 4300 digits"));
    }
    Ok(format!("{sign}{digits}"))
}

/// `construct_yaml_float`: `.inf`, `.nan`, sexagesimal `1:30.5` and plain decimals.
fn float_value(text: &str) -> Result<f64, Error> {
    let cleaned = text.replace('_', "").to_lowercase();
    let (negative, rest) = sign_of(&cleaned)?;
    let sign = if negative { -1.0 } else { 1.0 };
    let parse = |part: &str| {
        part.parse::<f64>()
            .map_err(|_| Error::new(format!("not a float: {part:?}")))
    };
    if rest == ".inf" {
        Ok(sign * f64::INFINITY)
    } else if rest == ".nan" {
        Ok(f64::NAN)
    } else if rest.contains(':') {
        let mut value = 0.0;
        let mut base = 1.0;
        for part in rest.split(':').rev() {
            value += parse(part)? * base;
            base *= 60.0;
        }
        Ok(sign * value)
    } else {
        Ok(sign * parse(rest)?)
    }
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn number(group: Option<regex::Match<'_>>) -> u32 {
    group.map_or(0, |m| m.as_str().parse().expect("a regex-checked number"))
}

/// `construct_yaml_timestamp` with Python's `datetime` range checks (an impossible date or time is an error).
fn timestamp_value(text: &str) -> Result<Value, Error> {
    let caps = TIMESTAMP
        .captures(text)
        .ok_or_else(|| Error::new(format!("not a timestamp: {text:?}")))?;
    let year = number(caps.name("year"));
    let month = number(caps.name("month"));
    let day = number(caps.name("day"));
    if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return Err(Error::new(format!(
            "day is out of range for month: {text:?}"
        )));
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    if caps.name("hour").is_none() {
        return Ok(Value::Date(date));
    }
    let (hour, minute, second) = (
        number(caps.name("hour")),
        number(caps.name("minute")),
        number(caps.name("second")),
    );
    if hour > 23 || minute > 59 || second > 59 {
        return Err(Error::new(format!("time is out of range: {text:?}")));
    }
    let mut fraction = caps
        .name("fraction")
        .map_or(String::new(), |m| m.as_str().chars().take(6).collect());
    while fraction.len() < 6 {
        fraction.push('0');
    }
    let offset = match caps.name("tz_sign") {
        Some(sign) => {
            let minutes = i64::from(number(caps.name("tz_hour"))) * 60
                + i64::from(number(caps.name("tz_minute")));
            let signed = if sign.as_str() == "-" {
                -minutes
            } else {
                minutes
            };
            Some(signed * 60)
        }
        None => caps.name("tz").map(|_| 0),
    };
    if offset.is_some_and(|seconds| seconds.abs() >= 24 * 3600) {
        return Err(Error::new("offset must be strictly between -24h and 24h"));
    }
    Ok(Value::DateTime {
        text: format!("{date}T{hour:02}:{minute:02}:{second:02}.{fraction}"),
        offset,
    })
}

#[cfg(test)]
mod tests {
    use super::{FIRST_BYTES, Kind, RESOLVERS, construct, resolve, resolve_by_patterns};
    use crate::yaml::{Profile, Value};

    fn kind(text: &str) -> Kind {
        resolve(text, Profile::Safe)
    }

    #[test]
    fn the_first_byte_set_covers_every_resolver() {
        let samples = [
            "+1",
            "-0x1F",
            "0o17",
            "0b101",
            "1_000",
            "1:30:00",
            ".5",
            "-.inf",
            ".NaN",
            "y",
            "N",
            "yes",
            "On",
            "OFF",
            "true",
            "False",
            "~",
            "null",
            "Null",
            "2026-12-06",
            "2026-12-06T10:00:00Z",
            "<<",
            "=",
            "0",
            "010",
            "1.5",
            "-1.5e+3",
            "+.INF",
            "NO",
            "tRUE",
            "",
        ];
        for text in samples {
            if let Some(byte) = text.as_bytes().first() {
                assert!(
                    FIRST_BYTES.contains(byte),
                    "{text:?} starts outside the set"
                );
            }
            for profile in [Profile::Safe, Profile::Hub] {
                assert_eq!(
                    resolve(text, profile),
                    resolve_by_patterns(text, profile),
                    "{text:?}"
                );
            }
        }
        // Each resolver is exercised by at least one sample, so none escapes the check above.
        for resolver in RESOLVERS.iter() {
            assert!(
                samples.iter().any(|t| resolver.pattern.is_match(t)),
                "no sample matches {:?}",
                resolver.kind
            );
        }
    }

    #[test]
    fn yaml_1_1_resolution() {
        for (text, expected) in [
            ("yes", Kind::Bool),
            ("OFF", Kind::Bool),
            ("y", Kind::Str),
            ("010", Kind::Int),
            ("0o10", Kind::Str),
            ("0x1F", Kind::Int),
            ("1_000", Kind::Int),
            ("1:30", Kind::Int),
            ("1:30.5", Kind::Float),
            ("1e3", Kind::Str),
            ("1.0e+3", Kind::Float),
            (".5", Kind::Float),
            (".inf", Kind::Float),
            ("~", Kind::Null),
            ("", Kind::Null),
            ("2026-11-17", Kind::Timestamp),
            ("<<", Kind::Merge),
            ("=", Kind::Value),
        ] {
            assert_eq!(kind(text), expected, "{text:?}");
        }
    }

    #[test]
    fn hub_keeps_dates_and_bools_as_strings() {
        assert_eq!(resolve("yes", Profile::Hub), Kind::Str);
        assert_eq!(resolve("2026-11-17", Profile::Hub), Kind::Str);
        assert_eq!(resolve("010", Profile::Hub), Kind::Int);
    }

    #[test]
    fn integers_keep_arbitrary_precision() {
        let int = |t: &str| match construct(Kind::Int, t) {
            Ok(Value::Int(s)) => s,
            other => panic!("{other:?}"),
        };
        assert_eq!(int("010"), "8");
        assert_eq!(int("-0x_ff"), "-255");
        assert_eq!(int("1:30"), "90");
        assert_eq!(int("-0"), "0");
        assert_eq!(
            int("123456789012345678901234567890"),
            "123456789012345678901234567890"
        );
        assert_eq!(int("0b101"), "5");
    }

    #[test]
    fn integers_over_python_limit_are_errors() {
        assert!(construct(Kind::Int, &"1".repeat(4300)).is_ok());
        assert!(construct(Kind::Int, &"1".repeat(4301)).is_err());
    }

    #[test]
    fn impossible_timestamps_are_errors() {
        assert!(construct(Kind::Timestamp, "2026-02-30").is_err());
        assert!(construct(Kind::Timestamp, "2026-02-03 24:00:00").is_err());
        assert!(construct(Kind::Timestamp, "2024-02-29").is_ok());
    }
}
