//! A tag's path: `clothing.accessory.necklace`. What the user types is
//! normalized (case, spaces) or refused with a reason, never stripped
//! silently: a tag that is not what was typed would be found by nobody.

use regex::Regex;
use std::cmp::Ordering;
use std::sync::LazyLock;

pub const MAX_SEGMENTS: usize = 8;
/// In characters, like [`MAX_PATH`].
pub const MAX_SEGMENT: usize = 48;
pub const MAX_PATH: usize = 200;

/// Why a typed path is no tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    /// Nothing between two dots, or before the first one.
    EmptySegment,
    BadChar(char),
    SegmentTooLong,
    TooDeep,
    TooLong,
}

/// A valid, normalized path. Sorted segment by segment, so that a tag comes
/// right before what is under it: as text, `a-c` falls between `a` and `a.b`
/// (`-` sorts before `.`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TagPath(String);

/// Combining marks: the vowel signs and tone marks of Hindi or Thai, and
/// accents typed apart from their letter, which `char::is_alphanumeric` does
/// not count although no word of theirs is written without them.
fn is_mark(c: char) -> bool {
    static MARK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{M}$").ok());
    !c.is_ascii() && MARK.as_ref().is_some_and(|mark| mark.is_match(c.encode_utf8(&mut [0; 4])))
}

impl TagPath {
    /// The tag `typed` names. Case, the spaces around segments and one
    /// trailing `.` or `.*` (`object.*` is `object` and what is under it) do
    /// not count; spaces inside a segment become one `-`. The full stops a
    /// Japanese or Chinese keyboard types for the dot key (`。`, `．`, `｡`)
    /// separate segments like `.`: no word holds one, and refusing them
    /// would refuse every path typed without leaving the input method.
    pub fn parse(typed: &str) -> Result<TagPath, PathError> {
        let typed = typed.replace(['。', '．', '｡'], ".");
        let typed = typed.trim();
        let typed = typed.strip_suffix(".*").or_else(|| typed.strip_suffix('.')).unwrap_or(typed).trim();
        if typed.is_empty() {
            return Err(PathError::Empty);
        }
        let mut path = String::with_capacity(typed.len());
        for (n, segment) in typed.to_lowercase().split('.').enumerate() {
            if n > 0 {
                path.push('.');
            }
            let start = path.len();
            for (n, word) in segment.split_whitespace().enumerate() {
                if n > 0 {
                    path.push('-');
                }
                path.push_str(word);
            }
            let segment = &path[start..];
            if segment.is_empty() {
                return Err(PathError::EmptySegment);
            }
            for (n, c) in segment.chars().enumerate() {
                // (a mark needs a letter before it)
                if !(c.is_alphanumeric() || matches!(c, '-' | '_') || (n > 0 && is_mark(c))) {
                    return Err(PathError::BadChar(c));
                }
            }
        }
        Self::sized(path)
    }

    /// `path`, made of valid segments, within the limits.
    fn sized(path: String) -> Result<TagPath, PathError> {
        if path.split('.').any(|segment| segment.chars().count() > MAX_SEGMENT) {
            return Err(PathError::SegmentTooLong);
        }
        if path.split('.').count() > MAX_SEGMENTS {
            return Err(PathError::TooDeep);
        }
        if path.chars().count() > MAX_PATH {
            return Err(PathError::TooLong);
        }
        Ok(TagPath(path))
    }

    /// The path of no tag, for the ids that name none (`index::Index`).
    pub(super) fn none() -> TagPath {
        TagPath(String::new())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('.')
    }

    pub fn parent(&self) -> Option<TagPath> {
        self.0.rsplit_once('.').map(|(parent, _)| TagPath(parent.to_owned()))
    }

    /// The last segment.
    pub fn leaf(&self) -> &str {
        self.0.rsplit_once('.').map_or(&self.0, |(_, leaf)| leaf)
    }

    pub fn is_or_under(&self, ancestor: &TagPath) -> bool {
        self.0
            .strip_prefix(&ancestor.0)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    }

    /// This path once `from`, which it is or is under, is called `to`.
    pub(super) fn moved(&self, from: &TagPath, to: &TagPath) -> Result<TagPath, PathError> {
        let rest = self.0.strip_prefix(&from.0).unwrap_or_default();
        Self::sized(format!("{}{rest}", to.0))
    }

    /// What this path is called once the tag `from` became `to`; None when
    /// it is neither `from` nor under it.
    pub fn renamed(&self, from: &TagPath, to: &TagPath) -> Option<TagPath> {
        self.is_or_under(from).then(|| self.moved(from, to).ok()).flatten()
    }
}

impl Ord for TagPath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.segments().cmp(other.segments())
    }
}

impl PartialOrd for TagPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for TagPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
