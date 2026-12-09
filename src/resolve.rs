//! Resolve parsed mentions against a base directory.
//!
//! Parsing stays syntax-only; this module is the optional next step: turn a
//! path-shaped mention into an absolute path and check that it names what the
//! mention says (a file for `@a.rs` and `@a.rs:3`, a directory for `@docs/`).
//! Globs are reported back to the caller rather than expanded.

use std::fmt;
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};

use crate::{parse, Mention};

/// What a resolved mention names on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// A regular file (or a link to one).
    File,
    /// A directory (or a link to one).
    Directory,
}

/// A mention whose path exists and has the kind the mention asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[must_use]
pub struct Resolved {
    /// The mention as parsed.
    pub mention: Mention,
    /// The absolute (base-joined, `~`-expanded) path.
    pub path: PathBuf,
    /// What the path names.
    pub kind: Kind,
}

/// Why a mention did not resolve.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ResolveError {
    /// The mention failed syntax validation (`..`, NUL, empty, reversed range).
    Invalid {
        /// The mention.
        mention: Mention,
        /// What failed.
        errors: validator::ValidationErrors,
    },
    /// Nothing exists at the resolved path.
    Missing {
        /// The mention.
        mention: Mention,
        /// The path that was checked.
        path: PathBuf,
    },
    /// A file mention names something that is not a file.
    NotAFile {
        /// The mention.
        mention: Mention,
        /// The path that was checked.
        path: PathBuf,
    },
    /// A directory mention names something that is not a directory.
    NotADirectory {
        /// The mention.
        mention: Mention,
        /// The path that was checked.
        path: PathBuf,
    },
    /// A glob; expanding it is the caller's choice.
    Glob {
        /// The mention.
        mention: Mention,
    },
    /// The mention starts with `~` and `HOME` is not set.
    Home {
        /// The mention.
        mention: Mention,
    },
    /// Filesystem metadata lookup failed for a reason other than a missing
    /// path (for example, permission denied).
    Io {
        /// The mention.
        mention: Mention,
        /// The path that was checked.
        path: PathBuf,
        /// The underlying OS error kind.
        kind: std::io::ErrorKind,
        /// Human-readable error message.
        message: String,
    },
}

impl ResolveError {
    /// The mention that failed.
    pub fn mention(&self) -> &Mention {
        match self {
            Self::Invalid { mention, .. }
            | Self::Missing { mention, .. }
            | Self::NotAFile { mention, .. }
            | Self::NotADirectory { mention, .. }
            | Self::Glob { mention }
            | Self::Home { mention }
            | Self::Io { mention, .. } => mention,
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mention = self.mention();
        match self {
            Self::Invalid { errors, .. } => {
                write!(f, "{mention} is not a valid mention: {errors}")
            }
            Self::Missing { path, .. } => {
                write!(f, "{mention}: {} does not exist", path.display())
            }
            Self::NotAFile { path, .. } => {
                write!(f, "{mention}: {} is not a file", path.display())
            }
            Self::NotADirectory { path, .. } => {
                write!(f, "{mention}: {} is not a directory", path.display())
            }
            Self::Glob { .. } => write!(f, "{mention} is a glob and is not resolved"),
            Self::Home { .. } => write!(f, "{mention}: HOME is not set"),
            Self::Io { path, message, .. } => {
                write!(f, "{mention}: {}: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for ResolveError {}

impl Mention {
    /// Whether the mention reads as a path rather than a handle such as
    /// `@alice`: a directory, glob or line mention, or a file mention with a
    /// `/`, a standalone `~`, or a `.` in its last segment.
    ///
    /// # Examples
    ///
    /// ```
    /// use mentions::parse_mentions;
    ///
    /// let parsed = parse_mentions("ask @alice about @src/lib.rs and @Cargo.toml");
    /// let shaped: Vec<bool> = parsed.iter().map(|m| m.looks_like_path()).collect();
    /// assert_eq!(shaped, [false, true, true]);
    /// ```
    pub fn looks_like_path(&self) -> bool {
        match self {
            Mention::File(file) => {
                let path = file.path.as_str();
                path.contains('/') || path == "~" || path.contains('.')
            }
            _ => true,
        }
    }

    /// The 1-based inclusive lines a line or range mention names.
    ///
    /// # Examples
    ///
    /// ```
    /// use mentions::parse_mentions;
    ///
    /// assert_eq!(parse_mentions("@a.rs:3-5")[0].lines(), Some(3..=5));
    /// assert_eq!(parse_mentions("@a.rs:7")[0].lines(), Some(7..=7));
    /// assert_eq!(parse_mentions("@a.rs")[0].lines(), None);
    /// ```
    pub fn lines(&self) -> Option<RangeInclusive<u64>> {
        match self {
            Mention::FileLine(m) => Some(m.line..=m.line),
            Mention::FileRange(m) => Some(m.start..=m.end),
            _ => None,
        }
    }

    /// Resolve against `base`: validate, expand `~` from `HOME`, join a
    /// relative path onto `base`, and check the target's kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use mentions::{parse_mentions, Kind};
    ///
    /// let base = std::env::current_dir().unwrap();
    /// let resolved = parse_mentions("@Cargo.toml")[0].resolve(&base).unwrap();
    /// assert_eq!(resolved.kind, Kind::File);
    /// assert!(parse_mentions("@no/such.rs")[0].resolve(&base).is_err());
    /// ```
    pub fn resolve(&self, base: &Path) -> Result<Resolved, ResolveError> {
        let invalid = |errors| ResolveError::Invalid {
            mention: self.clone(),
            errors,
        };
        self.validate().map_err(invalid)?;
        if let Mention::FileRange(range) = self {
            if let Err(error) = range.validate_ordering() {
                let mut errors = validator::ValidationErrors::new();
                errors.add("start", error);
                return Err(invalid(errors));
            }
        }
        if let Mention::Glob(_) = self {
            return Err(ResolveError::Glob {
                mention: self.clone(),
            });
        }
        let path = self.absolute(base)?;
        let wanted = match self {
            Mention::Directory(_) => Kind::Directory,
            _ => Kind::File,
        };
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(ResolveError::Missing {
                    mention: self.clone(),
                    path,
                });
            }
            Err(err) => {
                return Err(ResolveError::Io {
                    mention: self.clone(),
                    path,
                    kind: err.kind(),
                    message: err.to_string(),
                });
            }
        };
        let found = if meta.is_dir() {
            Kind::Directory
        } else if meta.is_file() {
            Kind::File
        } else {
            return Err(match wanted {
                Kind::File => ResolveError::NotAFile {
                    mention: self.clone(),
                    path,
                },
                Kind::Directory => ResolveError::NotADirectory {
                    mention: self.clone(),
                    path,
                },
            });
        };
        match (wanted, found) {
            (Kind::File, Kind::Directory) => Err(ResolveError::NotAFile {
                mention: self.clone(),
                path,
            }),
            (Kind::Directory, Kind::File) => Err(ResolveError::NotADirectory {
                mention: self.clone(),
                path,
            }),
            _ => Ok(Resolved {
                mention: self.clone(),
                path,
                kind: found,
            }),
        }
    }

    fn absolute(&self, base: &Path) -> Result<PathBuf, ResolveError> {
        let written = self.path();
        let home_rest = if written == "~" {
            Some("")
        } else {
            written.strip_prefix("~/")
        };
        let expanded = match home_rest {
            Some(rest) => {
                let home = std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| ResolveError::Home {
                        mention: self.clone(),
                    })?;
                let rest = rest.trim_start_matches('/');
                if rest.is_empty() {
                    PathBuf::from(home)
                } else {
                    PathBuf::from(home).join(rest)
                }
            }
            None => PathBuf::from(written),
        };
        Ok(if expanded.is_absolute() {
            expanded
        } else {
            base.join(expanded)
        })
    }
}

/// Resolve every path-shaped mention in `text` against `base`, keeping each
/// token's byte range. Handles such as `@alice` are skipped.
///
/// # Examples
///
/// ```
/// let base = std::env::current_dir().unwrap();
/// let results = mentions::resolve_all("thanks @alice, see @Cargo.toml", &base);
/// assert_eq!(results.len(), 1);
/// assert!(results[0].1.is_ok());
/// ```
pub fn resolve_all(text: &str, base: &Path) -> Vec<(Range<usize>, Result<Resolved, ResolveError>)> {
    parse(text)
        .into_iter()
        .filter(|(_, mention)| mention.looks_like_path())
        .map(|(range, mention)| (range, mention.resolve(base)))
        .collect()
}
