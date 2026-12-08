# Changelog

All notable changes to this crate are documented here.

## [Unreleased]

## [0.1.2] - 2026-12-08

- `Mention::resolve`, `resolve_all`, `Resolved`, `Kind` and `ResolveError`:
  resolve path-shaped mentions against a base directory (`~` from `HOME`),
  checking that files are files and directories are directories. Globs are
  returned to the caller unexpanded.
- `Mention::looks_like_path` tells paths from handles such as `@alice`.
- `Mention::lines` returns the inclusive lines of a line or range mention.

## [0.1.1]

- Repository link and badges.

## [0.1.0] - 2026-10-29

- Initial release: `parse`, `parse_mentions`, `strip_mentions`, and
  `Mention`/`FileMention`/`DirectoryMention`/`FileLineMention`/
  `FileRangeMention`/`GlobMention` with `validator`-derived syntax validation.
