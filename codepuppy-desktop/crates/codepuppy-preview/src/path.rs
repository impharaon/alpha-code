//! Workspace-relative paths and containment (AC-10).
//!
//! A requested path is refused before any adapter is asked when it could leave the workspace:
//! absolute, drive-qualified, `..`, `.`, empty segments or control characters. The adapter then
//! resolves links and reports the real path; a file is admitted only when that real path lies
//! strictly inside the workspace root, so a link pointing outside the workspace is refused too.

use codepuppy_contracts::entities::{CanonicalDirectory, MAX_ID_BYTES};

use crate::DomainError;

/// A relative path that cannot name anything outside its workspace by its spelling.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceRelativePath(String);

impl WorkspaceRelativePath {
    /// Parses `raw` (either separator), refusing every spelling that could escape the root.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        if raw.is_empty() || raw.len() > MAX_ID_BYTES || raw.chars().any(char::is_control) {
            return Err(DomainError::NotAuthorised);
        }
        let normalized = raw.replace('\\', "/");
        let mut chars = normalized.chars();
        let drive_qualified =
            matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic());
        if normalized.starts_with('/') || drive_qualified {
            return Err(DomainError::NotAuthorised);
        }
        if normalized.split('/').any(|segment| segment.is_empty() || segment == "." || segment == "..") {
            return Err(DomainError::NotAuthorised);
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// True when `real_path` names an entry strictly inside `root`. Both are compared after
/// separator normalisation; `real_path` must itself be a normalised absolute path.
pub fn lies_within(root: &CanonicalDirectory, real_path: &str) -> bool {
    if CanonicalDirectory::new(real_path).is_err() {
        return false;
    }
    let root = root.as_str().replace('\\', "/");
    let real = real_path.replace('\\', "/");
    if real == root {
        return false;
    }
    let prefix = if root.ends_with('/') { root } else { format!("{root}/") };
    real.strip_prefix(&prefix).is_some_and(|rest| !rest.is_empty())
}
