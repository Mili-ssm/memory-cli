//! `html_to_text` runs on downloads of up to 50 MB: pages built to make a scanner quadratic must stay linear. Python's
//! own parser is quadratic on the first of them (`"<span>" * n + "</b>" * n`: 20,000 elements take it 25 s); this port
//! must not be. Each input is built here and has about `SIZE` bytes; the bound is generous (CI is slow, and the dev
//! profile of `cargo test` is unoptimised) and still far below the minutes a quadratic scan takes at this size.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use mem_core::py::html_text::html_to_text;

const SIZE: usize = 2_000_000;
const BOUND: Duration = Duration::from_secs(5);

/// `head`, then `first` and `second` repeated until the page holds about `SIZE` bytes.
fn page(head: &str, first: &str, second: &str) -> Vec<u8> {
    let each = SIZE / (first.len() + second.len().max(1)).max(1);
    let mut page = head.to_owned();
    page.push_str(&first.repeat(each));
    page.push_str(&second.repeat(each));
    page.into_bytes()
}

/// The text of `bytes`, which must come within `BOUND`: a quadratic scan is reported after the bound, not at its end.
fn converts_in_time(name: &str, bytes: &[u8]) -> String {
    let (sender, receiver) = mpsc::channel();
    let page = bytes.to_vec();
    thread::spawn(move || {
        let _ = sender.send(html_to_text(&page).expect("no charset is named"));
    });
    receiver
        .recv_timeout(BOUND)
        .unwrap_or_else(|_| panic!("{name}: {} bytes took over {BOUND:?}", bytes.len()))
}

#[test]
fn end_tags_of_elements_that_are_not_open_cost_nothing() {
    converts_in_time("end tags", &page("", "<span>", "</b>"));
}

#[test]
fn start_tags_that_close_nothing_cost_nothing() {
    converts_in_time("void closers", &page("", "<span>", "<hr>"));
    converts_in_time("below a scope", &page("<p><div>", "<span>", "<hr>"));
}

#[test]
fn end_tags_of_chrome_that_is_not_open_cost_nothing() {
    converts_in_time("chrome", &page("", "<button>", "</nav>"));
}

#[test]
fn text_among_many_open_elements_costs_nothing() {
    converts_in_time("text", &page("", "<span>a", ""));
}

#[test]
fn unclosed_scripts_cost_one_pass() {
    let text = converts_in_time("scripts", &page("", "<script>", ""));
    assert_eq!(text, "\n");
    converts_in_time("styles and scripts", &page("", "<script><style>", ""));
}
