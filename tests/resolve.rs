use mentions::{parse_mentions, resolve_all, Kind, Mention, ResolveError};
use std::path::Path;
use tempfile::TempDir;

/// A base with `src/lib.rs` and `docs/`.
fn tree() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src");
    std::fs::create_dir_all(dir.path().join("docs")).expect("docs");
    std::fs::write(dir.path().join("src/lib.rs"), "fn main() {}\n").expect("lib.rs");
    dir
}

fn mention(text: &str) -> Mention {
    parse_mentions(text).remove(0)
}

#[test]
fn a_file_mention_resolves_against_the_base() {
    let base = tree();

    let resolved = mention("@src/lib.rs").resolve(base.path());

    let resolved = resolved.expect("an existing file must resolve");
    assert_eq!(
        resolved.path,
        base.path().join("src/lib.rs"),
        "the path is joined onto the base"
    );
    assert_eq!(resolved.kind, Kind::File);
}

#[test]
fn an_absolute_path_ignores_the_base() {
    let base = tree();
    let absolute = format!("@{}", base.path().join("src/lib.rs").display());

    let resolved = mention(&absolute).resolve(Path::new("/nonexistent"));

    assert!(
        resolved.is_ok(),
        "an absolute path must not be joined onto the base: {resolved:?}"
    );
}

#[test]
fn a_tilde_path_resolves_under_home() {
    let home = std::env::var_os("HOME").expect("HOME is set in tests");

    let resolved = mention("@~/").resolve(Path::new("/nonexistent"));

    let resolved = resolved.expect("the home directory exists");
    assert_eq!(
        resolved.path,
        Path::new(&home),
        "`~` expands to HOME, not the base"
    );
    assert_eq!(resolved.kind, Kind::Directory);
}

#[test]
fn a_missing_file_names_the_resolved_path() {
    let base = tree();

    let error = mention("@src/nope.rs")
        .resolve(base.path())
        .expect_err("missing file");

    assert!(
        error
            .to_string()
            .contains(&base.path().join("src/nope.rs").display().to_string()),
        "the error must name the resolved path, got: {error}"
    );
}

#[test]
fn a_directory_mention_on_a_file_is_not_a_directory() {
    let base = tree();

    let error = mention("@src/lib.rs/")
        .resolve(base.path())
        .expect_err("a file is not a directory");

    assert!(
        matches!(error, ResolveError::NotADirectory { .. }),
        "got {error:?}"
    );
}

#[test]
fn a_file_mention_on_a_directory_is_not_a_file() {
    let base = tree();

    let error = mention("@docs:3")
        .resolve(base.path())
        .expect_err("a directory is not a file");

    assert!(
        matches!(error, ResolveError::NotAFile { .. }),
        "got {error:?}"
    );
}

#[test]
fn a_reversed_range_is_invalid() {
    let base = tree();

    let error = mention("@src/lib.rs:9-2")
        .resolve(base.path())
        .expect_err("reversed range");

    assert!(
        matches!(error, ResolveError::Invalid { .. }),
        "got {error:?}"
    );
}

#[test]
fn parent_traversal_is_invalid() {
    let base = tree();

    let error = mention("@../etc/passwd")
        .resolve(base.path())
        .expect_err("traversal");

    assert!(
        matches!(error, ResolveError::Invalid { .. }),
        "got {error:?}"
    );
}

#[test]
fn globs_are_left_to_the_caller() {
    let base = tree();

    let error = mention("@src/*.rs")
        .resolve(base.path())
        .expect_err("globs are not resolved");

    assert!(matches!(error, ResolveError::Glob { .. }), "got {error:?}");
}

#[test]
fn a_bare_handle_is_not_path_shaped() {
    let handle = mention("@alice");

    assert!(
        !handle.looks_like_path(),
        "a handle without / or extension is prose"
    );
}

#[test]
fn lines_of_a_range_are_inclusive() {
    let range = mention("@src/lib.rs:2-4");

    assert_eq!(
        range.lines(),
        Some(2..=4),
        "a range names its first through last line"
    );
}

#[test]
fn resolve_all_skips_prose_handles() {
    let base = tree();

    let results = resolve_all("ping @alice: read @src/lib.rs and @docs/", base.path());

    assert_eq!(
        results.len(),
        2,
        "only the two path-shaped mentions resolve: {results:?}"
    );
    assert!(results[0].1.is_ok(), "src/lib.rs exists: {results:?}");
    assert!(results[1].1.is_ok(), "docs/ exists: {results:?}");
}
