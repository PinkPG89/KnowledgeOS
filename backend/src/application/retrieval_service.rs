use std::{collections::HashSet, error::Error as StdError};

use thiserror::Error;

use crate::domain::{
    knowledge_object::identity::{EvidenceId, FindingId, ObjectId},
    retrieval::{ContextPack, EvidenceRef, RetrievalDomainError, RetrievalRequest, RetrievalScope},
    security::{
        DefaultPolicyEngine, PolicyAction, PolicyDecision, SecurityDomainError, SensitivityFinding,
    },
};

const MAX_MASKED_EXCERPT_CHARS: usize = 256 * 1024;

/// local index 또는 selective decrypt adapter가 반환하는 검색 후보입니다.
///
/// `EvidenceRef::excerpt`는 adapter가 접근 정책을 적용한 후보 text이고,
/// `masked_excerpt`는 credential 등의 민감정보를 제거한 별도 projection입니다. 원본
/// 파일을 이 구조체에 넣지 않는 것이 경계의 핵심입니다. Secure Vault adapter는 필요한
/// 순간에만 원본을 복호화하고, 이 타입에는 policy 검사를 통과한 최소 context만 넘깁니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetrievalCandidate {
    evidence: EvidenceRef,
    findings: Vec<SensitivityFinding>,
    masked_excerpt: Option<String>,
}

impl RetrievalCandidate {
    /// evidence와 detector 결과의 object·finding 관계를 검증합니다.
    ///
    /// # Errors
    ///
    /// finding이 다른 object를 가리키거나 evidence에 기록된 finding과 일치하지 않으면
    /// 오류를 반환합니다. masked projection에는 NUL과 과도한 길이를 허용하지 않습니다.
    pub fn try_new(
        evidence: EvidenceRef,
        findings: Vec<SensitivityFinding>,
        masked_excerpt: Option<String>,
    ) -> Result<Self, RetrievalCandidateError> {
        let mut finding_ids = HashSet::with_capacity(findings.len());
        for finding in &findings {
            if finding.object_id() != evidence.object_id() {
                return Err(RetrievalCandidateError::FindingObjectMismatch {
                    evidence_id: evidence.evidence_id(),
                    finding_id: finding.finding_id(),
                    object_id: finding.object_id(),
                });
            }
            if !evidence.finding_ids().contains(&finding.finding_id()) {
                return Err(RetrievalCandidateError::FindingNotAttached {
                    evidence_id: evidence.evidence_id(),
                    finding_id: finding.finding_id(),
                });
            }
            if !finding_ids.insert(finding.finding_id()) {
                return Err(RetrievalCandidateError::DuplicateFinding(
                    finding.finding_id(),
                ));
            }
        }
        if let Some(missing) = evidence
            .finding_ids()
            .iter()
            .find(|finding_id| !finding_ids.contains(finding_id))
            .copied()
        {
            return Err(RetrievalCandidateError::MissingFinding {
                evidence_id: evidence.evidence_id(),
                finding_id: missing,
            });
        }

        if let Some(masked_excerpt) = &masked_excerpt {
            let length = masked_excerpt.chars().count();
            if length == 0 || length > MAX_MASKED_EXCERPT_CHARS {
                return Err(RetrievalCandidateError::InvalidMaskedExcerptLength {
                    observed: length,
                    maximum: MAX_MASKED_EXCERPT_CHARS,
                });
            }
            if masked_excerpt.contains('\0') {
                return Err(RetrievalCandidateError::MaskedExcerptContainsNul);
            }
        }

        Ok(Self {
            evidence,
            findings,
            masked_excerpt,
        })
    }

    #[must_use]
    pub const fn evidence(&self) -> &EvidenceRef {
        &self.evidence
    }

    #[must_use]
    pub fn findings(&self) -> &[SensitivityFinding] {
        &self.findings
    }

    #[must_use]
    pub fn masked_excerpt(&self) -> Option<&str> {
        self.masked_excerpt.as_deref()
    }
}

/// retrieval source가 지켜야 하는 application port입니다.
///
/// 구현체는 local-only index, Secure Vault의 protected index, 또는 테스트 double이 될 수
/// 있습니다. source는 relevance 순으로 후보를 반환하고, 서비스는 다시 scope·중복·budget을
/// 검증합니다. 이 trait에는 `filesystem path`나 `SQLite` 타입을 노출하지 않습니다.
pub trait RetrievalSource {
    type Error: StdError + Send + Sync + 'static;

    /// 요청에 대한 접근 가능한 후보를 relevance 순으로 반환합니다.
    ///
    /// # Errors
    ///
    /// index 조회나 selective decrypt에 실패하면 구현체의 오류를 반환합니다.
    fn retrieve(&self, request: &RetrievalRequest) -> Result<Vec<RetrievalCandidate>, Self::Error>;
}

/// policy 적용 뒤 모델 또는 사용자에게 반환할 retrieval 결과입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RetrievalOutcome {
    /// policy를 통과한 최소 context입니다.
    Context(ContextPack),
    /// 외부 전송 전 사용자 승인이 필요한 요청입니다. raw evidence는 반환하지 않습니다.
    ApprovalRequired { decision: PolicyDecision },
    /// credential 등으로 인해 요청이 차단되었습니다. raw evidence는 반환하지 않습니다.
    Denied { decision: PolicyDecision },
}

/// source 결과를 policy-aware context로 변환하는 application service입니다.
#[derive(Clone, Debug)]
pub struct GovernedRetrievalService<S> {
    source: S,
    policy: DefaultPolicyEngine,
}

impl<S> GovernedRetrievalService<S> {
    #[must_use]
    pub const fn new(source: S, policy: DefaultPolicyEngine) -> Self {
        Self { source, policy }
    }

    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    #[must_use]
    pub const fn policy(&self) -> &DefaultPolicyEngine {
        &self.policy
    }
}

impl<S> GovernedRetrievalService<S>
where
    S: RetrievalSource,
{
    /// 검색 후보를 scope·민감정보 policy로 재검증하고 context를 조립합니다.
    ///
    /// `Deny`와 `RequireApproval`에서는 evidence와 excerpt를 결과에 넣지 않습니다. local
    /// model에서 credential finding이 있으면 해당 후보가 `masked_excerpt`를 제공할 때만
    /// context를 만들며, masking projection이 없으면 fail closed 합니다.
    ///
    /// # Errors
    ///
    /// source, scope, 중복 evidence, policy, masking 또는 context 조립이 실패하면 오류를
    /// 반환합니다.
    pub fn retrieve(
        &self,
        request: &RetrievalRequest,
    ) -> Result<RetrievalOutcome, RetrievalServiceError<S::Error>> {
        let candidates = self
            .source
            .retrieve(request)
            .map_err(RetrievalServiceError::Source)?;
        let selected = select_candidates(request, candidates)?;
        if selected.is_empty() {
            return Err(RetrievalServiceError::NoEvidence);
        }

        let findings = unique_findings(&selected);
        let decision = self
            .policy
            .evaluate(request.destination(), &findings)
            .map_err(RetrievalServiceError::Policy)?;
        match decision.action() {
            PolicyAction::Deny => Ok(RetrievalOutcome::Denied { decision }),
            PolicyAction::RequireApproval => Ok(RetrievalOutcome::ApprovalRequired { decision }),
            PolicyAction::Allow | PolicyAction::Mask => {
                let context = assemble_context(request, &selected, &decision)?;
                Ok(RetrievalOutcome::Context(context))
            }
        }
    }
}

fn select_candidates<E>(
    request: &RetrievalRequest,
    candidates: Vec<RetrievalCandidate>,
) -> Result<Vec<RetrievalCandidate>, RetrievalServiceError<E>>
where
    E: StdError + Send + Sync + 'static,
{
    let mut seen_evidence = HashSet::with_capacity(candidates.len());
    for candidate in &candidates {
        let evidence = candidate.evidence();
        if !scope_contains(request.scope(), evidence.object_id()) {
            return Err(RetrievalServiceError::ScopeViolation {
                evidence_id: evidence.evidence_id(),
                object_id: evidence.object_id(),
            });
        }
        if !seen_evidence.insert(evidence.evidence_id()) {
            return Err(RetrievalServiceError::DuplicateEvidence(
                evidence.evidence_id(),
            ));
        }
    }
    Ok(candidates
        .into_iter()
        .take(request.max_evidence())
        .collect())
}

fn scope_contains(scope: &RetrievalScope, object_id: ObjectId) -> bool {
    match scope {
        RetrievalScope::AllAccessible => true,
        RetrievalScope::Object {
            object_id: expected,
        } => *expected == object_id,
        RetrievalScope::Objects { object_ids } => object_ids.contains(&object_id),
    }
}

fn unique_findings(candidates: &[RetrievalCandidate]) -> Vec<SensitivityFinding> {
    let mut seen = HashSet::new();
    candidates
        .iter()
        .flat_map(RetrievalCandidate::findings)
        .filter(|finding| seen.insert(finding.finding_id()))
        .cloned()
        .collect()
}

fn assemble_context<E>(
    request: &RetrievalRequest,
    candidates: &[RetrievalCandidate],
    decision: &PolicyDecision,
) -> Result<ContextPack, RetrievalServiceError<E>>
where
    E: StdError + Send + Sync + 'static,
{
    let mask_ids = decision.finding_ids();
    let mut evidence = Vec::new();
    let mut fragments = Vec::new();

    for candidate in candidates {
        let candidate_evidence = candidate.evidence();
        let must_mask = candidate
            .findings()
            .iter()
            .any(|finding| mask_ids.contains(&finding.finding_id()));
        let excerpt =
            if must_mask {
                let masked = candidate.masked_excerpt().ok_or(
                    RetrievalServiceError::MissingMaskedExcerpt(candidate_evidence.evidence_id()),
                )?;
                Some(masked.to_owned())
            } else {
                candidate_evidence.excerpt().map(str::to_owned)
            };
        let Some(excerpt) = excerpt.filter(|value| !value.trim().is_empty()) else {
            continue;
        };

        let safe_evidence = if must_mask {
            candidate_evidence
                .with_excerpt(Some(excerpt.clone()))
                .map_err(RetrievalServiceError::Domain)?
        } else {
            candidate_evidence.clone()
        };
        fragments.push(format!(
            "[object:{} evidence:{}]\n{}",
            safe_evidence.object_id(),
            safe_evidence.evidence_id(),
            excerpt
        ));
        evidence.push(safe_evidence);
    }

    if evidence.is_empty() {
        return Err(RetrievalServiceError::NoTextEvidence);
    }
    ContextPack::try_new(
        request.request_id(),
        request.destination(),
        evidence,
        fragments.join("\n\n"),
        mask_ids.to_vec(),
    )
    .map_err(RetrievalServiceError::Domain)
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RetrievalCandidateError {
    #[error("finding {finding_id} belongs to object {object_id}, not evidence object's object")]
    FindingObjectMismatch {
        evidence_id: EvidenceId,
        finding_id: FindingId,
        object_id: ObjectId,
    },
    #[error("finding {finding_id} is not attached to evidence {evidence_id}")]
    FindingNotAttached {
        evidence_id: EvidenceId,
        finding_id: FindingId,
    },
    #[error("finding {0} is duplicated in a retrieval candidate")]
    DuplicateFinding(FindingId),
    #[error("finding {finding_id} attached to evidence {evidence_id} has no detector result")]
    MissingFinding {
        evidence_id: EvidenceId,
        finding_id: FindingId,
    },
    #[error("masked excerpt has {observed} characters; maximum is {maximum}")]
    InvalidMaskedExcerptLength { observed: usize, maximum: usize },
    #[error("masked excerpt must not contain NUL")]
    MaskedExcerptContainsNul,
}

#[derive(Debug, Error)]
pub enum RetrievalServiceError<E>
where
    E: StdError + Send + Sync + 'static,
{
    #[error("retrieval source failed: {0}")]
    Source(#[source] E),
    #[error(
        "retrieval source returned evidence {evidence_id} outside requested object {object_id}"
    )]
    ScopeViolation {
        evidence_id: EvidenceId,
        object_id: ObjectId,
    },
    #[error("retrieval source returned duplicate evidence {0}")]
    DuplicateEvidence(EvidenceId),
    #[error("retrieval returned no evidence")]
    NoEvidence,
    #[error("retrieval evidence has no text projection")]
    NoTextEvidence,
    #[error("evidence {0} requires a masked projection")]
    MissingMaskedExcerpt(EvidenceId),
    #[error(transparent)]
    Domain(#[from] RetrievalDomainError),
    #[error(transparent)]
    Policy(#[from] SecurityDomainError),
}

#[cfg(test)]
mod tests {
    use thiserror::Error;

    use super::{
        GovernedRetrievalService, RetrievalCandidate, RetrievalCandidateError, RetrievalOutcome,
        RetrievalServiceError, RetrievalSource,
    };
    use crate::domain::{
        knowledge_object::{
            identity::{ArtifactId, EvidenceId, FindingId, ObjectId, RetrievalRequestId},
            manifest::Timestamp,
        },
        retrieval::{
            EvidenceKind, EvidenceLocation, EvidenceRef, RetrievalCaller, RetrievalRequest,
            RetrievalScope,
        },
        security::{
            Confidence, DefaultPolicyEngine, DetectionMethod, FindingKind, FindingLocation,
            PolicyDestination, SensitivityFinding, SensitivityLevel,
        },
    };

    #[derive(Debug, Error)]
    #[error("static source failure")]
    struct StaticSourceError;

    #[derive(Clone, Debug)]
    struct StaticSource {
        candidates: Vec<RetrievalCandidate>,
    }

    impl RetrievalSource for StaticSource {
        type Error = StaticSourceError;

        fn retrieve(
            &self,
            _request: &RetrievalRequest,
        ) -> Result<Vec<RetrievalCandidate>, Self::Error> {
            Ok(self.candidates.clone())
        }
    }

    fn timestamp() -> Timestamp {
        Timestamp::parse("2026-08-04T12:00:00+09:00").expect("timestamp")
    }

    fn request(destination: PolicyDestination, scope: RetrievalScope) -> RetrievalRequest {
        RetrievalRequest::try_new(
            RetrievalRequestId::generate(),
            RetrievalCaller::Human,
            destination,
            "회의 결정".to_owned(),
            scope,
            8,
        )
        .expect("request")
    }

    fn evidence(
        object_id: ObjectId,
        excerpt: Option<&str>,
        finding_ids: Vec<FindingId>,
    ) -> EvidenceRef {
        EvidenceRef::try_new(
            EvidenceId::generate(),
            object_id,
            EvidenceKind::Transcript,
            EvidenceLocation::ArtifactRange {
                artifact_id: ArtifactId::generate(),
                start: 10,
                end: 42,
            },
            excerpt.map(str::to_owned),
            9_500,
            finding_ids,
        )
        .expect("evidence")
    }

    fn credential(object_id: ObjectId) -> SensitivityFinding {
        SensitivityFinding::try_new(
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
        .expect("finding")
    }

    fn confidential(object_id: ObjectId) -> SensitivityFinding {
        SensitivityFinding::try_new(
            FindingId::generate(),
            object_id,
            FindingLocation::MetadataField {
                field: "body".to_owned(),
            },
            SensitivityLevel::Confidential,
            FindingKind::ConfidentialContent,
            DetectionMethod::LocalClassifier,
            Confidence::try_new(90).expect("confidence"),
            "classifier-v1".to_owned(),
            timestamp(),
        )
        .expect("finding")
    }

    fn service(candidates: Vec<RetrievalCandidate>) -> GovernedRetrievalService<StaticSource> {
        GovernedRetrievalService::new(
            StaticSource { candidates },
            DefaultPolicyEngine::new("policy-v1".to_owned()).expect("policy"),
        )
    }

    #[test]
    fn normal_candidate_becomes_provenance_bearing_context() {
        let object_id = ObjectId::generate();
        let candidate = RetrievalCandidate::try_new(
            evidence(object_id, Some("결정 사항: 금요일 배포"), Vec::new()),
            Vec::new(),
            None,
        )
        .expect("candidate");
        let outcome = service(vec![candidate])
            .retrieve(&request(
                PolicyDestination::LocalModel,
                RetrievalScope::Object { object_id },
            ))
            .expect("retrieval");
        let RetrievalOutcome::Context(context) = outcome else {
            panic!("expected context");
        };
        assert!(context.text().contains("결정 사항: 금요일 배포"));
        assert_eq!(context.evidence().len(), 1);
        assert!(context.redacted_finding_ids().is_empty());
    }

    #[test]
    fn local_credential_uses_masked_projection_and_keeps_provenance() {
        let object_id = ObjectId::generate();
        let finding = credential(object_id);
        let candidate = RetrievalCandidate::try_new(
            evidence(
                object_id,
                Some("토큰: sk-live-secret"),
                vec![finding.finding_id()],
            ),
            vec![finding.clone()],
            Some("토큰: [REDACTED]".to_owned()),
        )
        .expect("candidate");
        let outcome = service(vec![candidate])
            .retrieve(&request(
                PolicyDestination::LocalModel,
                RetrievalScope::AllAccessible,
            ))
            .expect("retrieval");
        let RetrievalOutcome::Context(context) = outcome else {
            panic!("expected masked context");
        };
        assert!(!context.text().contains("sk-live-secret"));
        assert!(context.text().contains("[REDACTED]"));
        assert_eq!(context.redacted_finding_ids(), &[finding.finding_id()]);
        assert_eq!(context.evidence()[0].excerpt(), Some("토큰: [REDACTED]"));
    }

    #[test]
    fn local_credential_without_mask_fails_closed() {
        let object_id = ObjectId::generate();
        let finding = credential(object_id);
        let candidate = RetrievalCandidate::try_new(
            evidence(
                object_id,
                Some("토큰: sk-live-secret"),
                vec![finding.finding_id()],
            ),
            vec![finding],
            None,
        )
        .expect("candidate");
        let error = service(vec![candidate])
            .retrieve(&request(
                PolicyDestination::LocalModel,
                RetrievalScope::AllAccessible,
            ))
            .expect_err("missing mask must fail");
        assert!(matches!(
            error,
            RetrievalServiceError::MissingMaskedExcerpt(_)
        ));
    }

    #[test]
    fn remote_sensitive_context_never_returns_raw_evidence_before_approval() {
        let object_id = ObjectId::generate();
        let finding = confidential(object_id);
        let candidate = RetrievalCandidate::try_new(
            evidence(
                object_id,
                Some("고객의 내부 계획"),
                vec![finding.finding_id()],
            ),
            vec![finding.clone()],
            None,
        )
        .expect("candidate");
        let outcome = service(vec![candidate])
            .retrieve(&request(
                PolicyDestination::RemoteModel,
                RetrievalScope::AllAccessible,
            ))
            .expect("retrieval");
        let RetrievalOutcome::ApprovalRequired { decision } = outcome else {
            panic!("expected approval");
        };
        assert_eq!(decision.finding_ids(), &[finding.finding_id()]);
    }

    #[test]
    fn credential_remote_context_is_denied_and_scope_is_rechecked() {
        let object_id = ObjectId::generate();
        let finding = credential(object_id);
        let candidate = RetrievalCandidate::try_new(
            evidence(object_id, Some("credential"), vec![finding.finding_id()]),
            vec![finding],
            Some("[REDACTED]".to_owned()),
        )
        .expect("candidate");
        let denied = service(vec![candidate.clone()])
            .retrieve(&request(
                PolicyDestination::RemoteModel,
                RetrievalScope::AllAccessible,
            ))
            .expect("retrieval");
        assert!(matches!(denied, RetrievalOutcome::Denied { .. }));

        let wrong_scope = service(vec![candidate])
            .retrieve(&request(
                PolicyDestination::LocalModel,
                RetrievalScope::Object {
                    object_id: ObjectId::generate(),
                },
            ))
            .expect_err("scope must be enforced");
        assert!(matches!(
            wrong_scope,
            RetrievalServiceError::ScopeViolation { .. }
        ));
    }

    #[test]
    fn candidate_rejects_unattached_finding_and_nul_mask() {
        let object_id = ObjectId::generate();
        let finding = credential(object_id);
        let error = RetrievalCandidate::try_new(
            evidence(object_id, Some("secret"), Vec::new()),
            vec![finding.clone()],
            None,
        )
        .expect_err("unattached finding");
        assert!(matches!(
            error,
            RetrievalCandidateError::FindingNotAttached { .. }
        ));

        let error = RetrievalCandidate::try_new(
            evidence(object_id, Some("secret"), vec![finding.finding_id()]),
            vec![finding],
            Some("bad\0mask".to_owned()),
        )
        .expect_err("nul mask");
        assert_eq!(error, RetrievalCandidateError::MaskedExcerptContainsNul);
    }
}
