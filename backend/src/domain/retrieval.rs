use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize, de};
use thiserror::Error;

use crate::domain::knowledge_object::identity::{
    ArtifactId, EvidenceId, ObjectId, RetrievalRequestId,
};

use super::{knowledge_object::identity::FindingId, security::PolicyDestination};

const MAX_QUERY_CHARS: usize = 4096;
const MAX_CONTEXT_CHARS: usize = 256 * 1024;
const MAX_EVIDENCE_ITEMS: usize = 64;

/// RAG가 검색할 object 범위입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RetrievalScope {
    AllAccessible,
    Object { object_id: ObjectId },
    Objects { object_ids: Vec<ObjectId> },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RetrievalScopeDto {
    AllAccessible,
    Object { object_id: ObjectId },
    Objects { object_ids: Vec<ObjectId> },
}

impl TryFrom<RetrievalScopeDto> for RetrievalScope {
    type Error = RetrievalDomainError;

    fn try_from(value: RetrievalScopeDto) -> Result<Self, Self::Error> {
        match value {
            RetrievalScopeDto::AllAccessible => Ok(Self::AllAccessible),
            RetrievalScopeDto::Object { object_id } => Ok(Self::Object { object_id }),
            RetrievalScopeDto::Objects { object_ids } => {
                if object_ids.is_empty() {
                    return Err(RetrievalDomainError::EmptyObjectScope);
                }
                let mut seen = HashSet::with_capacity(object_ids.len());
                if object_ids.iter().any(|id| !seen.insert(*id)) {
                    return Err(RetrievalDomainError::DuplicateObjectScope);
                }
                Ok(Self::Objects { object_ids })
            }
        }
    }
}

impl<'de> Deserialize<'de> for RetrievalScope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        RetrievalScopeDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

/// 질문을 수행할 호출자 종류입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalCaller {
    Human,
    LocalAgent,
    RemoteAgent,
    ScheduledJob,
}

/// 검색·context 생성 요청입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RetrievalRequest {
    request_id: RetrievalRequestId,
    caller: RetrievalCaller,
    destination: PolicyDestination,
    query: String,
    scope: RetrievalScope,
    max_evidence: usize,
}

#[derive(Deserialize)]
struct RetrievalRequestDto {
    request_id: RetrievalRequestId,
    caller: RetrievalCaller,
    destination: PolicyDestination,
    query: String,
    scope: RetrievalScope,
    max_evidence: usize,
}

impl TryFrom<RetrievalRequestDto> for RetrievalRequest {
    type Error = RetrievalDomainError;

    fn try_from(value: RetrievalRequestDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.request_id,
            value.caller,
            value.destination,
            value.query,
            value.scope,
            value.max_evidence,
        )
    }
}

impl<'de> Deserialize<'de> for RetrievalRequest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        RetrievalRequestDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl RetrievalRequest {
    /// RAG request의 query, 범위와 evidence budget을 검증합니다.
    ///
    /// # Errors
    ///
    /// query가 비어 있거나 길이를 넘고, scope가 비어 있거나 evidence limit이 범위를
    /// 벗어나면 오류를 반환합니다.
    pub fn try_new(
        request_id: RetrievalRequestId,
        caller: RetrievalCaller,
        destination: PolicyDestination,
        query: String,
        scope: RetrievalScope,
        max_evidence: usize,
    ) -> Result<Self, RetrievalDomainError> {
        validate_text("retrieval query", &query, MAX_QUERY_CHARS)?;
        if max_evidence == 0 || max_evidence > MAX_EVIDENCE_ITEMS {
            return Err(RetrievalDomainError::InvalidEvidenceLimit(max_evidence));
        }
        if let RetrievalScope::Objects { object_ids } = &scope {
            if object_ids.is_empty() {
                return Err(RetrievalDomainError::EmptyObjectScope);
            }
        }
        Ok(Self {
            request_id,
            caller,
            destination,
            query,
            scope,
            max_evidence,
        })
    }

    #[must_use]
    pub const fn request_id(&self) -> RetrievalRequestId {
        self.request_id
    }

    #[must_use]
    pub const fn caller(&self) -> RetrievalCaller {
        self.caller
    }

    #[must_use]
    pub const fn destination(&self) -> PolicyDestination {
        self.destination
    }

    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    #[must_use]
    pub const fn scope(&self) -> &RetrievalScope {
        &self.scope
    }

    #[must_use]
    pub const fn max_evidence(&self) -> usize {
        self.max_evidence
    }
}

/// evidence의 출처 위치입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvidenceLocation {
    ObjectMetadata {
        field: String,
    },
    Artifact {
        artifact_id: ArtifactId,
    },
    ArtifactRange {
        artifact_id: ArtifactId,
        start: u64,
        end: u64,
    },
    NoteSpan {
        start_byte: u64,
        end_byte: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum EvidenceLocationDto {
    ObjectMetadata {
        field: String,
    },
    Artifact {
        artifact_id: ArtifactId,
    },
    ArtifactRange {
        artifact_id: ArtifactId,
        start: u64,
        end: u64,
    },
    NoteSpan {
        start_byte: u64,
        end_byte: u64,
    },
}

impl TryFrom<EvidenceLocationDto> for EvidenceLocation {
    type Error = RetrievalDomainError;

    fn try_from(value: EvidenceLocationDto) -> Result<Self, Self::Error> {
        let location = match value {
            EvidenceLocationDto::ObjectMetadata { field } => {
                validate_text("evidence metadata field", &field, 128)?;
                Self::ObjectMetadata { field }
            }
            EvidenceLocationDto::Artifact { artifact_id } => Self::Artifact { artifact_id },
            EvidenceLocationDto::ArtifactRange {
                artifact_id,
                start,
                end,
            } => {
                validate_range(start, end)?;
                Self::ArtifactRange {
                    artifact_id,
                    start,
                    end,
                }
            }
            EvidenceLocationDto::NoteSpan {
                start_byte,
                end_byte,
            } => {
                validate_range(start_byte, end_byte)?;
                Self::NoteSpan {
                    start_byte,
                    end_byte,
                }
            }
        };
        Ok(location)
    }
}

impl EvidenceLocation {
    fn validate(&self) -> Result<(), RetrievalDomainError> {
        match self {
            Self::ObjectMetadata { field } => validate_text("evidence metadata field", field, 128),
            Self::Artifact { .. } => Ok(()),
            Self::ArtifactRange { start, end, .. } => validate_range(*start, *end),
            Self::NoteSpan {
                start_byte,
                end_byte,
            } => validate_range(*start_byte, *end_byte),
        }
    }
}

impl<'de> Deserialize<'de> for EvidenceLocation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        EvidenceLocationDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

/// context 안의 text 또는 media evidence 종류입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Note,
    Transcript,
    SanitizedProjection,
    OriginalMedia,
    Metadata,
}

/// 검색 결과 하나를 원본 위치와 함께 표현합니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EvidenceRef {
    evidence_id: EvidenceId,
    object_id: ObjectId,
    kind: EvidenceKind,
    location: EvidenceLocation,
    excerpt: Option<String>,
    relevance_basis_points: u16,
    finding_ids: Vec<FindingId>,
}

#[derive(Deserialize)]
struct EvidenceRefDto {
    evidence_id: EvidenceId,
    object_id: ObjectId,
    kind: EvidenceKind,
    location: EvidenceLocation,
    excerpt: Option<String>,
    relevance_basis_points: u16,
    finding_ids: Vec<FindingId>,
}

impl TryFrom<EvidenceRefDto> for EvidenceRef {
    type Error = RetrievalDomainError;

    fn try_from(value: EvidenceRefDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.evidence_id,
            value.object_id,
            value.kind,
            value.location,
            value.excerpt,
            value.relevance_basis_points,
            value.finding_ids,
        )
    }
}

impl<'de> Deserialize<'de> for EvidenceRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        EvidenceRefDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl EvidenceRef {
    /// evidence excerpt와 민감정보 근거를 검증합니다.
    ///
    /// # Errors
    ///
    /// relevance가 10000 basis points를 넘거나, span·excerpt·finding ID가 잘못되면
    /// 오류를 반환합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        evidence_id: EvidenceId,
        object_id: ObjectId,
        kind: EvidenceKind,
        location: EvidenceLocation,
        excerpt: Option<String>,
        relevance_basis_points: u16,
        finding_ids: Vec<FindingId>,
    ) -> Result<Self, RetrievalDomainError> {
        location.validate()?;
        if relevance_basis_points > 10_000 {
            return Err(RetrievalDomainError::InvalidRelevance(
                relevance_basis_points,
            ));
        }
        if let Some(excerpt) = &excerpt {
            if excerpt.chars().count() > MAX_CONTEXT_CHARS {
                return Err(RetrievalDomainError::ContextTooLarge {
                    observed: excerpt.chars().count(),
                    maximum: MAX_CONTEXT_CHARS,
                });
            }
        }
        let mut seen = HashSet::with_capacity(finding_ids.len());
        if finding_ids.iter().any(|id| !seen.insert(*id)) {
            return Err(RetrievalDomainError::DuplicateFindingId);
        }
        Ok(Self {
            evidence_id,
            object_id,
            kind,
            location,
            excerpt,
            relevance_basis_points,
            finding_ids,
        })
    }

    #[must_use]
    pub const fn evidence_id(&self) -> EvidenceId {
        self.evidence_id
    }

    #[must_use]
    pub const fn object_id(&self) -> ObjectId {
        self.object_id
    }

    #[must_use]
    pub const fn kind(&self) -> EvidenceKind {
        self.kind
    }

    #[must_use]
    pub const fn location(&self) -> &EvidenceLocation {
        &self.location
    }

    #[must_use]
    pub fn excerpt(&self) -> Option<&str> {
        self.excerpt.as_deref()
    }

    #[must_use]
    pub const fn relevance_basis_points(&self) -> u16 {
        self.relevance_basis_points
    }

    #[must_use]
    pub fn finding_ids(&self) -> &[FindingId] {
        &self.finding_ids
    }

    /// 동일한 evidence identity와 provenance를 유지하면서 context excerpt만 교체합니다.
    ///
    /// 원본 excerpt를 민감정보가 제거된 projection으로 바꿀 때 사용합니다. evidence ID,
    /// object 위치와 finding 근거를 새로 받지 않으므로 masking 단계에서 provenance가
    /// 실수로 끊기는 것을 방지합니다.
    ///
    /// # Errors
    ///
    /// 새 excerpt가 기존 `EvidenceRef` 규칙을 위반하면 [`RetrievalDomainError`]를
    /// 반환합니다.
    pub fn with_excerpt(&self, excerpt: Option<String>) -> Result<Self, RetrievalDomainError> {
        Self::try_new(
            self.evidence_id,
            self.object_id,
            self.kind,
            self.location.clone(),
            excerpt,
            self.relevance_basis_points,
            self.finding_ids.clone(),
        )
    }
}

/// policy 적용 뒤 모델에 전달할 context 묶음입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ContextPack {
    request_id: RetrievalRequestId,
    destination: PolicyDestination,
    evidence: Vec<EvidenceRef>,
    text: String,
    redacted_finding_ids: Vec<FindingId>,
}

#[derive(Deserialize)]
struct ContextPackDto {
    request_id: RetrievalRequestId,
    destination: PolicyDestination,
    evidence: Vec<EvidenceRef>,
    text: String,
    redacted_finding_ids: Vec<FindingId>,
}

impl TryFrom<ContextPackDto> for ContextPack {
    type Error = RetrievalDomainError;

    fn try_from(value: ContextPackDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.request_id,
            value.destination,
            value.evidence,
            value.text,
            value.redacted_finding_ids,
        )
    }
}

impl<'de> Deserialize<'de> for ContextPack {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ContextPackDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl ContextPack {
    /// evidence와 최종 text context를 검증합니다.
    ///
    /// # Errors
    ///
    /// evidence가 budget을 넘거나 context가 비어 있거나 너무 크고, finding ID가 중복되면
    /// 오류를 반환합니다.
    pub fn try_new(
        request_id: RetrievalRequestId,
        destination: PolicyDestination,
        evidence: Vec<EvidenceRef>,
        text: String,
        redacted_finding_ids: Vec<FindingId>,
    ) -> Result<Self, RetrievalDomainError> {
        if evidence.is_empty() {
            return Err(RetrievalDomainError::EmptyEvidence);
        }
        if evidence.len() > MAX_EVIDENCE_ITEMS {
            return Err(RetrievalDomainError::TooManyEvidence(evidence.len()));
        }
        if text.trim().is_empty() {
            return Err(RetrievalDomainError::EmptyContext);
        }
        let text_chars = text.chars().count();
        if text_chars > MAX_CONTEXT_CHARS {
            return Err(RetrievalDomainError::ContextTooLarge {
                observed: text_chars,
                maximum: MAX_CONTEXT_CHARS,
            });
        }
        let mut evidence_ids = HashSet::with_capacity(evidence.len());
        if evidence
            .iter()
            .any(|item| !evidence_ids.insert(item.evidence_id()))
        {
            return Err(RetrievalDomainError::DuplicateEvidenceId);
        }
        let mut finding_ids = HashSet::with_capacity(redacted_finding_ids.len());
        if redacted_finding_ids
            .iter()
            .any(|finding_id| !finding_ids.insert(*finding_id))
        {
            return Err(RetrievalDomainError::DuplicateFindingId);
        }
        Ok(Self {
            request_id,
            destination,
            evidence,
            text,
            redacted_finding_ids,
        })
    }

    #[must_use]
    pub const fn request_id(&self) -> RetrievalRequestId {
        self.request_id
    }

    #[must_use]
    pub const fn destination(&self) -> PolicyDestination {
        self.destination
    }

    #[must_use]
    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn redacted_finding_ids(&self) -> &[FindingId] {
        &self.redacted_finding_ids
    }
}

fn validate_range(start: u64, end: u64) -> Result<(), RetrievalDomainError> {
    if start >= end {
        return Err(RetrievalDomainError::InvalidRange { start, end });
    }
    Ok(())
}

fn validate_text(
    field: &'static str,
    value: &str,
    maximum: usize,
) -> Result<(), RetrievalDomainError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(RetrievalDomainError::InvalidText {
            field,
            value: value.to_owned(),
        });
    }
    let actual = value.chars().count();
    if actual > maximum {
        return Err(RetrievalDomainError::TextTooLong {
            field,
            actual,
            maximum,
        });
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RetrievalDomainError {
    #[error("retrieval query scope must include at least one object")]
    EmptyObjectScope,
    #[error("retrieval object scope contains duplicate object ids")]
    DuplicateObjectScope,
    #[error("invalid {field}: {value:?}")]
    InvalidText { field: &'static str, value: String },
    #[error("{field} has {actual} characters; maximum is {maximum}")]
    TextTooLong {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
    #[error("evidence limit must be between 1 and 64: {0}")]
    InvalidEvidenceLimit(usize),
    #[error("evidence range must have start less than end: {start}..{end}")]
    InvalidRange { start: u64, end: u64 },
    #[error("evidence relevance must be between 0 and 10000 basis points: {0}")]
    InvalidRelevance(u16),
    #[error("context is too large: observed {observed} characters, maximum is {maximum}")]
    ContextTooLarge { observed: usize, maximum: usize },
    #[error("evidence finding ids contain duplicates")]
    DuplicateFindingId,
    #[error("context pack must include at least one evidence item")]
    EmptyEvidence,
    #[error("context pack contains too many evidence items: {0}")]
    TooManyEvidence(usize),
    #[error("context pack text must not be empty")]
    EmptyContext,
    #[error("context pack evidence ids contain duplicates")]
    DuplicateEvidenceId,
}

#[cfg(test)]
mod tests {
    use serde_json::{from_str, to_string};

    use super::{
        ContextPack, EvidenceKind, EvidenceLocation, EvidenceRef, RetrievalCaller,
        RetrievalDomainError, RetrievalRequest, RetrievalScope,
    };
    use crate::domain::{
        knowledge_object::identity::{EvidenceId, FindingId, ObjectId, RetrievalRequestId},
        security::PolicyDestination,
    };

    fn request() -> RetrievalRequest {
        RetrievalRequest::try_new(
            RetrievalRequestId::generate(),
            RetrievalCaller::Human,
            PolicyDestination::LocalModel,
            "고객 회의 결정 사항".to_owned(),
            RetrievalScope::AllAccessible,
            8,
        )
        .expect("request")
    }

    fn evidence(object_id: ObjectId) -> EvidenceRef {
        EvidenceRef::try_new(
            EvidenceId::generate(),
            object_id,
            EvidenceKind::Transcript,
            EvidenceLocation::ArtifactRange {
                artifact_id: crate::domain::knowledge_object::identity::ArtifactId::generate(),
                start: 1_000,
                end: 2_000,
            },
            Some("결정 사항은 다음 주에 배포한다.".to_owned()),
            9_800,
            vec![FindingId::generate()],
        )
        .expect("evidence")
    }

    #[test]
    fn request_and_context_round_trip() {
        let request = request();
        let restored = from_str::<RetrievalRequest>(&to_string(&request).expect("serialize"))
            .expect("deserialize");
        assert_eq!(restored, request);

        let context = ContextPack::try_new(
            request.request_id(),
            request.destination(),
            vec![evidence(ObjectId::generate())],
            "결정 사항은 다음 주에 배포한다.".to_owned(),
            Vec::new(),
        )
        .expect("context");
        let restored = from_str::<ContextPack>(&to_string(&context).expect("serialize context"))
            .expect("deserialize context");
        assert_eq!(restored, context);
    }

    #[test]
    fn request_rejects_empty_scope_query_and_invalid_limit() {
        assert!(matches!(
            RetrievalScope::try_from(super::RetrievalScopeDto::Objects {
                object_ids: Vec::new()
            }),
            Err(RetrievalDomainError::EmptyObjectScope)
        ));
        assert!(matches!(
            RetrievalRequest::try_new(
                RetrievalRequestId::generate(),
                RetrievalCaller::Human,
                PolicyDestination::LocalSearch,
                " ".to_owned(),
                RetrievalScope::AllAccessible,
                1,
            ),
            Err(RetrievalDomainError::InvalidText { .. })
        ));
        assert!(matches!(
            RetrievalRequest::try_new(
                RetrievalRequestId::generate(),
                RetrievalCaller::Human,
                PolicyDestination::LocalSearch,
                "query".to_owned(),
                RetrievalScope::AllAccessible,
                0,
            ),
            Err(RetrievalDomainError::InvalidEvidenceLimit(0))
        ));
    }

    #[test]
    fn evidence_rejects_invalid_ranges_and_relevance() {
        let object_id = ObjectId::generate();
        assert!(matches!(
            EvidenceRef::try_new(
                EvidenceId::generate(),
                object_id,
                EvidenceKind::Note,
                EvidenceLocation::NoteSpan {
                    start_byte: 20,
                    end_byte: 20
                },
                None,
                1,
                Vec::new(),
            ),
            Err(RetrievalDomainError::InvalidRange { .. })
        ));
        assert!(matches!(
            EvidenceRef::try_new(
                EvidenceId::generate(),
                object_id,
                EvidenceKind::Note,
                EvidenceLocation::Artifact {
                    artifact_id: crate::domain::knowledge_object::identity::ArtifactId::generate()
                },
                None,
                10_001,
                Vec::new(),
            ),
            Err(RetrievalDomainError::InvalidRelevance(10_001))
        ));
    }

    #[test]
    fn context_requires_evidence_and_unique_ids() {
        let request = request();
        assert!(matches!(
            ContextPack::try_new(
                request.request_id(),
                request.destination(),
                Vec::new(),
                "context".to_owned(),
                Vec::new(),
            ),
            Err(RetrievalDomainError::EmptyEvidence)
        ));
        let duplicate = evidence(ObjectId::generate());
        let duplicate_id = duplicate.evidence_id();
        let duplicate = EvidenceRef::try_new(
            duplicate_id,
            ObjectId::generate(),
            EvidenceKind::Note,
            EvidenceLocation::Artifact {
                artifact_id: crate::domain::knowledge_object::identity::ArtifactId::generate(),
            },
            Some("second".to_owned()),
            1,
            Vec::new(),
        )
        .expect("duplicate evidence");
        assert!(matches!(
            ContextPack::try_new(
                request.request_id(),
                request.destination(),
                vec![duplicate.clone(), duplicate],
                "context".to_owned(),
                Vec::new(),
            ),
            Err(RetrievalDomainError::DuplicateEvidenceId)
        ));
    }
}
