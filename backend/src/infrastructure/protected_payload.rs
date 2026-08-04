use std::error::Error as StdError;

use zeroize::Zeroizing;

use crate::{
    application::retrieval_service::{RetrievalCandidate, RetrievalCandidateError},
    domain::{retrieval::EvidenceRef, security::SensitivityFinding},
};

use super::object_index::ProtectedIndexEntry;

/// protected row를 복호화한 뒤 application candidate로 변환하기 전의 payload입니다.
///
/// 이 타입은 codec과 `RetrievalSource` adapter 사이의 좁은 경계입니다. 원본 file path나
/// media byte는 포함하지 않습니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedRetrievalPayload {
    evidence: EvidenceRef,
    findings: Vec<SensitivityFinding>,
    masked_excerpt: Option<String>,
}

impl DecodedRetrievalPayload {
    #[must_use]
    pub const fn new(
        evidence: EvidenceRef,
        findings: Vec<SensitivityFinding>,
        masked_excerpt: Option<String>,
    ) -> Self {
        Self {
            evidence,
            findings,
            masked_excerpt,
        }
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

    pub(crate) fn into_candidate(self) -> Result<RetrievalCandidate, RetrievalCandidateError> {
        RetrievalCandidate::try_new(self.evidence, self.findings, self.masked_excerpt)
    }
}

/// key ID를 받아 32-byte key를 OS secure storage에서 반환하는 port입니다.
///
/// 구현체는 key bytes를 파일·환경 변수·로그에 저장하지 않아야 합니다. 플랫폼별 key store는
/// 이 port를 구현하고, codec은 구체적인 OS API를 알지 않습니다.
pub trait ProtectedKeyProvider {
    type Error: StdError + Send + Sync + 'static;

    /// key rotation 동안에도 기존 key ID를 읽을 수 있어야 합니다.
    ///
    /// # Errors
    ///
    /// secure storage가 잠겨 있거나 key ID가 폐기되었으면 구현체 오류를 반환합니다.
    fn key_for(&self, key_id: &str) -> Result<Zeroizing<[u8; 32]>, Self::Error>;
}

/// opaque protected row를 selective decrypt하고 query에 맞는 payload만 반환하는 port입니다.
///
/// 운영 구현은 검증된 AEAD library와 OS secure storage의 key를 사용해야 합니다. 이 trait
/// 자체는 암호화를 제공하지 않으며, fake implementation은 테스트에서만 사용해야 합니다.
pub trait ProtectedPayloadCodec {
    type Error: StdError + Send + Sync + 'static;

    /// entry를 검증·복호화하고 query와 일치하면 payload를 반환합니다.
    ///
    /// # Errors
    ///
    /// key를 사용할 수 없거나 ciphertext 인증·복호화에 실패하면 구현체 오류를 반환합니다.
    fn decode_matching(
        &self,
        entry: &ProtectedIndexEntry,
        query: &str,
    ) -> Result<Option<DecodedRetrievalPayload>, Self::Error>;
}
