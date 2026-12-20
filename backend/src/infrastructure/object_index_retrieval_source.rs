use std::error::Error as StdError;

use thiserror::Error;

use crate::{
    application::retrieval_service::{
        RetrievalCandidate, RetrievalCandidateError, RetrievalSource,
    },
    domain::{
        knowledge_object::identity::{EvidenceId, ObjectId},
        retrieval::RetrievalRequest,
    },
};

use super::{
    object_index::{ObjectIndex, ObjectIndexError, ProtectedIndexEntry},
    protected_payload::{DecodedRetrievalPayload, ProtectedPayloadCodec},
};

const MAX_SOURCE_SCAN: usize = 256;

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

    use super::{ObjectIndexRetrievalSource, RetrievalSourceAdapterError};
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
        infrastructure::{
            aead_payload_codec::AeadPayloadCodec,
            object_index::{ObjectIndex, ProtectedIndexEntry},
            protected_payload::{
                DecodedRetrievalPayload, ProtectedKeyProvider, ProtectedPayloadCodec,
            },
        },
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

    #[test]
    fn selects_matching_payloads_and_rechecks_row_binding() {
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
    fn does_not_return_non_matching_or_out_of_scope_rows() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let allowed_object = ObjectId::generate();
        let denied_object = ObjectId::generate();
        let allowed_id = EvidenceId::generate();
        let denied_id = EvidenceId::generate();
        index
            .upsert(&stored(allowed_id, allowed_object, 9_500, 1))
            .expect("allowed");
        index
            .upsert(&stored(denied_id, denied_object, 9_900, 2))
            .expect("denied");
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
        assert_eq!(candidates, Vec::new());
    }

    #[test]
    fn rejects_ciphertext_swap_and_codec_failures() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        let row_id = EvidenceId::generate();
        let payload_id = EvidenceId::generate();
        index
            .upsert(&stored(row_id, object_id, 9_500, 1))
            .expect("upsert");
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

        let source = ObjectIndexRetrievalSource::new(
            index,
            FakeCodec {
                payloads: HashMap::new(),
                fail: true,
            },
        );
        let error = source
            .retrieve(&request(RetrievalScope::AllAccessible, "회의"))
            .expect_err("codec failure");
        assert!(matches!(error, RetrievalSourceAdapterError::Codec(_)));
    }

    #[test]
    fn round_trips_aead_payload_after_key_rotation() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        let evidence_id = EvidenceId::generate();
        let payload = DecodedRetrievalPayload::new(
            evidence(object_id, evidence_id, 9_500, "회의 배포"),
            Vec::new(),
            None,
        );
        let old_codec = AeadPayloadCodec::new(
            StaticKeyProvider {
                keys: HashMap::from([("key-old".to_owned(), [3; 32])]),
            },
            "key-old".to_owned(),
        )
        .expect("old codec");
        index
            .upsert(&old_codec.seal(&payload).expect("old seal"))
            .expect("index old entry");

        let rotated_codec = AeadPayloadCodec::new(
            StaticKeyProvider {
                keys: HashMap::from([
                    ("key-old".to_owned(), [3; 32]),
                    ("key-new".to_owned(), [5; 32]),
                ]),
            },
            "key-new".to_owned(),
        )
        .expect("rotated codec");
        let source = ObjectIndexRetrievalSource::new(index, rotated_codec);
        let candidates = source
            .retrieve(&request(RetrievalScope::Object { object_id }, "회의 배포"))
            .expect("rotated source");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].evidence().evidence_id(), evidence_id);
    }
}
