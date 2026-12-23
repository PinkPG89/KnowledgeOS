use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{
    knowledge_object::identity::ObjectId,
    path::{AttachmentPath, CanonicalPath, MarkdownPath, PathError},
};

/// 동기화 논리 Vault, 기기, 엔티티, 작업의 안정적인 식별자 검증 오류입니다.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum SyncDomainError {
    #[error("invalid UUID identifier: {0}")]
    InvalidUuid(String),

    #[error("invalid canonical path: {0}")]
    InvalidPath(#[from] PathError),

    #[error("path segment is not portable across Windows/macOS: {segment} ({reason})")]
    NonPortablePath {
        segment: String,
        reason: &'static str,
    },

    #[error("invalid content hash format; expected sha256:<64 lowercase hex>")]
    InvalidContentHash,

    #[error("device name must be 1 to 128 visible characters")]
    InvalidDeviceName,
}

macro_rules! define_sync_uuid {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            #[must_use]
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }

            /// Canonical UUID 문자열을 파싱합니다.
            ///
            /// # Errors
            ///
            /// 유효한 UUID 형식이 아니면 [`SyncDomainError::InvalidUuid`]를 반환합니다.
            pub fn parse(raw: &str) -> Result<Self, SyncDomainError> {
                let trimmed = raw.trim();
                let uuid = Uuid::parse_str(trimmed)
                    .map_err(|_| SyncDomainError::InvalidUuid(raw.to_owned()))?;
                if trimmed != uuid.hyphenated().to_string() {
                    return Err(SyncDomainError::InvalidUuid(raw.to_owned()));
                }
                Ok(Self(uuid))
            }

            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            #[must_use]
            pub const fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0.hyphenated())
            }
        }
    };
}

define_sync_uuid!(
    /// 여러 기기가 공유하는 논리 동기화 Vault의 고유 식별자입니다.
    SyncVaultId
);

define_sync_uuid!(
    /// 계정·Vault에 등록된 개별 설치/프로필 기기의 고유 식별자입니다.
    DeviceId
);

define_sync_uuid!(
    /// 경로 변경에도 유지되는 문서·첨부·폴더의 안정적인 `UUIDv7` 식별자입니다.
    EntityId
);

define_sync_uuid!(
    /// 멱등 재전송과 receipt 추적에 사용하는 동기화 작업 고유 식별자입니다.
    OperationId
);

define_sync_uuid!(
    /// 서버 복원·백업 롤백 시 stale cursor를 감지하기 위한 변경 로그 세대 식별자입니다.
    LogGenerationId
);

/// 동기화 대상 엔티티 종류입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Markdown,
    Attachment,
    Folder,
    KnowledgeObject,
}

impl EntityKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Attachment => "attachment",
            Self::Folder => "folder",
            Self::KnowledgeObject => "knowledge_object",
        }
    }

    /// 저장 문자열에서 엔티티 종류를 복원합니다.
    ///
    /// # Errors
    ///
    /// 알 수 없는 문자열이면 오류 메시지를 반환합니다.
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        match raw {
            "markdown" => Ok(Self::Markdown),
            "attachment" => Ok(Self::Attachment),
            "folder" => Ok(Self::Folder),
            "knowledge_object" => Ok(Self::KnowledgeObject),
            _ => Err("unknown sync entity kind"),
        }
    }
}

/// 중앙 서버가 확정한 엔티티의 영속 메타데이터 스냅샷입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncEntityRecord {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    pub size_bytes: u64,
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_path: Option<String>,
    pub updated_at: String,
}

/// 중앙 변경 로그의 단일 확정 이벤트입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncChangeEvent {
    pub seq: u64,
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    pub size_bytes: u64,
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<DeviceId>,
    pub recorded_at: String,
}

/// `MoveWithLinks` 묶음 안에서 이동 대상과 함께 원자적으로 갱신할 연결 Markdown 노트입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkedMarkdownUpdate {
    pub entity_id: EntityId,
    pub base_revision: u64,
    pub base_hash: String,
    pub content_utf8: String,
}

/// 클라이언트가 중앙 서버에 제출하는 조건부 동기화 변경 작업입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SyncOperationPayload {
    Create {
        entity_id: EntityId,
        kind: EntityKind,
        path: String,
        #[serde(default)]
        content_utf8: Option<String>,
        #[serde(default)]
        blob_id: Option<String>,
    },
    Replace {
        entity_id: EntityId,
        base_revision: u64,
        base_hash: String,
        content_utf8: String,
    },
    ReplaceAttachment {
        entity_id: EntityId,
        base_revision: u64,
        base_hash: String,
        blob_id: String,
    },
    Move {
        entity_id: EntityId,
        base_revision: u64,
        from_path: String,
        to_path: String,
    },
    MoveWithLinks {
        entity_id: EntityId,
        base_revision: u64,
        from_path: String,
        to_path: String,
        #[serde(default)]
        link_updates: Vec<LinkedMarkdownUpdate>,
    },
    Trash {
        entity_id: EntityId,
        base_revision: u64,
        expected_path: String,
    },
    Restore {
        entity_id: EntityId,
        base_revision: u64,
        #[serde(default)]
        target_path: Option<String>,
    },
    UpsertInkObject {
        object_id: ObjectId,
        base_revision: u64,
        #[serde(default)]
        base_manifest_hash: Option<String>,
        path: String,
        ink_document_json: String,
    },
}

impl SyncOperationPayload {
    /// 작업이 직접 참조하는 대표 경로(존재하는 경우)를 반환합니다.
    #[must_use]
    pub fn primary_path(&self) -> Option<&str> {
        match self {
            Self::Create { path, .. } | Self::UpsertInkObject { path, .. } => Some(path.as_str()),
            Self::Move { to_path, .. } | Self::MoveWithLinks { to_path, .. } => {
                Some(to_path.as_str())
            }
            Self::Trash { expected_path, .. } => Some(expected_path.as_str()),
            Self::Restore { target_path, .. } => target_path.as_deref(),
            Self::Replace { .. } | Self::ReplaceAttachment { .. } => None,
        }
    }
}

/// 서버가 확정한 동기화 작업 영수증(receipt)입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncOperationReceipt {
    pub operation_id: OperationId,
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub revision: u64,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_path: Option<String>,
    pub change_seq: u64,
    pub replayed: bool,
}

/// 충돌 시 서버의 최신 상태를 함께 전달해 클라이언트가 원본과 편집본을 모두 보존할 수 있게 합니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncConflictDetails {
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<EntityId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
}

/// `sha256:<64 lowercase hex>` 형식의 content hash를 검증합니다.
///
/// # Errors
///
/// 형식이 맞지 않으면 [`SyncDomainError::InvalidContentHash`]를 반환합니다.
pub fn validate_content_hash(raw: &str) -> Result<&str, SyncDomainError> {
    let Some(hex) = raw.strip_prefix("sha256:") else {
        return Err(SyncDomainError::InvalidContentHash);
    };
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(SyncDomainError::InvalidContentHash);
    }
    Ok(raw)
}

/// 등록할 기기 이름(1~128자, 제어 문자 금지)을 검증합니다.
///
/// # Errors
///
/// 비어 있거나 제어 문자가 포함되거나 길이를 초과하면 [`SyncDomainError::InvalidDeviceName`]을 반환합니다.
pub fn validate_device_name(raw: &str) -> Result<String, SyncDomainError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 || trimmed.chars().any(char::is_control)
    {
        return Err(SyncDomainError::InvalidDeviceName);
    }
    Ok(trimmed.to_owned())
}

/// 기존 [`CanonicalPath`] 규칙에 더해 Windows·macOS 멀티 OS 동기화 이식성 규칙을 검증합니다.
///
/// - Windows 금지 문자(`< > : " | ? *`) 거부
/// - 세그먼트 끝의 ASCII 공백 또는 `.` 거부
/// - Windows 예약 장치명(`CON`, `PRN`, `AUX`, `NUL`, `COM1`~`COM9`, `LPT1`~`LPT9`, 확장자·위첨자 포함) 거부
///
/// # Errors
///
/// 정규 경로 또는 이식성 규칙을 위반하면 [`SyncDomainError`]를 반환합니다.
pub fn validate_portable_sync_path(
    raw: &str,
    kind: EntityKind,
) -> Result<CanonicalPath, SyncDomainError> {
    let canonical = match kind {
        EntityKind::Markdown => MarkdownPath::parse(raw)?.as_canonical().clone(),
        EntityKind::Attachment => AttachmentPath::parse(raw)?.as_canonical().clone(),
        EntityKind::Folder | EntityKind::KnowledgeObject => CanonicalPath::parse(raw)?,
    };
    for segment in canonical.segments() {
        validate_portable_segment(segment)?;
    }
    Ok(canonical)
}

fn validate_portable_segment(segment: &str) -> Result<(), SyncDomainError> {
    if segment
        .chars()
        .any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(SyncDomainError::NonPortablePath {
            segment: segment.to_owned(),
            reason: "contains Windows forbidden character",
        });
    }
    if segment.ends_with(' ') || segment.ends_with('.') {
        return Err(SyncDomainError::NonPortablePath {
            segment: segment.to_owned(),
            reason: "trailing space or dot is not portable on Windows",
        });
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    if is_windows_reserved_name(stem) {
        return Err(SyncDomainError::NonPortablePath {
            segment: segment.to_owned(),
            reason: "reserved Windows device name",
        });
    }
    Ok(())
}

fn is_windows_reserved_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    {
        let mut chars = rest.chars();
        if let (Some(digit), None) = (chars.next(), chars.next()) {
            return matches!(digit, '1'..='9' | '¹' | '²' | '³');
        }
    }
    false
}

/// 대소문자 무시 파일시스템(Windows·macOS)에서 동일 경로 충돌을 검출하기 위한 정규화 비교 키입니다.
#[must_use]
pub fn case_fold_path_key(canonical_path: &str) -> String {
    canonical_path.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_lowercase_uuids_and_rejects_non_canonical() {
        let id = EntityId::generate();
        let text = id.to_string();
        assert_eq!(EntityId::parse(&text).expect("parse"), id);
        assert!(EntityId::parse(&text.to_uppercase()).is_err());
        assert!(EntityId::parse("not-a-uuid").is_err());
    }

    #[test]
    fn enforces_portable_sync_paths_across_windows_and_macos() {
        assert!(
            validate_portable_sync_path("팀 노트/2026 회의 메모.md", EntityKind::Markdown).is_ok()
        );
        assert!(validate_portable_sync_path("projects/sub-dir", EntityKind::Folder).is_ok());

        for bad in [
            "notes/CON.md",
            "notes/nul.md",
            "notes/COM1.md",
            "notes/lpt³.md",
            "notes/a:b.md",
            "notes/what?.md",
            "notes/star*.md",
            "notes/a|b.md",
            "notes/dir /note.md",
            "notes/dir./note.md",
        ] {
            assert!(
                validate_portable_sync_path(bad, EntityKind::Markdown).is_err(),
                "expected rejection for {bad}"
            );
        }
        assert!(validate_portable_sync_path("notes/folder.", EntityKind::Folder).is_err());
        assert!(validate_portable_sync_path("notes/folder ", EntityKind::Folder).is_err());
    }

    #[test]
    fn detects_case_folding_collisions_while_preserving_original_path() {
        assert_eq!(
            case_fold_path_key("Projects/Note.md"),
            case_fold_path_key("projects/note.md")
        );
    }
}
