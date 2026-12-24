use serde::{Deserialize, Serialize};

use crate::domain::path::{CanonicalPath, MarkdownPath};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Reader,
    Editor,
}

impl Role {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Editor => "editor",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformRole {
    #[default]
    User,
    OpsAdmin,
}

impl PlatformRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::OpsAdmin => "ops_admin",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    PendingApproval,
    #[default]
    Active,
    Disabled,
}

impl AccountStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebAccess {
    pub(crate) id: String,
    pub(crate) role: Role,
    pub(crate) root: Option<CanonicalPath>,
    pub(crate) platform_role: PlatformRole,
}

impl WebAccess {
    #[must_use]
    pub const fn new(id: String, role: Role, root: Option<CanonicalPath>) -> Self {
        Self {
            id,
            role,
            root,
            platform_role: PlatformRole::User,
        }
    }

    #[must_use]
    pub const fn with_platform_role(mut self, platform_role: PlatformRole) -> Self {
        self.platform_role = platform_role;
        self
    }

    #[must_use]
    pub const fn platform_role(&self) -> PlatformRole {
        self.platform_role
    }

    #[must_use]
    pub const fn is_ops_admin(&self) -> bool {
        matches!(self.platform_role, PlatformRole::OpsAdmin)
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

    /// Scoped API/MCP 토큰의 권한과 소유자 계정의 현재 권한을 교집합으로 계산합니다.
    ///
    /// 토큰은 소유자의 `doc_role`·`scope_root`를 초과할 수 없으며,
    /// API 토큰은 플랫폼 관리자(`ops_admin`) 권한을 상속하지 않습니다.
    #[must_use]
    pub fn intersect(&self, token_role: Role, token_root: Option<&CanonicalPath>) -> Option<Self> {
        let effective_role = match (self.role, token_role) {
            (Role::Editor, Role::Editor) => Role::Editor,
            _ => Role::Reader,
        };
        let effective_root = match (self.root.as_ref(), token_root) {
            (None, None) => None,
            (None, Some(token_path)) => Some(token_path.clone()),
            (Some(user_path), None) => Some(user_path.clone()),
            (Some(user_path), Some(token_path)) => {
                if suffix_in(token_path, user_path).is_some() {
                    Some(token_path.clone())
                } else if suffix_in(user_path, token_path).is_some() {
                    Some(user_path.clone())
                } else {
                    return None;
                }
            }
        };
        Some(Self {
            id: self.id.clone(),
            role: effective_role,
            root: effective_root,
            platform_role: PlatformRole::User,
        })
    }
}

pub(crate) fn scope_contains(
    parent: Option<&CanonicalPath>,
    child: Option<&CanonicalPath>,
) -> bool {
    match (parent, child) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(parent), Some(child)) => suffix_in(child, parent).is_some(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersect_clamps_role_scope_and_strips_platform_admin() {
        let user = WebAccess::new(
            "alice".to_owned(),
            Role::Editor,
            Some(CanonicalPath::parse("team/notes").unwrap()),
        )
        .with_platform_role(PlatformRole::OpsAdmin);

        let sub = CanonicalPath::parse("team/notes/sub").unwrap();
        let narrowed = user.intersect(Role::Reader, Some(&sub)).unwrap();
        assert_eq!(narrowed.role, Role::Reader);
        assert_eq!(
            narrowed.root.as_ref().map(CanonicalPath::as_str),
            Some("team/notes/sub")
        );
        assert!(!narrowed.is_ops_admin());

        let broader = CanonicalPath::parse("team").unwrap();
        let clamped = user.intersect(Role::Editor, Some(&broader)).unwrap();
        assert_eq!(
            clamped.root.as_ref().map(CanonicalPath::as_str),
            Some("team/notes")
        );

        let disjoint = CanonicalPath::parse("other").unwrap();
        assert!(user.intersect(Role::Reader, Some(&disjoint)).is_none());
    }
}
