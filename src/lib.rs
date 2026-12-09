//! Parse and validate `@`-mention references in plain text.
//!
//! Many AI coding tools use `@`-mentions to attach context to a prompt: a `@`
//! token references a file, directory (trailing slash), line/range, or glob,
//! and the raw token is stripped from the prompt before the model sees the
//! resolved content. This crate extracts those tokens, validates their syntax,
//! and reports the byte range each occupied so the caller can splice resolved
//! content back in place.
//!
//! A mention is recognized only at the start of the text or after whitespace,
//! and trailing sentence punctuation is not part of it, so `bob@example.com`
//! stays prose.
//!
//! Parsing is syntax-only: [`Mention::validate`] rejects empty, NUL-bearing and
//! `..`-traversal paths before they are resolved, but resolving a path and
//! deciding what it may read is the caller's job.
//!
//! # Examples
//!
//! ```
//! use mentions::{Mention, parse, parse_mentions, strip_mentions};
//!
//! let prompt = "Review @src/lib.rs:10-20 and the @docs/ folder.";
//! let mentions = parse_mentions(prompt);
//! assert_eq!(mentions.len(), 2);
//! assert!(matches!(mentions[0], Mention::FileRange(_)));
//! assert_eq!(strip_mentions(prompt), "Review  and the  folder.");
//!
//! // Byte ranges let a caller replace a token with the resolved content.
//! let (range, mention) = &parse(prompt)[0];
//! assert_eq!(&prompt[range.clone()], "@src/lib.rs:10-20");
//! assert_eq!(mention.path(), "src/lib.rs");
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod resolve;

pub use resolve::{resolve_all, Kind, ResolveError, Resolved};

use std::fmt;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use validator::{Validate, ValidationError};

use winnow::ascii::digit1;
use winnow::combinator::opt;
use winnow::token::{one_of, take_till};
use winnow::{ModalResult, Parser};

/// A single parsed `@`-mention.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mention {
    /// `@path/to/file`
    File(FileMention),
    /// `@path/to/dir/` (trailing slash)
    Directory(DirectoryMention),
    /// `@path/to/file:LINE`
    FileLine(FileLineMention),
    /// `@path/to/file:START-END`
    FileRange(FileRangeMention),
    /// `@path/**/*.rs` (contains a glob metacharacter)
    Glob(GlobMention),
}

impl Mention {
    /// Validate the active variant's fields.
    ///
    /// # Examples
    ///
    /// ```
    /// use mentions::{FileMention, Mention};
    ///
    /// let ok = Mention::File(FileMention { path: "src/lib.rs".into() });
    /// assert!(ok.validate().is_ok());
    ///
    /// let traversal = Mention::File(FileMention { path: "../secret".into() });
    /// assert!(traversal.validate().is_err());
    /// ```
    pub fn validate(&self) -> Result<(), validator::ValidationErrors> {
        match self {
            Mention::File(m) => m.validate(),
            Mention::Directory(m) => m.validate(),
            Mention::FileLine(m) => m.validate(),
            Mention::FileRange(m) => m.validate(),
            Mention::Glob(m) => m.validate(),
        }
    }

    /// The referenced path (or glob pattern), for resolution by the caller.
    pub fn path(&self) -> &str {
        match self {
            Mention::File(m) => &m.path,
            Mention::Directory(m) => &m.path,
            Mention::FileLine(m) => &m.path,
            Mention::FileRange(m) => &m.path,
            Mention::Glob(m) => &m.pattern,
        }
    }
}

impl fmt::Display for Mention {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mention::File(m) => write!(f, "@{}", m.path),
            Mention::Directory(m) => write!(f, "@{}/", m.path.trim_end_matches('/')),
            Mention::FileLine(m) => write!(f, "@{}:{}", m.path, m.line),
            Mention::FileRange(m) => write!(f, "@{}:{}-{}", m.path, m.start, m.end),
            Mention::Glob(m) => write!(f, "@{}", m.pattern),
        }
    }
}

impl From<FileMention> for Mention {
    fn from(m: FileMention) -> Self {
        Self::File(m)
    }
}

impl From<DirectoryMention> for Mention {
    fn from(m: DirectoryMention) -> Self {
        Self::Directory(m)
    }
}

impl From<FileLineMention> for Mention {
    fn from(m: FileLineMention) -> Self {
        Self::FileLine(m)
    }
}

impl From<FileRangeMention> for Mention {
    fn from(m: FileRangeMention) -> Self {
        Self::FileRange(m)
    }
}

impl From<GlobMention> for Mention {
    fn from(m: GlobMention) -> Self {
        Self::Glob(m)
    }
}

/// `@path/to/file`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Validate)]
pub struct FileMention {
    /// Path exactly as written after `@` (no leading `@`; `~` is preserved).
    #[validate(length(min = 1), custom(function = "validate_safe_path"))]
    pub path: String,
}

/// `@path/to/dir/` (trailing slash)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Validate)]
pub struct DirectoryMention {
    /// Directory path without the trailing slash.
    #[validate(length(min = 1), custom(function = "validate_safe_path"))]
    pub path: String,
}

/// `@path/to/file:LINE`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Validate)]
pub struct FileLineMention {
    /// Path of the referenced file.
    #[validate(length(min = 1), custom(function = "validate_safe_path"))]
    pub path: String,
    /// 1-based line number.
    #[validate(range(min = 1))]
    pub line: u64,
}

/// `@path/to/file:START-END`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Validate)]
pub struct FileRangeMention {
    /// Path of the referenced file.
    #[validate(length(min = 1), custom(function = "validate_safe_path"))]
    pub path: String,
    /// 1-based first line of the range.
    #[validate(range(min = 1))]
    pub start: u64,
    /// 1-based last line of the range (inclusive).
    #[validate(range(min = 1))]
    pub end: u64,
}

impl FileRangeMention {
    /// Cross-field rule the derive can't express: `start <= end`.
    ///
    /// # Examples
    ///
    /// ```
    /// use mentions::FileRangeMention;
    ///
    /// let ok = FileRangeMention { path: "a.rs".into(), start: 1, end: 3 };
    /// assert!(ok.validate_ordering().is_ok());
    ///
    /// let backwards = FileRangeMention { path: "a.rs".into(), start: 3, end: 1 };
    /// assert!(backwards.validate_ordering().is_err());
    /// ```
    pub fn validate_ordering(&self) -> Result<(), ValidationError> {
        if self.start > self.end {
            let mut err = ValidationError::new("range_ordering");
            err.message = Some(
                format!(
                    "line range start ({}) must not exceed end ({})",
                    self.start, self.end
                )
                .into(),
            );
            return Err(err);
        }
        Ok(())
    }
}

/// `@path/**/*.rs`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Validate)]
pub struct GlobMention {
    /// Glob pattern, including its `*`, `?` or `[` metacharacters.
    #[validate(length(min = 1), custom(function = "validate_safe_path"))]
    pub pattern: String,
}

/// Reject NUL bytes and `..` traversal segments. Filesystem containment is the
/// caller's responsibility — this crate validates syntax.
fn validate_safe_path(path: &str) -> Result<(), ValidationError> {
    if path.contains('\0') {
        return Err(ValidationError::new("nul_byte"));
    }
    if std::path::Path::new(path)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(ValidationError::new("parent_dir_traversal"));
    }
    Ok(())
}

/// Trailing punctuation commonly glued onto a mention by surrounding prose.
const TRAILING_PUNCT: &[char] = &[',', '.', ';', ':', '!', '?', ')', ']', '}', '"', '\''];

/// Parse every `@`-mention in `text`, returning each mention plus the **byte
/// range** it occupied in `text`, so callers can strip the raw token and splice
/// resolved content in place.
///
/// # Examples
///
/// ```
/// use mentions::parse;
///
/// let prompt = "Read @src/main.rs:1-20 and @docs/";
/// let parsed = parse(prompt);
/// assert_eq!(parsed.len(), 2);
/// assert_eq!(&prompt[parsed[0].0.clone()], "@src/main.rs:1-20");
/// ```
pub fn parse(text: &str) -> Vec<(Range<usize>, Mention)> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut base = 0usize;
    while let Some(idx) = rest.find('@') {
        // A mention starts only at the beginning of the text or after
        // whitespace — `bob@example.com` and `foo@@bar` are prose, not mentions.
        let abs = base + idx;
        let boundary = abs == 0
            || text[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace());
        if !boundary {
            let advance = idx + '@'.len_utf8();
            rest = &rest[advance..];
            base += advance;
            continue;
        }
        let candidate = &rest[idx..];
        let mut c = candidate;
        if let Ok(m) = parse_mention(&mut c) {
            let consumed = candidate.len() - c.len();
            out.push((abs..abs + consumed, m));
            rest = &rest[idx + consumed..];
            base += idx + consumed;
        } else {
            let advance = idx + '@'.len_utf8();
            rest = &rest[advance..];
            base += advance;
        }
    }
    out
}

/// Convenience: the parsed mentions, dropping byte ranges.
pub fn parse_mentions(text: &str) -> Vec<Mention> {
    parse(text).into_iter().map(|(_, m)| m).collect()
}

/// Remove every `@`-mention token from `text`, leaving the surrounding prose.
///
/// # Examples
///
/// ```
/// assert_eq!(mentions::strip_mentions("Fix @src/a.rs, please"), "Fix , please");
/// ```
pub fn strip_mentions(text: &str) -> String {
    let mentions = parse(text);
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for (range, _) in mentions {
        out.push_str(&text[last..range.start]);
        last = range.end;
    }
    out.push_str(&text[last..]);
    out
}

/// Parse one mention at the current position (must start with `@`).
fn parse_mention(input: &mut &str) -> ModalResult<Mention> {
    let before = *input;
    one_of('@').parse_next(input)?;
    let _ = opt(one_of('~')).parse_next(input)?;
    let raw: &str = take_till(1.., |c: char| c.is_whitespace()).parse_next(input)?;
    let trimmed = trim_trailing_punct(raw);
    if trimmed.is_empty() || trimmed.bytes().all(|b| b == b'@') {
        return Err(backtrack());
    }
    // Un-consume trailing punctuation so the returned byte range excludes it
    // (the token stops before the comma/period that follows it in prose).
    let give_back = raw.len() - trimmed.len();
    let end = before.len() - input.len() - give_back;
    *input = &before[end..];
    classify(&before['@'.len_utf8()..end])
}

/// Trim trailing sentence punctuation, preserving a closing `)`, `]`, or `}`
/// that balances an earlier opening delimiter in the token (for example
/// `@src/file_[0-9]`, `@src/**/*.{ts,tsx}`, or `@src/copy(1)`).
fn trim_trailing_punct(mut s: &str) -> &str {
    while let Some(last) = s.chars().next_back() {
        if !TRAILING_PUNCT.contains(&last) {
            break;
        }
        let opener = match last {
            ')' => Some(b'('),
            ']' => Some(b'['),
            '}' => Some(b'{'),
            _ => None,
        };
        if let Some(open) = opener {
            let close = last as u8;
            let prefix = &s[..s.len() - 1];
            let opens = prefix.bytes().filter(|&b| b == open).count();
            let closes = prefix.bytes().filter(|&b| b == close).count();
            if opens > closes {
                break;
            }
        }
        s = &s[..s.len() - last.len_utf8()];
    }
    s
}

/// Classify an extracted (punctuation-trimmed) path token.
fn classify(path: &str) -> ModalResult<Mention> {
    if path.contains(['*', '?', '[']) {
        return Ok(Mention::Glob(GlobMention {
            pattern: path.to_string(),
        }));
    }
    if path.ends_with('/') {
        let dir = path.trim_end_matches('/');
        if dir.is_empty() {
            return Err(backtrack());
        }
        return Ok(Mention::Directory(DirectoryMention {
            path: dir.to_string(),
        }));
    }
    if let Some((file, start, end)) = try_line_spec(path) {
        return match end {
            Some(end) => Ok(Mention::FileRange(FileRangeMention {
                path: file.to_string(),
                start,
                end,
            })),
            None => Ok(Mention::FileLine(FileLineMention {
                path: file.to_string(),
                line: start,
            })),
        };
    }
    Ok(Mention::File(FileMention {
        path: path.to_string(),
    }))
}

/// `path:LINE` or `path:START-END`; `None` when `path` has no parseable line
/// suffix (then the whole token is a plain file path).
fn try_line_spec(path: &str) -> Option<(&str, u64, Option<u64>)> {
    let (file, spec) = path.rsplit_once(':')?;
    if file.is_empty() {
        return None;
    }
    let mut s = spec;
    let start = parse_uint(&mut s)?;
    if s.is_empty() {
        return Some((file, start, None));
    }
    if let Some(rest) = s.strip_prefix('-') {
        let mut r = rest;
        let end = parse_uint(&mut r)?;
        if r.is_empty() {
            return Some((file, start, Some(end)));
        }
    }
    None
}

/// Parse a non-negative integer with winnow `digit1`, then `std` convert.
fn parse_uint(input: &mut &str) -> Option<u64> {
    let digits: &str = digit1::<&str, winnow::error::ContextError>
        .parse_next(input)
        .ok()?;
    digits.parse::<u64>().ok()
}

fn backtrack() -> winnow::error::ErrMode<winnow::error::ContextError> {
    winnow::error::ErrMode::Backtrack(winnow::error::ContextError::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_single_file_mention() {
        let m = parse_mentions("Fix @src/auth.rs please");
        assert_eq!(
            m,
            vec![Mention::File(FileMention {
                path: "src/auth.rs".into()
            })]
        );
    }

    #[test]
    fn parses_directory_via_trailing_slash() {
        let m = parse_mentions("Audit @src/routes/ for deprecated APIs");
        assert_eq!(
            m,
            vec![Mention::Directory(DirectoryMention {
                path: "src/routes".into()
            })]
        );
    }

    #[test]
    fn parses_line_and_range_suffixes() {
        let m = parse_mentions("See @src/auth.rs:42 and @src/b.rs:40-60");
        assert_eq!(
            m,
            vec![
                Mention::FileLine(FileLineMention {
                    path: "src/auth.rs".into(),
                    line: 42
                }),
                Mention::FileRange(FileRangeMention {
                    path: "src/b.rs".into(),
                    start: 40,
                    end: 60
                }),
            ]
        );
    }

    #[test]
    fn parses_glob_mentions() {
        let m = parse_mentions("Refactor @*.rs to the new error type");
        assert_eq!(
            m,
            vec![Mention::Glob(GlobMention {
                pattern: "*.rs".into()
            })]
        );
    }

    #[test]
    fn strips_mentions_and_reports_byte_ranges() {
        let text = "Fix @src/a.rs, then @src/b.rs:5.";
        let pairs = parse(text);
        assert_eq!(pairs.len(), 2);
        let (range, _) = &pairs[0];
        assert_eq!(&text[range.clone()], "@src/a.rs");
        assert_eq!(strip_mentions(text), "Fix , then .");
    }

    #[test]
    fn trailing_punctuation_is_trimmed() {
        let m = parse_mentions("read @src/a.rs; and @src/b.rs)");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].path(), "src/a.rs");
        assert_eq!(m[1].path(), "src/b.rs");
    }

    #[test]
    fn home_absolute_paths_are_preserved() {
        let m = parse_mentions("import @~/.config/app/config.toml");
        assert_eq!(
            m,
            vec![Mention::File(FileMention {
                path: "~/.config/app/config.toml".into()
            })]
        );
    }

    #[test]
    fn non_mentions_yield_nothing() {
        assert!(parse_mentions("no at-signs here").is_empty());
        // A bare `@` with no token, and `@` inside prose, are skipped.
        assert!(parse_mentions("email me at bob@example.com").is_empty());
    }

    #[test]
    fn validation_rejects_traversal_and_nul() {
        let traversal = Mention::File(FileMention {
            path: "../secret".into(),
        });
        assert!(traversal.validate().is_err());

        let nul = Mention::File(FileMention {
            path: "a\0b".into(),
        });
        assert!(nul.validate().is_err());

        let ok = Mention::File(FileMention {
            path: "src/a.rs".into(),
        });
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn validation_rejects_bad_lines_and_ranges() {
        assert!(Mention::FileLine(FileLineMention {
            path: "a.rs".into(),
            line: 0
        })
        .validate()
        .is_err());
        let range = Mention::FileRange(FileRangeMention {
            path: "a.rs".into(),
            start: 5,
            end: 3,
        });
        assert!(range.validate().is_ok(), "derive checks each field");
        let FileRangeMention { start, end, .. } = match range {
            Mention::FileRange(m) => m,
            _ => unreachable!(),
        };
        assert!(start > end, "cross-field rule is exposed for the caller");
    }

    #[test]
    fn empty_and_bare_at_are_not_mentions() {
        assert!(parse_mentions("ends with @").is_empty());
        assert!(parse_mentions("@/").is_empty(), "root-only dir is invalid");
        assert!(
            parse_mentions("@//").is_empty(),
            "multi-slash root is invalid"
        );
        assert!(
            parse_mentions("@///").is_empty(),
            "multi-slash root is invalid"
        );
    }

    #[test]
    fn repeated_at_after_non_whitespace_is_not_a_mention() {
        assert!(parse_mentions("foo@@src/lib.rs").is_empty());
        assert!(parse_mentions("bob@@example.com").is_empty());
        assert!(parse_mentions("a@@b").is_empty());

        let text = "foo@@bar @src/lib.rs";
        let parsed = parse(text);
        assert_eq!(parsed.len(), 1);
        assert_eq!(&text[parsed[0].0.clone()], "@src/lib.rs");
    }

    #[test]
    fn glob_with_trailing_slash_is_glob_not_directory() {
        let m = parse_mentions("check @src/*/ and @**/");
        assert_eq!(
            m,
            vec![
                Mention::Glob(GlobMention {
                    pattern: "src/*/".into()
                }),
                Mention::Glob(GlobMention {
                    pattern: "**/".into()
                }),
            ]
        );
    }

    #[test]
    fn glob_character_class_keeps_closing_bracket() {
        let text = "match @src/file_[0-9], @src/file_[0-9]] and @src/a.rs]";
        let parsed = parse(text);
        assert_eq!(parsed.len(), 3);
        assert_eq!(&text[parsed[0].0.clone()], "@src/file_[0-9]");
        assert_eq!(
            parsed[0].1,
            Mention::Glob(GlobMention {
                pattern: "src/file_[0-9]".into()
            })
        );
        assert_eq!(&text[parsed[1].0.clone()], "@src/file_[0-9]");
        assert_eq!(
            parsed[1].1,
            Mention::Glob(GlobMention {
                pattern: "src/file_[0-9]".into()
            })
        );
        assert_eq!(&text[parsed[2].0.clone()], "@src/a.rs");
        assert_eq!(
            parsed[2].1,
            Mention::File(FileMention {
                path: "src/a.rs".into()
            })
        );
    }

    #[test]
    fn trailing_slashes_on_directories_are_normalized() {
        assert_eq!(
            parse_mentions("@src/routes//"),
            vec![Mention::Directory(DirectoryMention {
                path: "src/routes".into()
            })]
        );
        assert_eq!(
            parse_mentions("@~//"),
            vec![Mention::Directory(DirectoryMention { path: "~".into() })]
        );
    }

    #[test]
    fn glob_validation_rejects_parent_traversal() {
        let traversal = Mention::Glob(GlobMention {
            pattern: "../**/*.rs".into(),
        });
        assert!(traversal.validate().is_err());

        let dots_in_name = Mention::Glob(GlobMention {
            pattern: "foo..bar/*.rs".into(),
        });
        assert!(dots_in_name.validate().is_ok());
    }

    #[test]
    fn display_formats_all_mention_variants() {
        assert_eq!(
            Mention::File(FileMention {
                path: "src/lib.rs".into()
            })
            .to_string(),
            "@src/lib.rs"
        );
        assert_eq!(
            Mention::Directory(DirectoryMention {
                path: "docs".into()
            })
            .to_string(),
            "@docs/"
        );
        assert_eq!(
            Mention::FileLine(FileLineMention {
                path: "src/lib.rs".into(),
                line: 42
            })
            .to_string(),
            "@src/lib.rs:42"
        );
        assert_eq!(
            Mention::FileRange(FileRangeMention {
                path: "src/lib.rs".into(),
                start: 10,
                end: 20
            })
            .to_string(),
            "@src/lib.rs:10-20"
        );
        assert_eq!(
            Mention::Glob(GlobMention {
                pattern: "src/**/*.rs".into()
            })
            .to_string(),
            "@src/**/*.rs"
        );
    }

    #[test]
    fn multibyte_utf8_and_whitespace_boundaries() {
        let text = "café\t@src/a.rs\n检查 @docs/ — done";
        let parsed = parse(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(&text[parsed[0].0.clone()], "@src/a.rs");
        assert_eq!(&text[parsed[1].0.clone()], "@docs/");
        assert_eq!(strip_mentions(text), "café\t\n检查  — done");
    }

    #[test]
    fn non_numeric_or_malformed_line_specs_stay_files() {
        let m =
            parse_mentions("@src/a.rs:abc @src/a.rs:10- @:10 @src/a.rs:99999999999999999999999");
        assert_eq!(
            m,
            vec![
                Mention::File(FileMention {
                    path: "src/a.rs:abc".into()
                }),
                Mention::File(FileMention {
                    path: "src/a.rs:10-".into()
                }),
                Mention::File(FileMention { path: ":10".into() }),
                Mention::File(FileMention {
                    path: "src/a.rs:99999999999999999999999".into()
                }),
            ]
        );
    }

    #[test]
    fn home_path_with_range_and_bare_tilde() {
        assert!(parse_mentions("@~").is_empty());
        assert_eq!(
            parse_mentions("@~/src/a.rs:3-7"),
            vec![Mention::FileRange(FileRangeMention {
                path: "~/src/a.rs".into(),
                start: 3,
                end: 7,
            })]
        );
    }

    #[test]
    fn validation_checks_empty_and_nul_across_variants() {
        assert!(Mention::File(FileMention { path: "".into() })
            .validate()
            .is_err());
        assert!(Mention::Directory(DirectoryMention { path: "".into() })
            .validate()
            .is_err());
        assert!(Mention::Directory(DirectoryMention {
            path: "../dir".into()
        })
        .validate()
        .is_err());
        assert!(Mention::FileLine(FileLineMention {
            path: "a\0.rs".into(),
            line: 1
        })
        .validate()
        .is_err());
        assert!(Mention::FileRange(FileRangeMention {
            path: "a.rs".into(),
            start: 0,
            end: 5
        })
        .validate()
        .is_err());
        assert!(Mention::FileRange(FileRangeMention {
            path: "a.rs".into(),
            start: 5,
            end: 0
        })
        .validate()
        .is_err());
        assert!(Mention::Glob(GlobMention { pattern: "".into() })
            .validate()
            .is_err());
        assert!(Mention::Glob(GlobMention {
            pattern: "*.rs\0".into()
        })
        .validate()
        .is_err());
    }

    #[test]
    fn range_ordering_allows_equal_and_rejects_reversed() {
        let single = FileRangeMention {
            path: "a.rs".into(),
            start: 5,
            end: 5,
        };
        assert!(single.validate_ordering().is_ok());

        let reversed = FileRangeMention {
            path: "a.rs".into(),
            start: 6,
            end: 5,
        };
        assert!(reversed.validate_ordering().is_err());
    }

    #[test]
    fn repeated_at_tokens_and_diff_hunk_headers_are_ignored() {
        let diff = "@@ -10,4 +10,5 @@ fn main() {}";
        assert!(parse_mentions(diff).is_empty());
        assert_eq!(strip_mentions(diff), diff);
        assert!(parse_mentions("@@ @@@ @@@@").is_empty());

        let mixed = "@@ -1,2 +1,2 @@ see @src/lib.rs";
        assert_eq!(
            parse_mentions(mixed),
            vec![Mention::File(FileMention {
                path: "src/lib.rs".into()
            })]
        );
    }

    #[test]
    fn directory_display_does_not_double_trailing_slash() {
        let dir = Mention::from(DirectoryMention {
            path: "docs/".into(),
        });
        assert_eq!(dir.to_string(), "@docs/");
    }

    #[test]
    fn mentions_are_hashable_and_convertible_from_variants() {
        use std::collections::HashSet;

        let mut set: HashSet<Mention> = HashSet::new();
        set.insert(
            FileMention {
                path: "a.rs".into(),
            }
            .into(),
        );
        set.insert(
            FileMention {
                path: "a.rs".into(),
            }
            .into(),
        );
        set.insert(
            DirectoryMention {
                path: "docs".into(),
            }
            .into(),
        );
        set.insert(
            FileLineMention {
                path: "a.rs".into(),
                line: 1,
            }
            .into(),
        );
        set.insert(
            FileRangeMention {
                path: "a.rs".into(),
                start: 1,
                end: 2,
            }
            .into(),
        );
        set.insert(
            GlobMention {
                pattern: "*.rs".into(),
            }
            .into(),
        );
        assert_eq!(set.len(), 5);
    }

    #[test]
    fn balanced_braces_and_parens_are_preserved_in_tokens() {
        let text = "check @src/**/*.{ts,tsx}, @src/**/*.{rs,toml}}, @src/copy(1)) and @src/a.rs}";
        let parsed = parse(text);
        assert_eq!(parsed.len(), 4);
        assert_eq!(&text[parsed[0].0.clone()], "@src/**/*.{ts,tsx}");
        assert_eq!(
            parsed[0].1,
            Mention::Glob(GlobMention {
                pattern: "src/**/*.{ts,tsx}".into()
            })
        );
        assert_eq!(&text[parsed[1].0.clone()], "@src/**/*.{rs,toml}");
        assert_eq!(
            parsed[1].1,
            Mention::Glob(GlobMention {
                pattern: "src/**/*.{rs,toml}".into()
            })
        );
        assert_eq!(&text[parsed[2].0.clone()], "@src/copy(1)");
        assert_eq!(
            parsed[2].1,
            Mention::File(FileMention {
                path: "src/copy(1)".into()
            })
        );
        assert_eq!(&text[parsed[3].0.clone()], "@src/a.rs");
        assert_eq!(
            parsed[3].1,
            Mention::File(FileMention {
                path: "src/a.rs".into()
            })
        );
    }
}
