use std::error::Error as StdError;

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    application::retrieval_service::RetrievalCandidateError,
    domain::{
        knowledge_object::identity::{EvidenceId, ObjectId},
        retrieval::EvidenceRef,
        security::SensitivityFinding,
    },
};

use super::{
    object_index::{ProtectedIndexEntry, ProtectedIndexEntryError},
    protected_payload::{DecodedRetrievalPayload, ProtectedKeyProvider, ProtectedPayloadCodec},
};

const NONCE_BYTES: usize = 24;
const MAX_QUERY_CHARS: usize = 4096;
const MAX_KEY_ID_CHARS: usize = 128;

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
    if key_id.chars().count() > MAX_KEY_ID_CHARS {
        return Err(AeadCodecConfigError::WriteKeyIdTooLong {
            maximum: MAX_KEY_ID_CHARS,
        });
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
    ProtectedEntry(#[source] ProtectedIndexEntryError),
    #[error("retrieval query exceeds {maximum} characters")]
    QueryTooLong { maximum: usize },
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fmt};

    use super::{AeadCodecError, AeadPayloadCodec};
    use crate::{
        domain::{
            knowledge_object::identity::{ArtifactId, EvidenceId, FindingId, ObjectId},
            retrieval::{EvidenceKind, EvidenceLocation, EvidenceRef},
        },
        infrastructure::{
            object_index::ProtectedIndexEntry,
            protected_payload::{
                DecodedRetrievalPayload, ProtectedKeyProvider, ProtectedPayloadCodec,
            },
        },
    };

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
        let evidence = EvidenceRef::try_new(
            evidence_id,
            object_id,
            EvidenceKind::Transcript,
            EvidenceLocation::ArtifactRange {
                artifact_id: ArtifactId::generate(),
                start: 10,
                end: 42,
            },
            Some(excerpt.to_owned()),
            relevance,
            Vec::<FindingId>::new(),
        )
        .expect("evidence");
        DecodedRetrievalPayload::new(evidence, Vec::new(), masked_excerpt.map(str::to_owned))
    }

    #[test]
    fn seals_and_selectively_decodes_masked_payloads() {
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
    fn authenticates_ciphertext_and_row_metadata() {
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
    fn rejects_unavailable_key_and_invalid_write_key_id() {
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
