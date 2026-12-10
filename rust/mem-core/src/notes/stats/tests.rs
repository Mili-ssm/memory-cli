use super::is_index_readme;

#[test]
fn generated_readmes_of_the_typed_folders_are_not_links() {
    for rel in [
        "literature/README.md",
        "research/README.md",
        "knowledge/ops/README.md",
    ] {
        assert!(is_index_readme(rel), "{rel}");
    }
    for rel in [
        "README.md",
        "docs/README.md",
        "research/x/README.md",
        "literature/ops/x.md",
    ] {
        assert!(!is_index_readme(rel), "{rel}");
    }
}
