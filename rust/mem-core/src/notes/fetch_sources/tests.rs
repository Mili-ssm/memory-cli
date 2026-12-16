use super::{may_be_http, stem, urlparse_may_raise};

#[test]
fn the_stem_drops_the_md_suffix() {
    assert_eq!(
        stem("literature/computing/2017-vaswani-attention.md"),
        "2017-vaswani-attention"
    );
    assert_eq!(stem("literature/a/x.y.MD"), "x.y");
}

#[test]
fn a_url_that_urlparse_could_read_as_http_is_not_called_non_http() {
    for url in [
        "http://a",
        "HTTPS://a",
        " \t http://a",
        "ht\ttp://a",
        "\u{1}http:x",
        "httpfoo",
    ] {
        assert!(may_be_http(url), "{url:?}");
    }
    for url in ["ftp://a", "", "file:///x", "a.example/http", "h"] {
        assert!(!may_be_http(url), "{url:?}");
    }
}

#[test]
fn a_netloc_urlparse_may_refuse_is_flagged() {
    for url in [
        "//[x",
        "ftp://[::1",
        "ftp://h]/",
        "ftp://h\u{2100}/",
        "x\t//[y",
    ] {
        assert!(urlparse_may_raise(url), "{url:?}");
    }
    for url in ["ftp://a", "[a, b]", "mailto:x[1]", "", "a/b"] {
        assert!(!urlparse_may_raise(url), "{url:?}");
    }
}

mod flow {
    use super::super::{Network, Request, fetch_sources};
    use crate::config::Env;
    use std::cell::RefCell;
    use std::path::Path;
    use std::time::Duration;

    fn note(store: &Path, name: &str, url: &str) {
        let path = store.join(format!("literature/computing/{name}.md"));
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        let text = format!(
            "---\ntitle: T\nauthors: [Lee]\nyear: 2020\nkind: web\nurl: {url}\ntopics: [llm]\nadded: 2026-11-07\n---\n"
        );
        std::fs::write(path, text).expect("note");
    }

    fn page(words: usize) -> Vec<u8> {
        format!("<html><body><p>{}</p></body></html>", "word ".repeat(words)).into_bytes()
    }

    /// Three notes, one fetched page, one refused URL, one PDF: the pause is asked for before every request after the
    /// first, never before the note that made none, and nothing really sleeps.
    #[test]
    fn the_pause_comes_before_every_request_after_the_first() {
        let dir = tempfile::tempdir().expect("store");
        for (name, url) in [
            ("a", "http://h/a"),
            ("b", "http://h/b"),
            ("c", "http://h/c.pdf"),
        ] {
            note(dir.path(), name, url);
        }
        note(dir.path(), "d", "ftp://h/d");
        let asked = RefCell::new(Vec::new());
        let pauses = RefCell::new(Vec::new());
        let fetch = |url: &str| {
            asked.borrow_mut().push(url.to_owned());
            match url {
                "http://h/a" => Ok((page(250), "text/html".to_owned())),
                "http://h/b" => Err("HTTP 404".to_owned()),
                _ => Ok((b"%PDF".to_vec(), String::new())),
            }
        };
        let pause = |wait: Duration| pauses.borrow_mut().push((wait, asked.borrow().len()));
        let network = Network {
            fetch: &fetch,
            pause: &pause,
        };
        let env = Env::from_pairs([("PATH", "")]);
        let call = Request {
            env: &env,
            store: dir.path(),
            cwd: dir.path(),
            paths: &[],
            force: false,
            text_only: false,
            network: &network,
        };
        let out = fetch_sources(&call);
        let crate::memories::Outcome::Done {
            stdout: text, code, ..
        } = out
        else {
            panic!("a hand-over");
        };
        assert_eq!(code, 1);
        assert_eq!(
            text,
            "fetched literature/computing/a.md\n\
             failed literature/computing/b.md: HTTP 404\n\
             fetched literature/computing/c.md\n\
             failed literature/computing/d.md: url must start with http:// or https://\n\
             fetched 2, skipped 0, failed 2\n"
        );
        // before b (one request made) and before c (two made), none before a or d
        assert_eq!(
            *pauses.borrow(),
            [(Duration::from_secs(1), 1), (Duration::from_secs(1), 2)]
        );
        let sources = dir.path().join(".sources");
        assert!(sources.join("a/source.html").is_file());
        assert!(sources.join("a/source.txt").is_file());
        assert!(sources.join("c/source.pdf").is_file());
        assert!(!sources.join("b").exists());
    }
}
