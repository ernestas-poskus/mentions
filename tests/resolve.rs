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

#[test]
fn tilde_prefixed_name_is_not_expanded_to_home() {
    let base = tree();

    let handle = mention("@~alice");
    assert!(
        !handle.looks_like_path(),
        "`~alice` is not a `~/...` home path"
    );

    let error = mention("@~alice/file.rs")
        .resolve(base.path())
        .expect_err("missing relative path");
    assert!(
        matches!(
            error,
            ResolveError::Missing { ref path, .. } if path == &base.path().join("~alice/file.rs")
        ),
        "must join onto base, not HOME: {error:?}"
    );
}

#[test]
fn glob_traversal_is_invalid() {
    let base = tree();

    let error = mention("@../*.rs")
        .resolve(base.path())
        .expect_err("glob traversal must be rejected");

    assert!(
        matches!(error, ResolveError::Invalid { .. }),
        "got {error:?}"
    );
}

#[test]
fn glob_with_trailing_slash_returns_glob_error() {
    let base = tree();

    let error = mention("@src/*/")
        .resolve(base.path())
        .expect_err("directory glob must not be treated as a literal dir");

    assert!(matches!(error, ResolveError::Glob { .. }), "got {error:?}");
}

#[test]
fn path_through_a_file_is_missing() {
    let base = tree();

    let error = mention("@src/lib.rs/child")
        .resolve(base.path())
        .expect_err("child under a regular file does not exist");

    assert!(
        matches!(error, ResolveError::Missing { .. }),
        "got {error:?}"
    );
}

#[test]
fn error_display_preserves_full_mention_syntax() {
    let base = tree();

    let reversed = mention("@src/lib.rs:9-2")
        .resolve(base.path())
        .expect_err("reversed range");
    assert!(
        reversed.to_string().starts_with("@src/lib.rs:9-2 "),
        "got: {reversed}"
    );

    let not_dir = mention("@src/lib.rs/")
        .resolve(base.path())
        .expect_err("not a dir");
    assert!(
        not_dir.to_string().starts_with("@src/lib.rs/: "),
        "got: {not_dir}"
    );

    let not_file = mention("@docs:3")
        .resolve(base.path())
        .expect_err("not a file");
    assert!(
        not_file.to_string().starts_with("@docs:3: "),
        "got: {not_file}"
    );
}

#[test]
fn line_and_range_mentions_resolve_existing_files() {
    let base = tree();

    let line = mention("@src/lib.rs:1")
        .resolve(base.path())
        .expect("line mention must resolve");
    assert_eq!(line.kind, Kind::File);
    assert_eq!(line.mention.lines(), Some(1..=1));

    let range = mention("@src/lib.rs:1-3")
        .resolve(base.path())
        .expect("range mention must resolve");
    assert_eq!(range.kind, Kind::File);
    assert_eq!(range.mention.lines(), Some(1..=3));
}

#[test]
fn directory_mention_resolves_existing_directory() {
    let base = tree();

    let resolved = mention("@docs/")
        .resolve(base.path())
        .expect("docs/ must resolve");
    assert_eq!(resolved.kind, Kind::Directory);
    assert_eq!(resolved.path, base.path().join("docs"));
    assert_eq!(resolved.mention.lines(), None);
}

#[test]
fn zero_line_is_invalid() {
    let base = tree();

    let error = mention("@src/lib.rs:0")
        .resolve(base.path())
        .expect_err("line 0 must be rejected");
    assert!(
        matches!(error, ResolveError::Invalid { .. }),
        "got {error:?}"
    );
    assert_eq!(error.mention().path(), "src/lib.rs");
}

#[test]
fn resolve_all_preserves_ranges_for_ok_and_err_results() {
    let base = tree();
    let text = "check @src/lib.rs and @src/missing.rs, cc @bob";

    let results = resolve_all(text, base.path());
    assert_eq!(results.len(), 2);
    assert_eq!(&text[results[0].0.clone()], "@src/lib.rs");
    assert!(results[0].1.is_ok());
    assert_eq!(&text[results[1].0.clone()], "@src/missing.rs");
    assert!(matches!(results[1].1, Err(ResolveError::Missing { .. })));
}

#[test]
fn looks_like_path_distinguishes_handles_from_paths() {
    assert!(!mention("@alice").looks_like_path());
    assert!(mention("@src/lib.rs").looks_like_path());
    assert!(mention("@Cargo.toml").looks_like_path());
    assert!(mention("@docs/").looks_like_path());
    assert!(mention("@src/lib.rs:1").looks_like_path());
    assert!(mention("@src/lib.rs:1-2").looks_like_path());
    assert!(mention("@*.rs").looks_like_path());
}

#[cfg(unix)]
#[test]
fn symlinks_resolve_to_their_target_kind() {
    use std::os::unix::fs::symlink;

    let base = tree();
    symlink(base.path().join("src/lib.rs"), base.path().join("link.rs")).expect("file symlink");
    symlink(base.path().join("docs"), base.path().join("docs-link")).expect("dir symlink");

    let file = mention("@link.rs")
        .resolve(base.path())
        .expect("file symlink resolves");
    assert_eq!(file.kind, Kind::File);

    let dir = mention("@docs-link/")
        .resolve(base.path())
        .expect("dir symlink resolves");
    assert_eq!(dir.kind, Kind::Directory);
}

#[cfg(unix)]
#[test]
fn unreadable_parent_directory_returns_io_error() {
    use std::os::unix::fs::PermissionsExt;

    let base = tree();
    let locked = base.path().join("locked");
    std::fs::create_dir(&locked).expect("locked dir");
    std::fs::write(locked.join("secret.rs"), "").expect("secret file");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");

    let result = mention("@locked/secret.rs").resolve(base.path());

    // Restore permissions before asserting so TempDir cleans up cleanly.
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod 755");

    // Root ignores 000 permissions, so only assert Io when access was denied.
    if let Err(error) = result {
        assert!(
            matches!(
                error,
                ResolveError::Io {
                    kind: std::io::ErrorKind::PermissionDenied,
                    ..
                }
            ),
            "expected Io(PermissionDenied), got {error:?}"
        );
        assert!(error.to_string().starts_with("@locked/secret.rs: "));
    }
}

#[test]
fn brace_glob_returns_glob_error_with_full_pattern() {
    let base = tree();

    let error = mention("@src/**/*.{ts,tsx}")
        .resolve(base.path())
        .expect_err("brace glob is not expanded");

    assert!(matches!(error, ResolveError::Glob { .. }), "got {error:?}");
    assert_eq!(error.mention().path(), "src/**/*.{ts,tsx}");
}

#[test]
fn resolved_values_can_be_deduplicated_in_a_hash_set() {
    use std::collections::HashSet;

    let base = tree();
    let results = resolve_all("read @src/lib.rs and @src/lib.rs again", base.path());
    let unique: HashSet<_> = results.into_iter().map(|(_, r)| r.unwrap()).collect();
    assert_eq!(unique.len(), 1);
}
