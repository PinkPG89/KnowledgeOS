use std::{collections::HashSet, fmt};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use thiserror::Error;

use crate::domain::knowledge_object::{
    identity::{ArtifactId, FindingId, ObjectId, ReviewItemId},
    manifest::Timestamp,
};

const MAX_DETECTOR_ID_CHARS: usize = 128;
const MAX_POLICY_VERSION_CHARS: usize = 64;
const MAX_REVIEW_NOTE_CHARS: usize = 512;

/// 민감정보가 노출될 수 있는 데이터의 위험 등급입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLevel {
    Normal,
    Confidential,
    PersonalData,
    Credential,
}

/// detector가 발견한 민감정보의 의미적 종류입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    Credential,
    PersonalData,
    FinancialData,
    HealthData,
    ConfidentialContent,
    Other,
}

/// finding을 생성한 신뢰 경로입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionMethod {
    Rule,
    LocalClassifier,
    UserReported,
    ImportedMetadata,
}

/// 바이트 단위로 표현한 원본 내 구간입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ByteSpan {
    start: u64,
    end: u64,
}

#[derive(Deserialize)]
struct ByteSpanDto {
    start: u64,
    end: u64,
}

impl TryFrom<ByteSpanDto> for ByteSpan {
    type Error = SecurityDomainError;

    fn try_from(value: ByteSpanDto) -> Result<Self, Self::Error> {
        Self::try_new(value.start, value.end)
    }
}

impl<'de> Deserialize<'de> for ByteSpan {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ByteSpanDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl ByteSpan {
    /// 끝을 포함하지 않는 `[start, end)` 구간을 검증합니다.
    ///
    /// # Errors
    ///
    /// start가 end보다 크거나 같으면 오류를 반환합니다.
    pub fn try_new(start: u64, end: u64) -> Result<Self, SecurityDomainError> {
        if start >= end {
            return Err(SecurityDomainError::InvalidSpan { start, end });
        }
        Ok(Self { start, end })
    }

    #[must_use]
    pub const fn start(&self) -> u64 {
        self.start
    }

    #[must_use]
    pub const fn end(&self) -> u64 {
        self.end
    }
}

/// 원본 artifact 또는 object metadata 안에서 finding이 위치한 곳입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingLocation {
    Artifact {
        artifact_id: ArtifactId,
    },
    ArtifactSpan {
        artifact_id: ArtifactId,
        span: ByteSpan,
    },
    MetadataField {
        field: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FindingLocationDto {
    Artifact {
        artifact_id: ArtifactId,
    },
    ArtifactSpan {
        artifact_id: ArtifactId,
        span: ByteSpan,
    },
    MetadataField {
        field: String,
    },
}

impl TryFrom<FindingLocationDto> for FindingLocation {
    type Error = SecurityDomainError;

    fn try_from(value: FindingLocationDto) -> Result<Self, Self::Error> {
        let location = match value {
            FindingLocationDto::Artifact { artifact_id } => Self::Artifact { artifact_id },
            FindingLocationDto::ArtifactSpan { artifact_id, span } => {
                Self::ArtifactSpan { artifact_id, span }
            }
            FindingLocationDto::MetadataField { field } => Self::MetadataField { field },
        };
        location.validate()?;
        Ok(location)
    }
}

impl<'de> Deserialize<'de> for FindingLocation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        FindingLocationDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl FindingLocation {
    fn validate(&self) -> Result<(), SecurityDomainError> {
        if let Self::MetadataField { field } = self {
            validate_text("metadata field", field, MAX_DETECTOR_ID_CHARS)?;
        }
        Ok(())
    }
}

/// 0부터 100까지의 detector confidence입니다.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Confidence(u8);

impl Confidence {
    /// 백분율 정수를 검증합니다.
    ///
    /// # Errors
    ///
    /// 100보다 크면 오류를 반환합니다.
    pub const fn try_new(value: u8) -> Result<Self, SecurityDomainError> {
        if value > 100 {
            return Err(SecurityDomainError::InvalidConfidence(value));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn value(&self) -> u8 {
        self.0
    }
}

impl Serialize for Confidence {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for Confidence {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = u8::deserialize(deserializer)?;
        Self::try_new(value).map_err(de::Error::custom)
    }
}

/// 자동 탐지 또는 사용자의 보고로 생성된 민감정보 finding입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SensitivityFinding {
    finding_id: FindingId,
    object_id: ObjectId,
    location: FindingLocation,
    level: SensitivityLevel,
    kind: FindingKind,
    method: DetectionMethod,
    confidence: Confidence,
    detector_id: String,
    detected_at: Timestamp,
}

#[derive(Deserialize)]
struct SensitivityFindingDto {
    finding_id: FindingId,
    object_id: ObjectId,
    location: FindingLocation,
    level: SensitivityLevel,
    kind: FindingKind,
    method: DetectionMethod,
    confidence: Confidence,
    detector_id: String,
    detected_at: Timestamp,
}

impl TryFrom<SensitivityFindingDto> for SensitivityFinding {
    type Error = SecurityDomainError;

    fn try_from(value: SensitivityFindingDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.finding_id,
            value.object_id,
            value.location,
            value.level,
            value.kind,
            value.method,
            value.confidence,
            value.detector_id,
            value.detected_at,
        )
    }
}

impl<'de> Deserialize<'de> for SensitivityFinding {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        SensitivityFindingDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl SensitivityFinding {
    /// 저장·전송 정책에서 사용할 finding을 검증합니다.
    ///
    /// # Errors
    ///
    /// detector 식별자나 위치가 유효하지 않으면 오류를 반환합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        finding_id: FindingId,
        object_id: ObjectId,
        location: FindingLocation,
        level: SensitivityLevel,
        kind: FindingKind,
        method: DetectionMethod,
        confidence: Confidence,
        detector_id: String,
        detected_at: Timestamp,
    ) -> Result<Self, SecurityDomainError> {
        validate_text("detector id", &detector_id, MAX_DETECTOR_ID_CHARS)?;
        location.validate()?;
        Ok(Self {
            finding_id,
            object_id,
            location,
            level,
            kind,
            method,
            confidence,
            detector_id,
            detected_at,
        })
    }

    #[must_use]
    pub const fn finding_id(&self) -> FindingId {
        self.finding_id
    }

    #[must_use]
    pub const fn object_id(&self) -> ObjectId {
        self.object_id
    }

    #[must_use]
    pub const fn location(&self) -> &FindingLocation {
        &self.location
    }

    #[must_use]
    pub const fn level(&self) -> SensitivityLevel {
        self.level
    }

    #[must_use]
    pub const fn kind(&self) -> FindingKind {
        self.kind
    }

    #[must_use]
    pub const fn method(&self) -> DetectionMethod {
        self.method
    }

    #[must_use]
    pub const fn confidence(&self) -> Confidence {
        self.confidence
    }

    #[must_use]
    pub fn detector_id(&self) -> &str {
        &self.detector_id
    }

    #[must_use]
    pub const fn detected_at(&self) -> Timestamp {
        self.detected_at
    }
}

/// 검색·local model·remote model·공유 destination별 허용 동작입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDestination {
    LocalSearch,
    LocalModel,
    RemoteModel,
    Share,
    Export,
}

/// 정책이 선택한 실제 동작입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyAction {
    Allow,
    Mask,
    RequireApproval,
    Deny,
}

/// 특정 destination에 대한 immutable policy decision입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PolicyDecision {
    destination: PolicyDestination,
    action: PolicyAction,
    finding_ids: Vec<FindingId>,
    policy_version: String,
}

/// 저장 직후와 model egress 직전에 공통으로 적용하는 최소 로컬 policy engine입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefaultPolicyEngine {
    policy_version: String,
}

impl DefaultPolicyEngine {
    /// immutable policy version을 가진 기본 정책 engine을 생성합니다.
    ///
    /// # Errors
    ///
    /// version이 비어 있거나 제한을 넘으면 오류를 반환합니다.
    pub fn new(policy_version: String) -> Result<Self, SecurityDomainError> {
        validate_text("policy version", &policy_version, MAX_POLICY_VERSION_CHARS)?;
        Ok(Self { policy_version })
    }

    /// destination과 finding 목록으로 최소 안전 정책을 결정합니다.
    ///
    /// `Credential`은 remote model·share·export에서 거부하고 local model에서는 masking을
    /// 요구합니다. `PersonalData`와 `Confidential`은 외부 destination에서 승인을 요구합니다.
    ///
    /// # Errors
    ///
    /// finding ID가 중복되거나 policy version이 유효하지 않으면 오류를 반환합니다.
    pub fn evaluate(
        &self,
        destination: PolicyDestination,
        findings: &[SensitivityFinding],
    ) -> Result<PolicyDecision, SecurityDomainError> {
        let relevant = |predicate: &dyn Fn(&SensitivityFinding) -> bool| {
            findings
                .iter()
                .filter(|finding| predicate(finding))
                .map(SensitivityFinding::finding_id)
                .collect::<Vec<_>>()
        };
        let (action, finding_ids) = match destination {
            PolicyDestination::LocalSearch => (PolicyAction::Allow, Vec::new()),
            PolicyDestination::LocalModel => {
                let ids = relevant(&|finding| {
                    finding.level() == SensitivityLevel::Credential
                        || finding.kind() == FindingKind::Credential
                });
                if ids.is_empty() {
                    (PolicyAction::Allow, ids)
                } else {
                    (PolicyAction::Mask, ids)
                }
            }
            PolicyDestination::RemoteModel
            | PolicyDestination::Share
            | PolicyDestination::Export => {
                let credential_ids = relevant(&|finding| {
                    finding.level() == SensitivityLevel::Credential
                        || finding.kind() == FindingKind::Credential
                });
                if credential_ids.is_empty() {
                    let approval_ids = relevant(&|finding| {
                        matches!(
                            finding.level(),
                            SensitivityLevel::Confidential | SensitivityLevel::PersonalData
                        ) || matches!(
                            finding.kind(),
                            FindingKind::PersonalData
                                | FindingKind::FinancialData
                                | FindingKind::HealthData
                                | FindingKind::ConfidentialContent
                        )
                    });
                    if approval_ids.is_empty() {
                        (PolicyAction::Allow, approval_ids)
                    } else {
                        (PolicyAction::RequireApproval, approval_ids)
                    }
                } else {
                    (PolicyAction::Deny, credential_ids)
                }
            }
        };
        PolicyDecision::try_new(
            destination,
            action,
            finding_ids,
            self.policy_version.clone(),
        )
    }

    #[must_use]
    pub fn policy_version(&self) -> &str {
        &self.policy_version
    }
}

#[derive(Deserialize)]
struct PolicyDecisionDto {
    destination: PolicyDestination,
    action: PolicyAction,
    finding_ids: Vec<FindingId>,
    policy_version: String,
}

impl TryFrom<PolicyDecisionDto> for PolicyDecision {
    type Error = SecurityDomainError;

    fn try_from(value: PolicyDecisionDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.destination,
            value.action,
            value.finding_ids,
            value.policy_version,
        )
    }
}

impl<'de> Deserialize<'de> for PolicyDecision {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        PolicyDecisionDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl PolicyDecision {
    /// decision과 근거 finding 목록을 검증합니다.
    ///
    /// # Errors
    ///
    /// policy version이 비어 있거나 finding ID가 중복되면 오류를 반환합니다.
    pub fn try_new(
        destination: PolicyDestination,
        action: PolicyAction,
        finding_ids: Vec<FindingId>,
        policy_version: String,
    ) -> Result<Self, SecurityDomainError> {
        validate_text("policy version", &policy_version, MAX_POLICY_VERSION_CHARS)?;
        let mut seen = HashSet::with_capacity(finding_ids.len());
        for finding_id in &finding_ids {
            if !seen.insert(*finding_id) {
                return Err(SecurityDomainError::DuplicateFindingId(
                    finding_id.to_string(),
                ));
            }
        }
        Ok(Self {
            destination,
            action,
            finding_ids,
            policy_version,
        })
    }

    #[must_use]
    pub const fn destination(&self) -> PolicyDestination {
        self.destination
    }

    #[must_use]
    pub const fn action(&self) -> PolicyAction {
        self.action
    }

    #[must_use]
    pub fn finding_ids(&self) -> &[FindingId] {
        &self.finding_ids
    }

    #[must_use]
    pub fn policy_version(&self) -> &str {
        &self.policy_version
    }
}

/// 사용자에게 승인을 요청할 수 있는 안전한 작업입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    KeepLocalOnly,
    CreateSanitizedProjection,
    AllowExternalTransfer,
    MoveToSecretManager,
    MarkFalsePositive,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    Approved,
    Rejected,
    Dismissed,
}

/// 자동 탐지 결과를 파괴적 변경 없이 사용자에게 전달하는 review queue 항목입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewItem {
    review_id: ReviewItemId,
    object_id: ObjectId,
    finding_ids: Vec<FindingId>,
    proposed_action: ReviewAction,
    status: ReviewStatus,
    created_at: Timestamp,
    decided_at: Option<Timestamp>,
    decision_note: Option<String>,
}

#[derive(Deserialize)]
struct ReviewItemDto {
    review_id: ReviewItemId,
    object_id: ObjectId,
    finding_ids: Vec<FindingId>,
    proposed_action: ReviewAction,
    status: ReviewStatus,
    created_at: Timestamp,
    decided_at: Option<Timestamp>,
    decision_note: Option<String>,
}

impl TryFrom<ReviewItemDto> for ReviewItem {
    type Error = SecurityDomainError;

    fn try_from(value: ReviewItemDto) -> Result<Self, Self::Error> {
        let mut item = Self::try_new(
            value.review_id,
            value.object_id,
            value.finding_ids,
            value.proposed_action,
            value.created_at,
        )?;
        match (value.status, value.decided_at, value.decision_note) {
            (ReviewStatus::Pending, None, None) => Ok(item),
            (ReviewStatus::Pending, _, _) => Err(SecurityDomainError::PendingReviewHasDecision),
            (status, Some(decided_at), note) => {
                item.decide(status, decided_at, note)?;
                Ok(item)
            }
            (_, None, _) => Err(SecurityDomainError::DecidedReviewMissingTimestamp),
        }
    }
}

impl<'de> Deserialize<'de> for ReviewItem {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ReviewItemDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl ReviewItem {
    /// 하나 이상의 finding을 묶은 pending review를 생성합니다.
    ///
    /// # Errors
    ///
    /// finding 목록이 비어 있거나 중복되고, note가 제한을 넘으면 오류를 반환합니다.
    pub fn try_new(
        review_id: ReviewItemId,
        object_id: ObjectId,
        finding_ids: Vec<FindingId>,
        proposed_action: ReviewAction,
        created_at: Timestamp,
    ) -> Result<Self, SecurityDomainError> {
        validate_finding_ids(&finding_ids)?;
        Ok(Self {
            review_id,
            object_id,
            finding_ids,
            proposed_action,
            status: ReviewStatus::Pending,
            created_at,
            decided_at: None,
            decision_note: None,
        })
    }

    /// pending 항목을 승인합니다.
    ///
    /// # Errors
    ///
    /// 이미 결정된 항목이면 오류를 반환합니다.
    pub fn approve(
        &mut self,
        decided_at: Timestamp,
        note: Option<String>,
    ) -> Result<(), SecurityDomainError> {
        self.decide(ReviewStatus::Approved, decided_at, note)
    }

    /// pending 항목을 거부합니다.
    ///
    /// # Errors
    ///
    /// 이미 결정된 항목이거나 note가 제한을 넘으면 오류를 반환합니다.
    pub fn reject(
        &mut self,
        decided_at: Timestamp,
        note: Option<String>,
    ) -> Result<(), SecurityDomainError> {
        self.decide(ReviewStatus::Rejected, decided_at, note)
    }

    /// pending 항목을 dismiss합니다. 원본을 수정하지 않는다는 의미입니다.
    ///
    /// # Errors
    ///
    /// 이미 결정된 항목이거나 note가 제한을 넘으면 오류를 반환합니다.
    pub fn dismiss(
        &mut self,
        decided_at: Timestamp,
        note: Option<String>,
    ) -> Result<(), SecurityDomainError> {
        self.decide(ReviewStatus::Dismissed, decided_at, note)
    }

    fn decide(
        &mut self,
        status: ReviewStatus,
        decided_at: Timestamp,
        note: Option<String>,
    ) -> Result<(), SecurityDomainError> {
        if self.status != ReviewStatus::Pending {
            return Err(SecurityDomainError::ReviewAlreadyDecided(
                self.review_id.to_string(),
            ));
        }
        if let Some(note) = &note {
            validate_text("review decision note", note, MAX_REVIEW_NOTE_CHARS)?;
        }
        self.status = status;
        self.decided_at = Some(decided_at);
        self.decision_note = note;
        Ok(())
    }

    #[must_use]
    pub const fn review_id(&self) -> ReviewItemId {
        self.review_id
    }

    #[must_use]
    pub const fn object_id(&self) -> ObjectId {
        self.object_id
    }

    #[must_use]
    pub fn finding_ids(&self) -> &[FindingId] {
        &self.finding_ids
    }

    #[must_use]
    pub const fn proposed_action(&self) -> ReviewAction {
        self.proposed_action
    }

    #[must_use]
    pub const fn status(&self) -> ReviewStatus {
        self.status
    }

    #[must_use]
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub const fn decided_at(&self) -> Option<Timestamp> {
        self.decided_at
    }

    #[must_use]
    pub fn decision_note(&self) -> Option<&str> {
        self.decision_note.as_deref()
    }
}

fn validate_finding_ids(finding_ids: &[FindingId]) -> Result<(), SecurityDomainError> {
    if finding_ids.is_empty() {
        return Err(SecurityDomainError::EmptyFindingIds);
    }
    let mut seen = HashSet::with_capacity(finding_ids.len());
    for finding_id in finding_ids {
        if !seen.insert(*finding_id) {
            return Err(SecurityDomainError::DuplicateFindingId(
                finding_id.to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_text(
    field: &'static str,
    value: &str,
    maximum: usize,
) -> Result<(), SecurityDomainError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(SecurityDomainError::InvalidText {
            field,
            value: value.to_owned(),
        });
    }
    let actual = value.chars().count();
    if actual > maximum {
        return Err(SecurityDomainError::TextTooLong {
            field,
            actual,
            maximum,
        });
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum SecurityDomainError {
    #[error("invalid byte span: start {start} must be less than end {end}")]
    InvalidSpan { start: u64, end: u64 },
    #[error("confidence must be between 0 and 100: {0}")]
    InvalidConfidence(u8),
    #[error("invalid {field}: {value:?}")]
    InvalidText { field: &'static str, value: String },
    #[error("{field} has {actual} characters; maximum is {maximum}")]
    TextTooLong {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
    #[error("duplicate finding id: {0}")]
    DuplicateFindingId(String),
    #[error("review item must reference at least one finding")]
    EmptyFindingIds,
    #[error("review item is already decided: {0}")]
    ReviewAlreadyDecided(String),
    #[error("pending review must not contain a decision timestamp or note")]
    PendingReviewHasDecision,
    #[error("decided review must contain a decision timestamp")]
    DecidedReviewMissingTimestamp,
}

impl fmt::Display for Confidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use serde_json::{from_str, to_string};

    use super::{
        ByteSpan, Confidence, DefaultPolicyEngine, DetectionMethod, FindingKind, FindingLocation,
        PolicyAction, PolicyDecision, PolicyDestination, ReviewAction, ReviewItem, ReviewStatus,
        SecurityDomainError, SensitivityFinding, SensitivityLevel,
    };
    use crate::domain::knowledge_object::{
        identity::{ArtifactId, FindingId, ObjectId, ReviewItemId},
        manifest::Timestamp,
    };

    fn timestamp() -> Timestamp {
        Timestamp::parse("2026-08-04T12:00:00+09:00").expect("timestamp")
    }

    #[test]
    fn confidence_and_byte_span_enforce_bounds() {
        assert_eq!(Confidence::try_new(100).expect("confidence").value(), 100);
        assert!(matches!(
            Confidence::try_new(101),
            Err(SecurityDomainError::InvalidConfidence(101))
        ));
        assert!(matches!(
            ByteSpan::try_new(8, 8),
            Err(SecurityDomainError::InvalidSpan { start: 8, end: 8 })
        ));
    }

    #[test]
    fn finding_round_trips_and_preserves_location() {
        let finding = SensitivityFinding::try_new(
            FindingId::generate(),
            ObjectId::generate(),
            FindingLocation::ArtifactSpan {
                artifact_id: ArtifactId::generate(),
                span: ByteSpan::try_new(10, 42).expect("span"),
            },
            SensitivityLevel::Credential,
            FindingKind::Credential,
            DetectionMethod::Rule,
            Confidence::try_new(97).expect("confidence"),
            "local-secret-rules-v1".to_owned(),
            timestamp(),
        )
        .expect("finding");
        let restored =
            from_str::<SensitivityFinding>(&to_string(&finding).expect("serialize finding"))
                .expect("deserialize finding");
        assert_eq!(restored, finding);
    }

    #[test]
    fn finding_deserialization_rejects_invalid_confidence_and_location() {
        let value = serde_json::json!({
            "finding_id": FindingId::generate(),
            "object_id": ObjectId::generate(),
            "location": {
                "kind": "artifact_span",
                "artifact_id": ArtifactId::generate(),
                "span": {"start": 10, "end": 20}
            },
            "level": "credential",
            "kind": "credential",
            "method": "rule",
            "confidence": 101,
            "detector_id": "rules",
            "detected_at": timestamp()
        });
        assert!(from_str::<SensitivityFinding>(&value.to_string()).is_err());
    }

    #[test]
    fn policy_decision_rejects_duplicate_reasons() {
        let finding_id = FindingId::generate();
        assert!(matches!(
            PolicyDecision::try_new(
                PolicyDestination::RemoteModel,
                PolicyAction::Deny,
                vec![finding_id, finding_id],
                "policy-v1".to_owned(),
            ),
            Err(SecurityDomainError::DuplicateFindingId(_))
        ));
    }

    #[test]
    fn default_policy_engine_blocks_credentials_and_requires_external_approval() {
        let object_id = ObjectId::generate();
        let credential = SensitivityFinding::try_new(
            FindingId::generate(),
            object_id,
            FindingLocation::MetadataField {
                field: "api_key".to_owned(),
            },
            SensitivityLevel::Credential,
            FindingKind::Credential,
            DetectionMethod::Rule,
            Confidence::try_new(100).expect("confidence"),
            "credential-rules-v1".to_owned(),
            timestamp(),
        )
        .expect("credential finding");
        let confidential = SensitivityFinding::try_new(
            FindingId::generate(),
            object_id,
            FindingLocation::MetadataField {
                field: "body".to_owned(),
            },
            SensitivityLevel::Confidential,
            FindingKind::ConfidentialContent,
            DetectionMethod::LocalClassifier,
            Confidence::try_new(88).expect("confidence"),
            "local-classifier-v1".to_owned(),
            timestamp(),
        )
        .expect("confidential finding");
        let engine = DefaultPolicyEngine::new("policy-v1".to_owned()).expect("engine");

        let local = engine
            .evaluate(
                PolicyDestination::LocalModel,
                std::slice::from_ref(&credential),
            )
            .expect("local decision");
        assert_eq!(local.action(), PolicyAction::Mask);
        assert_eq!(local.finding_ids(), &[credential.finding_id()]);

        let remote = engine
            .evaluate(
                PolicyDestination::RemoteModel,
                &[credential.clone(), confidential.clone()],
            )
            .expect("remote decision");
        assert_eq!(remote.action(), PolicyAction::Deny);
        assert_eq!(remote.finding_ids(), &[credential.finding_id()]);

        let approval = engine
            .evaluate(
                PolicyDestination::RemoteModel,
                std::slice::from_ref(&confidential),
            )
            .expect("approval decision");
        assert_eq!(approval.action(), PolicyAction::RequireApproval);
        assert_eq!(approval.finding_ids(), &[confidential.finding_id()]);

        let normal = engine
            .evaluate(PolicyDestination::RemoteModel, &[])
            .expect("normal decision");
        assert_eq!(normal.action(), PolicyAction::Allow);
        assert!(normal.finding_ids().is_empty());
    }

    #[test]
    fn review_item_has_explicit_decision_lifecycle() {
        let review_id = ReviewItemId::generate();
        let mut review = ReviewItem::try_new(
            review_id,
            ObjectId::generate(),
            vec![FindingId::generate()],
            ReviewAction::CreateSanitizedProjection,
            timestamp(),
        )
        .expect("review");
        assert_eq!(review.status(), ReviewStatus::Pending);
        review
            .approve(timestamp(), Some("approved sanitized context".to_owned()))
            .expect("approve");
        assert_eq!(review.status(), ReviewStatus::Approved);
        assert!(matches!(
            review.dismiss(timestamp(), None),
            Err(SecurityDomainError::ReviewAlreadyDecided(id)) if id == review_id.to_string()
        ));
    }

    #[test]
    fn review_item_requires_unique_non_empty_findings() {
        let finding_id = FindingId::generate();
        assert!(matches!(
            ReviewItem::try_new(
                ReviewItemId::generate(),
                ObjectId::generate(),
                Vec::new(),
                ReviewAction::KeepLocalOnly,
                timestamp(),
            ),
            Err(SecurityDomainError::EmptyFindingIds)
        ));
        assert!(matches!(
            ReviewItem::try_new(
                ReviewItemId::generate(),
                ObjectId::generate(),
                vec![finding_id, finding_id],
                ReviewAction::KeepLocalOnly,
                timestamp(),
            ),
            Err(SecurityDomainError::DuplicateFindingId(_))
        ));
    }

    #[test]
    fn finding_ids_require_uuid_v7() {
        assert!(FindingId::from_str("550e8400-e29b-41d4-a716-446655440000").is_err());
    }
}
