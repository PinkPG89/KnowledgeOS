use std::error::Error as StdError;

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::{
    domain::{
        knowledge_object::identity::{EvidenceId, ObjectId},
        retrieval::{EvidenceRef, RetrievalRequest},
        security::SensitivityFinding,
    },
    infrastructure::object_index::{ObjectIndex, ObjectIndexError, ProtectedIndexEntry},
};

use super::retrieval_service::{RetrievalCandidate, RetrievalCandidateError, RetrievalSource};

const MAX_SOURCE_SCAN: usize = 256;
const NONCE_BYTES: usize = 24;
const MAX_QUERY_CHARS: usize = 4096;

/// protected row를 복호화한 뒤 application candidate로 변환하기 전의 payload입니다.
///
/// 이 타입은 codec과 `RetrievalSource` 사이의 좁은 경계입니다. codec은 필요한 row만
/// 복호화하고 query와 일치하지 않는 payload를 `None`으로 버릴 수 있습니다. 원본 file path나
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

    fn into_candidate(self) -> Result<RetrievalCandidate, RetrievalCandidateError> {
        RetrievalCandidate::try_new(self.evidence, self.findings, self.masked_excerpt)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredPayload {
    evidence: EvidenceRef,
    findings: Vec<SensitivityFinding>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredMaskedPayload {
    evidence_id: EvidenceId,
    object_id: ObjectId,
    relevance_basis_points: u16,
    excerpt: String,
}

/// key ID를 받아 32-byte key를 OS secure storage에서 반환하는 port입니다.
///
/// 구현체는 key bytes를 파일·환경 변수·로그에 저장하지 않아야 합니다. 이 repository에는
/// 플랫폼별 key store를 아직 연결하지 않았으므로, production codec은 명시적인 provider를
/// 주입받아야 합니다.
pub trait ProtectedKeyProvider {
    type Error: StdError + Send + Sync + 'static;

    /// key rotation 동안에도 기존 key ID를 읽을 수 있어야 합니다.
    ///
    /// # Errors
    ///
    /// secure storage가 잠겨 있거나 key ID가 폐기되었으면 구현체 오류를 반환합니다.
    fn key_for(&self, key_id: &str) -> Result<Zeroizing<[u8; 32]>, Self::Error>;
}

/// 검증된 XChaCha20-Poly1305로 payload를 seal하고 selective decrypt하는 codec입니다.
///
/// row identity, object identity, relevance와 key ID를 AEAD associated data로 묶어 ciphertext
/// swap과 metadata 변경을 인증 실패로 처리합니다. nonce는 매 seal마다 `OsRng`로 새로
/// 생성합니다. 실제 key material은 [`ProtectedKeyProvider`]에서만 가져옵니다.
#[derive(Clone, Debug)]
pub struct AeadPayloadCodec<K> {
    keys: K,
    write_key_id: String,
}

impl<K> AeadPayloadCodec<K> {
    /// 새 artifact를 암호화할 key ID와 provider를 지정합니다.
    ///
    /// # Errors
    ///
    /// write key ID가 비어 있거나 제어 문자를 포함하거나 길이를 넘으면 오류를 반환합니다.
    pub fn new(keys: K, write_key_id: String) -> Result<Self, AeadCodecConfigError> {
        validate_key_id(&write_key_id)?;
        Ok(Self { keys, write_key_id })
    }

    #[must_use]
    pub fn write_key_id(&self) -> &str {
        &self.write_key_id
    }
}

impl<K> AeadPayloadCodec<K>
where
    K: ProtectedKeyProvider,
{
    /// decoded payload를 authenticated ciphertext row로 seal합니다.
    ///
    /// `masked_excerpt`는 raw payload와 별도 envelope로 암호화되어 local model projection
    /// 교체가 provenance와 분리되도록 합니다.
    ///
    /// # Errors
    ///
    /// candidate invariant, key provider, JSON serialization 또는 AEAD sealing이 실패하면
    /// 오류를 반환합니다.
    pub fn seal(
        &self,
        payload: &DecodedRetrievalPayload,
    ) -> Result<ProtectedIndexEntry, AeadCodecError<K::Error>> {
        let candidate = payload
            .clone()
            .into_candidate()
            .map_err(AeadCodecError::Candidate)?;
        let evidence = candidate.evidence();
        let key = self
            .keys
            .key_for(&self.write_key_id)
            .map_err(AeadCodecError::KeyProvider)?;
        let stored = StoredPayload {
            evidence: evidence.clone(),
            findings: candidate.findings().to_vec(),
        };
        let primary_plaintext = serde_json::to_vec(&stored).map_err(AeadCodecError::Serialize)?;
        let primary_aad = associated_data(
            &self.write_key_id,
            evidence.evidence_id(),
            evidence.object_id(),
            evidence.relevance_basis_points(),
            "primary",
        );
        let primary_ciphertext = encrypt(&key, &primary_plaintext, &primary_aad)?;
        let masked_ciphertext = candidate
            .masked_excerpt()
            .map(|excerpt| {
                let masked = StoredMaskedPayload {
                    evidence_id: evidence.evidence_id(),
                    object_id: evidence.object_id(),
                    relevance_basis_points: evidence.relevance_basis_points(),
                    excerpt: excerpt.to_owned(),
                };
                let plaintext = serde_json::to_vec(&masked).map_err(AeadCodecError::Serialize)?;
                let aad = associated_data(
                    &self.write_key_id,
                    evidence.evidence_id(),
                    evidence.object_id(),
                    evidence.relevance_basis_points(),
                    "masked",
                );
                encrypt(&key, &plaintext, &aad)
            })
            .transpose()?;
        ProtectedIndexEntry::try_new(
            evidence.evidence_id(),
            evidence.object_id(),
            evidence.relevance_basis_points(),
            self.write_key_id.clone(),
            primary_ciphertext,
            masked_ciphertext,
        )
        .map_err(AeadCodecError::ProtectedEntry)
    }

    fn decode(
        &self,
        entry: &ProtectedIndexEntry,
    ) -> Result<DecodedRetrievalPayload, AeadCodecError<K::Error>> {
        let key = self
            .keys
            .key_for(entry.key_id())
            .map_err(AeadCodecError::KeyProvider)?;
        let primary_aad = associated_data(
            entry.key_id(),
            entry.evidence_id(),
            entry.object_id(),
            entry.relevance_basis_points(),
            "primary",
        );
        let primary_plaintext = decrypt(&key, entry.payload_ciphertext(), &primary_aad)?;
        let stored: StoredPayload =
            serde_json::from_slice(&primary_plaintext).map_err(AeadCodecError::Deserialize)?;
        if stored.evidence.evidence_id() != entry.evidence_id()
            || stored.evidence.object_id() != entry.object_id()
            || stored.evidence.relevance_basis_points() != entry.relevance_basis_points()
        {
            return Err(AeadCodecError::PrimaryBindingMismatch);
        }
        let masked_excerpt = entry
            .masked_payload_ciphertext()
            .map(|ciphertext| {
                let masked_aad = associated_data(
                    entry.key_id(),
                    entry.evidence_id(),
                    entry.object_id(),
                    entry.relevance_basis_points(),
                    "masked",
                );
                let plaintext = decrypt(&key, ciphertext, &masked_aad)?;
                let masked: StoredMaskedPayload =
                    serde_json::from_slice(&plaintext).map_err(AeadCodecError::Deserialize)?;
                if masked.evidence_id != entry.evidence_id()
                    || masked.object_id != entry.object_id()
                    || masked.relevance_basis_points != entry.relevance_basis_points()
                {
                    return Err(AeadCodecError::MaskedBindingMismatch);
                }
                Ok(masked.excerpt)
            })
            .transpose()?;
        let payload =
            DecodedRetrievalPayload::new(stored.evidence, stored.findings, masked_excerpt);
        payload
            .clone()
            .into_candidate()
            .map_err(AeadCodecError::Candidate)?;
        Ok(payload)
    }
}

impl<K> ProtectedPayloadCodec for AeadPayloadCodec<K>
where
    K: ProtectedKeyProvider,
{
    type Error = AeadCodecError<K::Error>;

    fn decode_matching(
        &self,
        entry: &ProtectedIndexEntry,
        query: &str,
    ) -> Result<Option<DecodedRetrievalPayload>, Self::Error> {
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(AeadCodecError::QueryTooLong {
                maximum: MAX_QUERY_CHARS,
            });
        }
        let payload = self.decode(entry)?;
        if matches_query(&payload, query) {
            Ok(Some(payload))
        } else {
            Ok(None)
        }
    }
}

fn matches_query(payload: &DecodedRetrievalPayload, query: &str) -> bool {
    let Some(excerpt) = payload.evidence().excerpt() else {
        return false;
    };
    let haystack = excerpt.to_lowercase();
    query
        .split_whitespace()
        .all(|token| haystack.contains(&token.to_lowercase()))
}

fn validate_key_id(key_id: &str) -> Result<(), AeadCodecConfigError> {
    if key_id.is_empty() || key_id.trim() != key_id || key_id.chars().any(char::is_control) {
        return Err(AeadCodecConfigError::InvalidWriteKeyId);
    }
    if key_id.chars().count() > 128 {
        return Err(AeadCodecConfigError::WriteKeyIdTooLong { maximum: 128 });
    }
    Ok(())
}

fn associated_data(
    key_id: &str,
    evidence_id: EvidenceId,
    object_id: ObjectId,
    relevance_basis_points: u16,
    purpose: &str,
) -> Vec<u8> {
    format!(
        "knowledgeos:protected-payload:v1:{purpose}:{key_id}:{evidence_id}:{object_id}:{relevance_basis_points}"
    )
    .into_bytes()
}

fn encrypt<E>(
    key_bytes: &[u8; 32],
    plaintext: &[u8],
    associated_data: &[u8],
) -> Result<Vec<u8>, AeadCodecError<E>>
where
    E: StdError + Send + Sync + 'static,
{
    let key = chacha20poly1305::Key::from_slice(key_bytes);
    let cipher = XChaCha20Poly1305::new(key);
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: associated_data,
            },
        )
        .map_err(|_| AeadCodecError::AuthenticationFailed)?;
    let mut envelope = Vec::with_capacity(NONCE_BYTES + ciphertext.len());
    envelope.extend_from_slice(nonce.as_slice());
    envelope.extend_from_slice(&ciphertext);
    Ok(envelope)
}

fn decrypt<E>(
    key_bytes: &[u8; 32],
    envelope: &[u8],
    associated_data: &[u8],
) -> Result<Vec<u8>, AeadCodecError<E>>
where
    E: StdError + Send + Sync + 'static,
{
    if envelope.len() <= NONCE_BYTES {
        return Err(AeadCodecError::InvalidEnvelope);
    }
    let key = chacha20poly1305::Key::from_slice(key_bytes);
    let cipher = XChaCha20Poly1305::new(key);
    let nonce = XNonce::from_slice(&envelope[..NONCE_BYTES]);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &envelope[NONCE_BYTES..],
                aad: associated_data,
            },
        )
        .map_err(|_| AeadCodecError::AuthenticationFailed)
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum AeadCodecConfigError {
    #[error("AEAD write key id is invalid")]
    InvalidWriteKeyId,
    #[error("AEAD write key id exceeds {maximum} characters")]
    WriteKeyIdTooLong { maximum: usize },
}

#[derive(Debug, Error)]
pub enum AeadCodecError<E>
where
    E: StdError + Send + Sync + 'static,
{
    #[error("protected key provider failed: {0}")]
    KeyProvider(#[source] E),
    #[error("protected payload JSON serialization failed: {0}")]
    Serialize(#[source] serde_json::Error),
    #[error("protected payload JSON deserialization failed: {0}")]
    Deserialize(#[source] serde_json::Error),
    #[error("protected payload authentication failed")]
    AuthenticationFailed,
    #[error("protected primary payload binding does not match its row")]
    PrimaryBindingMismatch,
    #[error("protected payload envelope is truncated")]
    InvalidEnvelope,
    #[error("protected masked payload binding does not match its row")]
    MaskedBindingMismatch,
    #[error("decoded protected payload is invalid: {0}")]
    Candidate(#[source] RetrievalCandidateError),
    #[error("protected index entry is invalid: {0}")]
    ProtectedEntry(#[source] crate::infrastructure::object_index::ProtectedIndexEntryError),
    #[error("retrieval query exceeds {maximum} characters")]
    QueryTooLong { maximum: usize },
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

/// `ObjectIndex`와 protected payload codec을 `RetrievalSource`로 조립하는 adapter입니다.
///
/// object index는 identity·relevance로 후보를 좁히고, codec은 protected query matching과
/// selective decrypt를 담당합니다. 결과는 다시 `RetrievalCandidate::try_new`로 검증한 뒤
/// application service에 전달됩니다.
#[derive(Clone, Debug)]
pub struct ObjectIndexRetrievalSource<C> {
    index: ObjectIndex,
    codec: C,
}

impl<C> ObjectIndexRetrievalSource<C> {
    #[must_use]
    pub const fn new(index: ObjectIndex, codec: C) -> Self {
        Self { index, codec }
    }

    #[must_use]
    pub const fn index(&self) -> &ObjectIndex {
        &self.index
    }

    #[must_use]
    pub const fn codec(&self) -> &C {
        &self.codec
    }
}

impl<C> RetrievalSource for ObjectIndexRetrievalSource<C>
where
    C: ProtectedPayloadCodec,
{
    type Error = RetrievalSourceAdapterError<C::Error>;

    fn retrieve(&self, request: &RetrievalRequest) -> Result<Vec<RetrievalCandidate>, Self::Error> {
        let rows = self
            .index
            .list_scope(request.scope(), MAX_SOURCE_SCAN)
            .map_err(RetrievalSourceAdapterError::Index)?;
        let mut candidates = Vec::with_capacity(request.max_evidence());
        for row in rows {
            let Some(payload) = self
                .codec
                .decode_matching(&row, request.query())
                .map_err(RetrievalSourceAdapterError::Codec)?
            else {
                continue;
            };
            validate_row_binding(&row, &payload)?;
            let candidate = payload
                .into_candidate()
                .map_err(RetrievalSourceAdapterError::Candidate)?;
            candidates.push(candidate);
            if candidates.len() == request.max_evidence() {
                break;
            }
        }
        Ok(candidates)
    }
}

fn validate_row_binding<C>(
    row: &ProtectedIndexEntry,
    payload: &DecodedRetrievalPayload,
) -> Result<(), RetrievalSourceAdapterError<C>>
where
    C: StdError + Send + Sync + 'static,
{
    let evidence = payload.evidence();
    if row.evidence_id() != evidence.evidence_id()
        || row.object_id() != evidence.object_id()
        || row.relevance_basis_points() != evidence.relevance_basis_points()
    {
        return Err(RetrievalSourceAdapterError::RowBindingMismatch {
            row_evidence_id: row.evidence_id(),
            payload_evidence_id: evidence.evidence_id(),
            row_object_id: row.object_id(),
            payload_object_id: evidence.object_id(),
        });
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum RetrievalSourceAdapterError<E>
where
    E: StdError + Send + Sync + 'static,
{
    #[error("object index lookup failed: {0}")]
    Index(#[source] ObjectIndexError),
    #[error("protected payload codec failed: {0}")]
    Codec(#[source] E),
    #[error(
        "decoded row binding does not match stored metadata: row evidence {row_evidence_id}, payload evidence {payload_evidence_id}, row object {row_object_id}, payload object {payload_object_id}"
    )]
    RowBindingMismatch {
        row_evidence_id: EvidenceId,
        payload_evidence_id: EvidenceId,
        row_object_id: ObjectId,
        payload_object_id: ObjectId,
    },
    #[error("decoded protected payload is invalid: {0}")]
    Candidate(#[source] RetrievalCandidateError),
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fmt};

    use tempfile::tempdir;

    use super::{
        AeadCodecError, AeadPayloadCodec, DecodedRetrievalPayload, ObjectIndexRetrievalSource,
        ProtectedKeyProvider, ProtectedPayloadCodec, RetrievalSourceAdapterError,
    };
    use crate::{
        application::retrieval_service::RetrievalSource,
        domain::{
            knowledge_object::identity::{
                ArtifactId, EvidenceId, FindingId, ObjectId, RetrievalRequestId,
            },
            retrieval::{
                EvidenceKind, EvidenceLocation, EvidenceRef, RetrievalCaller, RetrievalRequest,
                RetrievalScope,
            },
            security::PolicyDestination,
        },
        infrastructure::object_index::{ObjectIndex, ProtectedIndexEntry},
    };

    #[derive(Clone, Debug)]
    struct FakeCodec {
        payloads: HashMap<u8, DecodedRetrievalPayload>,
        fail: bool,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct FakeCodecError;

    impl fmt::Display for FakeCodecError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("fake codec failure")
        }
    }

    impl std::error::Error for FakeCodecError {}

    #[derive(Clone, Debug)]
    struct StaticKeyProvider {
        keys: HashMap<String, [u8; 32]>,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct StaticKeyError;

    impl fmt::Display for StaticKeyError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("static key is unavailable")
        }
    }

    impl std::error::Error for StaticKeyError {}

    impl ProtectedKeyProvider for StaticKeyProvider {
        type Error = StaticKeyError;

        fn key_for(&self, key_id: &str) -> Result<zeroize::Zeroizing<[u8; 32]>, Self::Error> {
            self.keys
                .get(key_id)
                .copied()
                .map(zeroize::Zeroizing::new)
                .ok_or(StaticKeyError)
        }
    }

    impl ProtectedPayloadCodec for FakeCodec {
        type Error = FakeCodecError;

        fn decode_matching(
            &self,
            entry: &ProtectedIndexEntry,
            query: &str,
        ) -> Result<Option<DecodedRetrievalPayload>, Self::Error> {
            if self.fail {
                return Err(FakeCodecError);
            }
            let key = entry.payload_ciphertext()[0];
            let Some(payload) = self.payloads.get(&key) else {
                return Ok(None);
            };
            if payload
                .evidence()
                .excerpt()
                .is_some_and(|excerpt| excerpt.contains(query))
            {
                Ok(Some(payload.clone()))
            } else {
                Ok(None)
            }
        }
    }

    fn request(scope: RetrievalScope, query: &str) -> RetrievalRequest {
        RetrievalRequest::try_new(
            RetrievalRequestId::generate(),
            RetrievalCaller::Human,
            PolicyDestination::LocalModel,
            query.to_owned(),
            scope,
            8,
        )
        .expect("request")
    }

    fn evidence(
        object_id: ObjectId,
        evidence_id: EvidenceId,
        relevance: u16,
        text: &str,
    ) -> EvidenceRef {
        EvidenceRef::try_new(
            evidence_id,
            object_id,
            EvidenceKind::Transcript,
            EvidenceLocation::ArtifactRange {
                artifact_id: ArtifactId::generate(),
                start: 10,
                end: 42,
            },
            Some(text.to_owned()),
            relevance,
            Vec::<FindingId>::new(),
        )
        .expect("evidence")
    }

    fn stored(
        evidence_id: EvidenceId,
        object_id: ObjectId,
        relevance: u16,
        key: u8,
    ) -> ProtectedIndexEntry {
        ProtectedIndexEntry::try_new(
            evidence_id,
            object_id,
            relevance,
            "vault-key-v1".to_owned(),
            vec![key, 0xa1, 0xb2],
            None,
        )
        .expect("stored entry")
    }

    fn aead_codec(write_key_id: &str, keys: &[(&str, u8)]) -> AeadPayloadCodec<StaticKeyProvider> {
        let keys = keys
            .iter()
            .map(|(key_id, seed)| ((*key_id).to_owned(), [*seed; 32]))
            .collect();
        AeadPayloadCodec::new(StaticKeyProvider { keys }, write_key_id.to_owned()).expect("codec")
    }

    fn decoded_payload(
        object_id: ObjectId,
        evidence_id: EvidenceId,
        relevance: u16,
        excerpt: &str,
        masked_excerpt: Option<&str>,
    ) -> DecodedRetrievalPayload {
        DecodedRetrievalPayload::new(
            evidence(object_id, evidence_id, relevance, excerpt),
            Vec::new(),
            masked_excerpt.map(str::to_owned),
        )
    }

    #[test]
    fn source_selects_matching_payloads_and_rechecks_row_binding() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let row = stored(evidence_id, object_id, 9_500, 1);
        index.upsert(&row).expect("upsert");
        let payload = DecodedRetrievalPayload::new(
            evidence(object_id, evidence_id, 9_500, "회의 결정 사항"),
            Vec::new(),
            None,
        );
        let codec = FakeCodec {
            payloads: HashMap::from([(1, payload)]),
            fail: false,
        };
        let source = ObjectIndexRetrievalSource::new(index, codec);
        let candidates = source
            .retrieve(&request(RetrievalScope::Object { object_id }, "회의"))
            .expect("candidates");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].evidence().evidence_id(), evidence_id);
    }

    #[test]
    fn source_does_not_return_non_matching_or_out_of_scope_rows() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let allowed_object = ObjectId::generate();
        let denied_object = ObjectId::generate();
        let allowed_id = EvidenceId::generate();
        let denied_id = EvidenceId::generate();
        let allowed_row = stored(allowed_id, allowed_object, 9_500, 1);
        let denied_row = stored(denied_id, denied_object, 9_900, 2);
        index.upsert(&allowed_row).expect("allowed");
        index.upsert(&denied_row).expect("denied");
        let codec = FakeCodec {
            payloads: HashMap::from([
                (
                    1,
                    DecodedRetrievalPayload::new(
                        evidence(allowed_object, allowed_id, 9_500, "다른 주제"),
                        Vec::new(),
                        None,
                    ),
                ),
                (
                    2,
                    DecodedRetrievalPayload::new(
                        evidence(denied_object, denied_id, 9_900, "회의 비밀"),
                        Vec::new(),
                        None,
                    ),
                ),
            ]),
            fail: false,
        };
        let source = ObjectIndexRetrievalSource::new(index, codec);
        let candidates = source
            .retrieve(&request(
                RetrievalScope::Object {
                    object_id: allowed_object,
                },
                "없는 단어",
            ))
            .expect("candidates");
        assert!(candidates.is_empty());
    }

    #[test]
    fn source_rejects_ciphertext_swap_and_codec_failures() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        let row_id = EvidenceId::generate();
        let payload_id = EvidenceId::generate();
        let row = stored(row_id, object_id, 9_500, 1);
        index.upsert(&row).expect("upsert");
        let swapped = FakeCodec {
            payloads: HashMap::from([(
                1,
                DecodedRetrievalPayload::new(
                    evidence(object_id, payload_id, 9_500, "회의"),
                    Vec::new(),
                    None,
                ),
            )]),
            fail: false,
        };
        let source = ObjectIndexRetrievalSource::new(index.clone(), swapped);
        let error = source
            .retrieve(&request(RetrievalScope::AllAccessible, "회의"))
            .expect_err("swapped row");
        assert!(matches!(
            error,
            RetrievalSourceAdapterError::RowBindingMismatch { .. }
        ));

        let failing = FakeCodec {
            payloads: HashMap::new(),
            fail: true,
        };
        let source = ObjectIndexRetrievalSource::new(index, failing);
        let error = source
            .retrieve(&request(RetrievalScope::AllAccessible, "회의"))
            .expect_err("codec failure");
        assert!(matches!(error, RetrievalSourceAdapterError::Codec(_)));
    }

    #[test]
    fn aead_codec_seals_and_selectively_decodes_masked_payloads() {
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let payload = decoded_payload(
            object_id,
            evidence_id,
            9_500,
            "회의 결정 사항",
            Some("회의 [REDACTED]"),
        );
        let codec = aead_codec("key-v1", &[("key-v1", 7)]);
        let entry = codec.seal(&payload).expect("seal");
        assert_eq!(entry.key_id(), "key-v1");
        assert!(
            !entry
                .payload_ciphertext()
                .windows("회의 결정 사항".len())
                .any(|window| window == "회의 결정 사항".as_bytes())
        );
        let decoded = codec
            .decode_matching(&entry, "회의 결정")
            .expect("decode")
            .expect("matching payload");
        assert_eq!(decoded.evidence(), payload.evidence());
        assert_eq!(decoded.masked_excerpt(), Some("회의 [REDACTED]"));
        assert!(
            codec
                .decode_matching(&entry, "존재하지 않는 단어")
                .expect("non-match")
                .is_none()
        );
    }

    #[test]
    fn aead_codec_authenticates_ciphertext_and_row_metadata() {
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let payload = decoded_payload(object_id, evidence_id, 9_500, "회의 결정", None);
        let codec = aead_codec("key-v1", &[("key-v1", 11)]);
        let entry = codec.seal(&payload).expect("seal");

        let mut tampered_ciphertext = entry.payload_ciphertext().to_vec();
        let position = tampered_ciphertext.len() - 1;
        tampered_ciphertext[position] ^= 0x01;
        let tampered = ProtectedIndexEntry::try_new(
            entry.evidence_id(),
            entry.object_id(),
            entry.relevance_basis_points(),
            entry.key_id().to_owned(),
            tampered_ciphertext,
            None,
        )
        .expect("tampered entry");
        assert!(matches!(
            codec.decode_matching(&tampered, "회의"),
            Err(AeadCodecError::AuthenticationFailed)
        ));

        let changed_metadata = ProtectedIndexEntry::try_new(
            entry.evidence_id(),
            entry.object_id(),
            9_499,
            entry.key_id().to_owned(),
            entry.payload_ciphertext().to_vec(),
            None,
        )
        .expect("metadata entry");
        assert!(matches!(
            codec.decode_matching(&changed_metadata, "회의"),
            Err(AeadCodecError::AuthenticationFailed)
        ));
    }

    #[test]
    fn aead_codec_reads_old_key_ids_during_rotation_and_source_round_trips() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let payload = decoded_payload(object_id, evidence_id, 9_500, "회의 배포", None);
        let old_codec = aead_codec("key-old", &[("key-old", 3)]);
        let old_entry = old_codec.seal(&payload).expect("old seal");
        index.upsert(&old_entry).expect("index old entry");

        let rotated_codec = aead_codec("key-new", &[("key-old", 3), ("key-new", 5)]);
        let source = ObjectIndexRetrievalSource::new(index, rotated_codec);
        let candidates = source
            .retrieve(&request(RetrievalScope::Object { object_id }, "회의 배포"))
            .expect("rotated source");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].evidence().evidence_id(), evidence_id);
    }

    #[test]
    fn aead_codec_rejects_unavailable_key_and_invalid_write_key_id() {
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let payload = decoded_payload(object_id, evidence_id, 1, "회의", None);
        let codec = aead_codec("key-v1", &[("key-v1", 1)]);
        let entry = codec.seal(&payload).expect("seal");
        let unavailable = aead_codec("key-v1", &[("other-key", 1)]);
        assert!(matches!(
            unavailable.decode_matching(&entry, "회의"),
            Err(AeadCodecError::KeyProvider(_))
        ));
        assert!(matches!(
            AeadPayloadCodec::new(
                StaticKeyProvider {
                    keys: HashMap::new(),
                },
                " bad".to_owned(),
            ),
            Err(super::AeadCodecConfigError::InvalidWriteKeyId)
        ));
    }
}
