use super::{last_name, source_extension, url_path};

#[test]
fn the_extension_comes_from_the_content_type_first() {
    for (url, content_type, ext) in [
        ("http://a/x.html", "application/pdf", "pdf"),
        ("http://a/x.pdf", "text/html; charset=utf-8", "html"),
        ("http://a/x.pdf", " Application/XHTML+xml ;q=1", "html"),
        ("http://a/x.html", "text/plain", "txt"),
        ("http://a/x", "application/octet-stream", "html"),
        ("http://a/x.PDF", "", "pdf"),
        ("http://a/x.txt", "", "txt"),
        ("http://a/x.htm", "", "html"),
        ("http://a/x.docx", "", "html"),
        ("http://a/x.pdf?download=1#frag", "", "pdf"),
        ("http://a/x.pdf;v=1", "", "pdf"),
        ("http://a/dir.pdf/", "", "pdf"),
        ("http://a/", "", "html"),
        ("http://a", "", "html"),
    ] {
        assert_eq!(
            source_extension(url, content_type),
            ext,
            "{url} {content_type:?}"
        );
    }
}

#[test]
fn the_path_loses_the_params_of_its_last_segment_only() {
    assert_eq!(url_path("http://a/b;x/c.pdf"), "/b;x/c.pdf");
    assert_eq!(url_path("http://a/b/c.pdf;x"), "/b/c.pdf");
    assert_eq!(url_path("http://a/b/c.pdf?q=1;2"), "/b/c.pdf");
}

#[test]
fn the_name_is_the_last_component_pathlib_keeps() {
    assert_eq!(last_name("/a/b.pdf//"), "b.pdf");
    assert_eq!(last_name("/a/b.pdf/."), "b.pdf");
    assert_eq!(last_name("/"), "");
    assert_eq!(last_name(""), "");
}
