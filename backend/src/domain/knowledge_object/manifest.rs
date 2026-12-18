use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::Value;
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::identity::{ArtifactId, BlobId, DerivationId, MediaType, ObjectId};

pub const OBJECT_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_TITLE_CHARS: usize = 256;
const MAX_TAGS: usize = 64;
const MAX_TAG_CHARS: usize = 64;
const MAX_ORIGIN_FIELD_CHARS: usize = 128;

/// RFC3339으로 직렬화되는 timezone-aware timestamp입니다.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    /// RFC3339 timestamp를 parse합니다.
    ///
    /// # Errors
    ///
    /// timezone offset을 포함한 RFC3339 값이 아니면 [`ManifestError`]를 반환합니다.
    pub fn parse(raw: &str) -> Result<Self, ManifestError> {
        OffsetDateTime::parse(raw, &Rfc3339)
            .map(Self)
            .map_err(|_| ManifestError::InvalidTimestamp(raw.to_owned()))
    }

    /// 직렬화 가능한 RFC3339 범위의 timestamp를 만듭니다.
    ///
    /// # Errors
    ///
    /// RFC3339으로 표현할 수 없는 연도 범위이면 [`ManifestError`]를 반환합니다.
    pub fn try_from_datetime(value: OffsetDateTime) -> Result<Self, ManifestError> {
        value
            .format(&Rfc3339)
            .map_err(|_| ManifestError::InvalidTimestamp(value.to_string()))?;
        Ok(Self(value))
    }

    #[must_use]
    pub const fn as_datetime(&self) -> OffsetDateTime {
        self.0
    }

    fn format(self) -> Result<String, time::error::Format> {
        self.0.format(&Rfc3339)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.format().map_err(|_| fmt::Error)?;
        formatter.write_str(&value)
    }
}

impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeObjectType {
    VoiceNote,
    InkNote,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactRole {
    OriginalAudio,
    OriginalInk,
    AcceptedTranscript,
    AcceptedSummary,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactSourceKind {
    Original,
    User,
    AiAccepted,
}

/// Content-addressed blob을 해석하고 검증하는 데 필요한 최소 descriptor입니다.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BlobDescriptor {
    blob_id: BlobId,
    media_type: MediaType,
    size_bytes: u64,
}

impl BlobDescriptor {
    #[must_use]
    pub const fn new(blob_id: BlobId, media_type: MediaType, size_bytes: u64) -> Self {
        Self {
            blob_id,
            media_type,
            size_bytes,
        }
    }

    #[must_use]
    pub const fn blob_id(&self) -> BlobId {
        self.blob_id
    }

    #[must_use]
    pub fn media_type(&self) -> &MediaType {
        &self.media_type
    }

    #[must_use]
    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

/// Object manifest에 들어갈 수 있는 durable artifact입니다.
///
/// 자동 생성된 일시적 derived cache는 이 타입으로 표현하지 않습니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Artifact {
    #[serde(rename = "artifact_id")]
    id: ArtifactId,
    role: ArtifactRole,
    source_kind: ArtifactSourceKind,
    blob: BlobDescriptor,
    created_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    derivation_id: Option<DerivationId>,
}

impl Artifact {
    /// role, source와 provenance 관계가 일관된 durable artifact를 만듭니다.
    ///
    /// # Errors
    ///
    /// original audio가 비어 있거나 source/provenance 조합이 유효하지 않으면
    /// [`ManifestError`]를 반환합니다.
    pub fn try_new(
        artifact_id: ArtifactId,
        role: ArtifactRole,
        source_kind: ArtifactSourceKind,
        blob: BlobDescriptor,
        created_at: Timestamp,
        derivation_id: Option<DerivationId>,
    ) -> Result<Self, ManifestError> {
        validate_artifact(role, source_kind, &blob, derivation_id)?;
        Ok(Self {
            id: artifact_id,
            role,
            source_kind,
            blob,
            created_at,
            derivation_id,
        })
    }

    #[must_use]
    pub const fn artifact_id(&self) -> ArtifactId {
        self.id
    }

    #[must_use]
    pub const fn role(&self) -> ArtifactRole {
        self.role
    }

    #[must_use]
    pub const fn source_kind(&self) -> ArtifactSourceKind {
        self.source_kind
    }

    #[must_use]
    pub const fn blob(&self) -> &BlobDescriptor {
        &self.blob
    }

    #[must_use]
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub const fn derivation_id(&self) -> Option<DerivationId> {
        self.derivation_id
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactDto {
    artifact_id: ArtifactId,
    role: ArtifactRole,
    source_kind: ArtifactSourceKind,
    blob: BlobDescriptor,
    created_at: Timestamp,
    derivation_id: Option<DerivationId>,
}

impl TryFrom<ArtifactDto> for Artifact {
    type Error = ManifestError;

    fn try_from(value: ArtifactDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.artifact_id,
            value.role,
            value.source_kind,
            value.blob,
            value.created_at,
            value.derivation_id,
        )
    }
}

impl<'de> Deserialize<'de> for Artifact {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ArtifactDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ObjectOrigin {
    client: String,
    device_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObjectOriginDto {
    client: String,
    device_id: String,
}

impl<'de> Deserialize<'de> for ObjectOrigin {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = ObjectOriginDto::deserialize(deserializer)?;
        Self::try_new(value.client, value.device_id).map_err(de::Error::custom)
    }
}

impl ObjectOrigin {
    /// capture client와 installation-scoped device ID를 검증합니다.
    ///
    /// # Errors
    ///
    /// 값이 비어 있거나 길이·제어문자 제한을 위반하면 [`ManifestError`]를 반환합니다.
    pub fn try_new(client: String, device_id: String) -> Result<Self, ManifestError> {
        validate_origin_field("client", &client)?;
        validate_origin_field("device_id", &device_id)?;
        Ok(Self { client, device_id })
    }

    #[must_use]
    pub fn client(&self) -> &str {
        &self.client
    }

    #[must_use]
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
}

/// Portable source metadata와 durable artifact reference입니다.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ObjectManifest {
    schema_version: u32,
    object_id: ObjectId,
    object_type: KnowledgeObjectType,
    revision: u64,
    title: String,
    tags: Vec<String>,
    captured_at: Timestamp,
    received_at: Timestamp,
    updated_at: Timestamp,
    origin: ObjectOrigin,
    artifacts: Vec<Artifact>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    extensions: BTreeMap<String, Value>,
}

impl ObjectManifest {
    /// Voice Object source manifest의 모든 invariant를 검증합니다.
    ///
    /// # Errors
    ///
    /// schema, metadata, timestamp, artifact 또는 extension 규칙이 맞지 않으면
    /// [`ManifestError`]를 반환합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        schema_version: u32,
        object_id: ObjectId,
        object_type: KnowledgeObjectType,
        revision: u64,
        title: String,
        tags: Vec<String>,
        captured_at: Timestamp,
        received_at: Timestamp,
        updated_at: Timestamp,
        origin: ObjectOrigin,
        artifacts: Vec<Artifact>,
        extensions: BTreeMap<String, Value>,
    ) -> Result<Self, ManifestError> {
        validate_manifest(
            schema_version,
            object_type,
            revision,
            &title,
            &tags,
            received_at,
            updated_at,
            &origin,
            &artifacts,
            &extensions,
        )?;
        Ok(Self {
            schema_version,
            object_id,
            object_type,
            revision,
            title,
            tags,
            captured_at,
            received_at,
            updated_at,
            origin,
            artifacts,
            extensions,
        })
    }

    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    #[must_use]
    pub const fn object_id(&self) -> ObjectId {
        self.object_id
    }

    #[must_use]
    pub const fn object_type(&self) -> KnowledgeObjectType {
        self.object_type
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    #[must_use]
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    #[must_use]
    pub const fn captured_at(&self) -> Timestamp {
        self.captured_at
    }

    #[must_use]
    pub const fn received_at(&self) -> Timestamp {
        self.received_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    #[must_use]
    pub const fn origin(&self) -> &ObjectOrigin {
        &self.origin
    }

    #[must_use]
    pub fn artifacts(&self) -> &[Artifact] {
        &self.artifacts
    }

    #[must_use]
    pub const fn extensions(&self) -> &BTreeMap<String, Value> {
        &self.extensions
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObjectManifestDto {
    schema_version: u32,
    object_id: ObjectId,
    object_type: KnowledgeObjectType,
    revision: u64,
    title: String,
    tags: Vec<String>,
    captured_at: Timestamp,
    received_at: Timestamp,
    updated_at: Timestamp,
    origin: ObjectOrigin,
    artifacts: Vec<Artifact>,
    #[serde(default)]
    extensions: BTreeMap<String, Value>,
}

impl TryFrom<ObjectManifestDto> for ObjectManifest {
    type Error = ManifestError;

    fn try_from(value: ObjectManifestDto) -> Result<Self, Self::Error> {
        Self::try_new(
            value.schema_version,
            value.object_id,
            value.object_type,
            value.revision,
            value.title,
            value.tags,
            value.captured_at,
            value.received_at,
            value.updated_at,
            value.origin,
            value.artifacts,
            value.extensions,
        )
    }
}

impl<'de> Deserialize<'de> for ObjectManifest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ObjectManifestDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

fn validate_artifact(
    role: ArtifactRole,
    source_kind: ArtifactSourceKind,
    blob: &BlobDescriptor,
    derivation_id: Option<DerivationId>,
) -> Result<(), ManifestError> {
    if blob.size_bytes == 0 {
        return Err(ManifestError::EmptyArtifactBlob(role));
    }
    match (role, source_kind, derivation_id) {
        (
            ArtifactRole::OriginalAudio | ArtifactRole::OriginalInk,
            ArtifactSourceKind::Original,
            None,
        )
        | (
            ArtifactRole::AcceptedTranscript | ArtifactRole::AcceptedSummary,
            ArtifactSourceKind::User,
            None,
        )
        | (
            ArtifactRole::AcceptedTranscript | ArtifactRole::AcceptedSummary,
            ArtifactSourceKind::AiAccepted,
            Some(_),
        ) => {}
        (_, ArtifactSourceKind::AiAccepted, None) => {
            return Err(ManifestError::AcceptedAiArtifactRequiresDerivation);
        }
        _ => {
            return Err(ManifestError::InvalidArtifactSource { role, source_kind });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_manifest(
    schema_version: u32,
    object_type: KnowledgeObjectType,
    revision: u64,
    title: &str,
    tags: &[String],
    received_at: Timestamp,
    updated_at: Timestamp,
    origin: &ObjectOrigin,
    artifacts: &[Artifact],
    extensions: &BTreeMap<String, Value>,
) -> Result<(), ManifestError> {
    if schema_version != OBJECT_MANIFEST_SCHEMA_VERSION {
        return Err(ManifestError::UnsupportedSchemaVersion(schema_version));
    }
    if revision == 0 {
        return Err(ManifestError::ZeroRevision);
    }
    validate_text("title", title, MAX_TITLE_CHARS)?;
    validate_tags(tags)?;
    validate_origin_field("client", origin.client())?;
    validate_origin_field("device_id", origin.device_id())?;
    if updated_at < received_at {
        return Err(ManifestError::UpdatedBeforeReceived);
    }

    let mut artifact_ids = std::collections::HashSet::with_capacity(artifacts.len());
    let mut original_audio_count = 0_usize;
    let mut original_ink_count = 0_usize;
    for artifact in artifacts {
        if !artifact_ids.insert(artifact.artifact_id()) {
            return Err(ManifestError::DuplicateArtifactId(
                artifact.artifact_id().to_string(),
            ));
        }
        match artifact.role() {
            ArtifactRole::OriginalAudio => original_audio_count += 1,
            ArtifactRole::OriginalInk => original_ink_count += 1,
            ArtifactRole::AcceptedTranscript | ArtifactRole::AcceptedSummary => {}
        }
    }
    match object_type {
        KnowledgeObjectType::VoiceNote => match original_audio_count {
            0 => return Err(ManifestError::OriginalAudioRequired),
            1 => {}
            count => return Err(ManifestError::MultipleOriginalAudio(count)),
        },
        KnowledgeObjectType::InkNote => {
            match original_ink_count {
                0 => return Err(ManifestError::OriginalInkRequired),
                1 => {}
                count => return Err(ManifestError::MultipleOriginalInk(count)),
            }
            if original_audio_count > 1 {
                return Err(ManifestError::MultipleOriginalAudio(original_audio_count));
            }
        }
    }

    for key in extensions.keys() {
        if !is_namespaced_extension(key) {
            return Err(ManifestError::InvalidExtensionKey(key.clone()));
        }
    }
    Ok(())
}

fn validate_tags(tags: &[String]) -> Result<(), ManifestError> {
    if tags.len() > MAX_TAGS {
        return Err(ManifestError::TooManyTags {
            actual: tags.len(),
            maximum: MAX_TAGS,
        });
    }
    let mut seen = std::collections::HashSet::with_capacity(tags.len());
    for tag in tags {
        validate_text("tag", tag, MAX_TAG_CHARS)?;
        if !seen.insert(tag) {
            return Err(ManifestError::DuplicateTag(tag.clone()));
        }
    }
    Ok(())
}

fn validate_origin_field(field: &'static str, value: &str) -> Result<(), ManifestError> {
    validate_text(field, value, MAX_ORIGIN_FIELD_CHARS)
}

fn validate_text(field: &'static str, value: &str, maximum: usize) -> Result<(), ManifestError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(ManifestError::InvalidText {
            field,
            value: value.to_owned(),
        });
    }
    let actual = value.chars().count();
    if actual > maximum {
        return Err(ManifestError::TextTooLong {
            field,
            actual,
            maximum,
        });
    }
    Ok(())
}

fn is_namespaced_extension(key: &str) -> bool {
    let mut segments = key.split('.');
    let Some(first) = segments.next() else {
        return false;
    };
    let Some(second) = segments.next() else {
        return false;
    };
    valid_extension_segment(first)
        && valid_extension_segment(second)
        && segments.all(valid_extension_segment)
}

fn valid_extension_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum ManifestError {
    #[error("unsupported object manifest schema version: {0}")]
    UnsupportedSchemaVersion(u32),
    #[error("manifest revision must be greater than zero")]
    ZeroRevision,
    #[error("invalid {field}: {value:?}")]
    InvalidText { field: &'static str, value: String },
    #[error("{field} has {actual} characters; maximum is {maximum}")]
    TextTooLong {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
    #[error("manifest has {actual} tags; maximum is {maximum}")]
    TooManyTags { actual: usize, maximum: usize },
    #[error("duplicate tag: {0}")]
    DuplicateTag(String),
    #[error("updated_at must not be earlier than received_at")]
    UpdatedBeforeReceived,
    #[error("artifact blob must not be empty for role {0:?}")]
    EmptyArtifactBlob(ArtifactRole),
    #[error("accepted AI artifact requires a derivation id")]
    AcceptedAiArtifactRequiresDerivation,
    #[error("artifact source {source_kind:?} is invalid for role {role:?}")]
    InvalidArtifactSource {
        role: ArtifactRole,
        source_kind: ArtifactSourceKind,
    },
    #[error("duplicate artifact id: {0}")]
    DuplicateArtifactId(String),
    #[error("voice object requires exactly one original audio artifact")]
    OriginalAudioRequired,
    #[error("voice object has {0} original audio artifacts; exactly one is required")]
    MultipleOriginalAudio(usize),
    #[error("ink object requires exactly one original ink artifact")]
    OriginalInkRequired,
    #[error("ink object has {0} original ink artifacts; exactly one is required")]
    MultipleOriginalInk(usize),
    #[error("extension key must contain lowercase namespaced segments: {0}")]
    InvalidExtensionKey(String),
    #[error("invalid RFC3339 timestamp: {0}")]
    InvalidTimestamp(String),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Value, from_str, json, to_string};

    use super::{
        Artifact, ArtifactRole, ArtifactSourceKind, BlobDescriptor, KnowledgeObjectType,
        ManifestError, ObjectManifest, ObjectOrigin, Timestamp,
    };
    use crate::domain::knowledge_object::identity::{
        ArtifactId, BlobId, DerivationId, MediaType, ObjectId,
    };

    const OBJECT_ID: &str = "01985000-0000-7000-8000-000000000001";
    const ARTIFACT_ID: &str = "01985000-0001-7000-8000-000000000002";
    const DERIVATION_ID: &str = "01985000-0002-7000-8000-000000000003";
    const BLOB_ID: &str = "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    fn timestamp(raw: &str) -> Timestamp {
        Timestamp::parse(raw).expect("valid test timestamp")
    }

    fn original_audio() -> Artifact {
        Artifact::try_new(
            ArtifactId::parse(ARTIFACT_ID).expect("artifact UUIDv7"),
            ArtifactRole::OriginalAudio,
            ArtifactSourceKind::Original,
            BlobDescriptor::new(
                BlobId::parse(BLOB_ID).expect("blob id"),
                MediaType::parse("audio/webm").expect("media type"),
                42,
            ),
            timestamp("2026-07-28T12:00:03+09:00"),
            None,
        )
        .expect("original audio")
    }

    fn valid_manifest() -> ObjectManifest {
        ObjectManifest::try_new(
            1,
            ObjectId::parse(OBJECT_ID).expect("object UUIDv7"),
            KnowledgeObjectType::VoiceNote,
            1,
            "고객 회의".to_owned(),
            vec!["meeting".to_owned()],
            timestamp("2026-07-28T12:00:00+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            ObjectOrigin::try_new("knowledgeos-pwa".to_owned(), "installation-1".to_owned())
                .expect("origin"),
            vec![original_audio()],
            BTreeMap::new(),
        )
        .expect("valid manifest")
    }

    #[test]
    fn valid_manifest_round_trips() {
        let manifest = valid_manifest();
        let serialized = to_string(&manifest).expect("serialize manifest");
        let restored = from_str::<ObjectManifest>(&serialized).expect("deserialize manifest");
        assert_eq!(restored, manifest);
    }

    #[test]
    fn json_deserialization_enforces_domain_invariants() {
        let mut value = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        value["revision"] = json!(0);
        let error = serde_json::from_value::<ObjectManifest>(value).expect_err("zero revision");
        assert!(error.to_string().contains("revision"));
    }

    #[test]
    fn unsupported_schema_and_unknown_top_level_fields_are_rejected() {
        let mut unsupported = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        unsupported["schema_version"] = json!(2);
        assert!(
            serde_json::from_value::<ObjectManifest>(unsupported)
                .expect_err("unsupported schema")
                .to_string()
                .contains("unsupported")
        );

        let mut unknown = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        unknown["arbitrary"] = json!(true);
        assert!(serde_json::from_value::<ObjectManifest>(unknown).is_err());
    }

    #[test]
    fn namespaced_extensions_are_preserved() {
        let mut extensions = BTreeMap::new();
        extensions.insert(
            "com.knowledgeos.capture".to_owned(),
            json!({"codec": "opus"}),
        );
        let manifest = ObjectManifest::try_new(
            1,
            ObjectId::parse(OBJECT_ID).expect("object UUIDv7"),
            KnowledgeObjectType::VoiceNote,
            1,
            "회의".to_owned(),
            Vec::new(),
            timestamp("2026-07-28T12:00:00+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            ObjectOrigin::try_new("pwa".to_owned(), "device".to_owned()).expect("origin"),
            vec![original_audio()],
            extensions.clone(),
        )
        .expect("manifest");
        let restored = from_str::<ObjectManifest>(
            &to_string(&manifest).expect("serialize manifest with extensions"),
        )
        .expect("deserialize");
        assert_eq!(restored.extensions(), &extensions);
    }

    #[test]
    fn invalid_extension_keys_are_rejected() {
        let mut value = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        value["extensions"] = json!({"not_namespaced": true});
        assert!(
            serde_json::from_value::<ObjectManifest>(value)
                .expect_err("invalid extension")
                .to_string()
                .contains("extension")
        );
    }

    #[test]
    fn voice_object_requires_exactly_one_original_audio() {
        let manifest = valid_manifest();
        let mut no_original = serde_json::to_value(&manifest).expect("manifest JSON");
        no_original["artifacts"] = json!([]);
        assert!(
            serde_json::from_value::<ObjectManifest>(no_original)
                .expect_err("missing audio")
                .to_string()
                .contains("original audio")
        );

        let mut duplicate = serde_json::to_value(manifest).expect("manifest JSON");
        let mut second = duplicate["artifacts"][0].clone();
        second["artifact_id"] = json!("01985000-0003-7000-8000-000000000004");
        duplicate["artifacts"]
            .as_array_mut()
            .expect("artifact array")
            .push(second);
        assert!(
            serde_json::from_value::<ObjectManifest>(duplicate)
                .expect_err("multiple audio")
                .to_string()
                .contains("exactly one")
        );
    }

    #[test]
    fn duplicate_artifact_ids_and_tags_are_rejected() {
        let artifact = original_audio();
        let duplicate_artifact = ObjectManifest::try_new(
            1,
            ObjectId::parse(OBJECT_ID).expect("object UUIDv7"),
            KnowledgeObjectType::VoiceNote,
            1,
            "회의".to_owned(),
            Vec::new(),
            timestamp("2026-07-28T12:00:00+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            ObjectOrigin::try_new("pwa".to_owned(), "device".to_owned()).expect("origin"),
            vec![artifact.clone(), artifact],
            BTreeMap::new(),
        )
        .expect_err("duplicate artifact");
        assert!(matches!(
            duplicate_artifact,
            ManifestError::DuplicateArtifactId(_)
        ));

        let duplicate_tag = ObjectManifest::try_new(
            1,
            ObjectId::parse(OBJECT_ID).expect("object UUIDv7"),
            KnowledgeObjectType::VoiceNote,
            1,
            "회의".to_owned(),
            vec!["meeting".to_owned(), "meeting".to_owned()],
            timestamp("2026-07-28T12:00:00+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            timestamp("2026-07-28T12:00:03+09:00"),
            ObjectOrigin::try_new("pwa".to_owned(), "device".to_owned()).expect("origin"),
            vec![original_audio()],
            BTreeMap::new(),
        )
        .expect_err("duplicate tag");
        assert_eq!(
            duplicate_tag,
            ManifestError::DuplicateTag("meeting".to_owned())
        );
    }

    #[test]
    fn accepted_ai_artifact_requires_derivation() {
        let descriptor = BlobDescriptor::new(
            BlobId::parse(BLOB_ID).expect("blob id"),
            MediaType::parse("text/markdown").expect("media type"),
            5,
        );
        assert_eq!(
            Artifact::try_new(
                ArtifactId::generate(),
                ArtifactRole::AcceptedSummary,
                ArtifactSourceKind::AiAccepted,
                descriptor.clone(),
                timestamp("2026-07-28T12:00:03+09:00"),
                None,
            )
            .expect_err("missing derivation"),
            ManifestError::AcceptedAiArtifactRequiresDerivation
        );
        assert!(
            Artifact::try_new(
                ArtifactId::generate(),
                ArtifactRole::AcceptedSummary,
                ArtifactSourceKind::AiAccepted,
                descriptor,
                timestamp("2026-07-28T12:00:03+09:00"),
                Some(DerivationId::parse(DERIVATION_ID).expect("derivation UUIDv7")),
            )
            .is_ok()
        );
    }

    #[test]
    fn empty_audio_invalid_text_and_time_regression_are_rejected() {
        let empty_audio = Artifact::try_new(
            ArtifactId::generate(),
            ArtifactRole::OriginalAudio,
            ArtifactSourceKind::Original,
            BlobDescriptor::new(
                BlobId::parse(BLOB_ID).expect("blob id"),
                MediaType::parse("audio/webm").expect("media type"),
                0,
            ),
            timestamp("2026-07-28T12:00:03+09:00"),
            None,
        );
        assert_eq!(
            empty_audio,
            Err(ManifestError::EmptyArtifactBlob(
                ArtifactRole::OriginalAudio
            ))
        );

        let mut blank_title = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        blank_title["title"] = Value::String(" 회의".to_owned());
        assert!(serde_json::from_value::<ObjectManifest>(blank_title).is_err());

        let mut regressed = serde_json::to_value(valid_manifest()).expect("manifest JSON");
        regressed["updated_at"] = json!("2026-07-28T11:00:00+09:00");
        assert!(
            serde_json::from_value::<ObjectManifest>(regressed)
                .expect_err("regressed timestamp")
                .to_string()
                .contains("updated_at")
        );
    }

    #[test]
    fn standalone_origin_deserialization_enforces_invariants() {
        assert!(from_str::<ObjectOrigin>(r#"{"client":"","device_id":"device"}"#).is_err());
        assert!(from_str::<ObjectOrigin>(r#"{"client":"pwa","device_id":" device"}"#).is_err());
    }
}
