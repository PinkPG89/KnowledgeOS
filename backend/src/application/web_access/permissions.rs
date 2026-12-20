use serde::{Deserialize, Serialize};

use crate::domain::path::{CanonicalPath, MarkdownPath};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Reader,
    Editor,
}

#[derive(Clone, Debug)]
pub struct WebAccess {
    pub(crate) id: String,
    pub(crate) role: Role,
    pub(crate) root: Option<CanonicalPath>,
}

impl WebAccess {
    #[must_use]
    pub const fn new(id: String, role: Role, root: Option<CanonicalPath>) -> Self {
        Self { id, role, root }
    }
}

pub(crate) enum DirectoryAccess<'a> {
    List,
    /// The next segment of the configured path can be shown without reading the filesystem.
    ShowChild(&'a str),
    Denied,
}

pub(crate) struct AccessDenied;

impl WebAccess {
    pub(crate) fn can_edit(&self) -> bool {
        matches!(self.role, Role::Editor)
    }

    pub(crate) fn includes_canonical(&self, path: &CanonicalPath) -> bool {
        self.root
            .as_ref()
            .is_none_or(|root| path != root && suffix_in(path, root).is_some())
    }

    pub(crate) fn includes_file(&self, path: &MarkdownPath) -> bool {
        self.includes_canonical(path.as_canonical())
    }

    pub(crate) fn directory_access(&self, path: Option<&CanonicalPath>) -> DirectoryAccess<'_> {
        let Some(root) = &self.root else {
            return DirectoryAccess::List;
        };
        let remainder = match path {
            Some(path) if suffix_in(path, root).is_some() => return DirectoryAccess::List,
            Some(path) => suffix_in(root, path),
            None => Some(root.as_str()),
        };
        remainder.map_or(DirectoryAccess::Denied, |path| {
            DirectoryAccess::ShowChild(path.split_once('/').map_or(path, |(first, _)| first))
        })
    }

    /// Intersect the requested prefix with the account scope. The index receives the account root
    /// independently so an ancestor prefix never broadens the rows that can be returned.
    pub(crate) fn search_root(
        &self,
        prefix: Option<&CanonicalPath>,
    ) -> Result<Option<&CanonicalPath>, AccessDenied> {
        let root = self.root.as_ref();
        if root.zip(prefix).is_some_and(|(root, prefix)| {
            suffix_in(prefix, root).is_none() && suffix_in(root, prefix).is_none()
        }) {
            return Err(AccessDenied);
        }
        Ok(root)
    }
}

fn suffix_in<'a>(path: &'a CanonicalPath, root: &CanonicalPath) -> Option<&'a str> {
    let suffix = path.as_str().strip_prefix(root.as_str())?;
    if suffix.is_empty() {
        Some(suffix)
    } else {
        suffix.strip_prefix('/')
    }
}
