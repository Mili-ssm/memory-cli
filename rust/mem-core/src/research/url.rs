//! The parts of a URL the checks need (the port to fetch, the host a source stands for, the form that is stored),
//! read simply and strictly: a URL this cannot read is one the caller refuses or does not count.

use super::chars::stored_problem;

/// The most characters of a stored URL.
pub(super) const MAX_URL: usize = 2048;

/// The host and the written port of the authority of `url` (`scheme://[user@]host[:port]/...`) that ends at the first
/// of `stops`.
fn authority<'a>(url: &'a str, stops: &[char]) -> Option<(&'a str, Option<&'a str>)> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(stops).unwrap_or(rest.len());
    let host_port = rest[..end].rsplit('@').next().unwrap_or_default();
    let (host, port) = if host_port.starts_with('[') {
        let close = host_port.find(']')?;
        let after = &host_port[close + 1..];
        match after.strip_prefix(':') {
            Some(port) => (&host_port[..=close], Some(port)),
            None if after.is_empty() => (host_port, None),
            None => return None,
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    (!host.is_empty()).then_some((host, port))
}

/// The authority as a URL reader may take it: a backslash ends it as a slash does in a browser, and is a plain
/// character in RFC 3986; a port that is wrong in either reading refuses the URL.
const READINGS: [&[char]; 2] = [&['/', '?', '#', '\\'], &['/', '?', '#']];

/// Why `url` is not fetched on its port: only 80 and 443, or none written, are.
pub(super) fn port_problem(url: &str) -> Option<&'static str> {
    READINGS
        .iter()
        .filter_map(|stops| authority(url, stops))
        .any(|(_, port)| !matches!(port, None | Some("80" | "443")))
        .then_some("only ports 80 and 443 are fetched")
}

/// The host a source stands for: the last two labels of the host in lower case, without a trailing dot (an address
/// is kept whole); `None` when the URL has none. `a.example.org` and `example.org` are one site, and so are two
/// unrelated sites under `github.io` or `co.uk`: stricter, with no list of public suffixes to keep.
pub(super) fn site(url: &str) -> Option<String> {
    let host = authority(url, READINGS[1])?.0.to_lowercase();
    let host = host.trim_end_matches('.');
    let labels: Vec<&str> = host.split('.').collect();
    let address =
        host.starts_with('[') || labels.iter().all(|l| l.bytes().all(|b| b.is_ascii_digit()));
    if address || labels.len() <= 2 {
        return Some(host.to_owned());
    }
    Some(labels[labels.len() - 2..].join("."))
}

/// The URL as it is stored: without its fragment, with no white space or control character, at most [`MAX_URL`]
/// characters.
pub(super) fn stored(url: &str) -> Result<&str, &'static str> {
    let url = url.split_once('#').map_or(url, |(before, _)| before);
    if url.chars().any(char::is_whitespace) || stored_problem(url).is_some() {
        return Err("the URL holds white space or a control character");
    }
    if url.chars().count() > MAX_URL {
        return Err("the URL is over 2048 characters");
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_other_than_80_and_443_are_refused_wherever_they_hide() {
        for fine in [
            "http://a.example/x",
            "https://a.example:443/x",
            "http://a.example:80",
            "https://[2001:db8::1]:443/",
            "https://u:p@a.example/x?y=http://b:8080/",
        ] {
            assert_eq!(port_problem(fine), None, "{fine}");
        }
        for bad in [
            "http://a.example:8080/x",
            "http://a.example:0080/",
            "http://a.example:/x",
            "http://a.example:80@evil.example:22/",
            "http://a.example\\@b.example:81/",
            "https://[::1]:6379/",
        ] {
            assert!(port_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_site_is_its_host_without_www() {
        assert_eq!(
            site("https://WWW.Example.org/a").as_deref(),
            Some("example.org")
        );
        assert_eq!(
            site("http://user@example.org:80/").as_deref(),
            Some("example.org")
        );
        assert_eq!(site("no url"), None);
        assert_eq!(site("https://a.example.org/"), site("https://example.org/"));
        assert_eq!(
            site("https://example.org./").as_deref(),
            Some("example.org")
        );
        assert_eq!(site("https://[::1]/").as_deref(), Some("[::1]"));
        assert_eq!(site("http://10.0.0.1/").as_deref(), Some("10.0.0.1"));
        assert_ne!(
            site("https://a.example.org/"),
            site("https://a.example.com/")
        );
    }

    #[test]
    fn a_stored_url_loses_its_fragment_and_refuses_white_space_and_length() {
        assert_eq!(
            stored("https://a.example/p#frag"),
            Ok("https://a.example/p")
        );
        assert!(stored("https://a.example/a b").is_err());
        assert!(stored("https://a.example/a\u{200b}b").is_err());
        let long = format!("https://a.example/{}", "x".repeat(MAX_URL));
        assert!(stored(&long).is_err());
        let edge = format!("https://a.example/{}", "x".repeat(MAX_URL - 18));
        assert_eq!(stored(&edge), Ok(edge.as_str()));
    }
}
