use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_LENGTH: usize = 64;

macro_rules! uuid_v7_id {
    ($name:ident, $kind:literal) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(Uuid);

        impl $name {
            #[must_use]
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }

            /// `UUIDv7` 문자열만 허용해 path나 중앙 sequence와 독립적인 identity를 만듭니다.
            ///
            /// # Errors
            ///
            /// UUID 문법이 아니거나 UUID version이 7이 아니면 [`IdentityError`]를 반환합니다.
            pub fn parse(raw: &str) -> Result<Self, IdentityError> {
                let value = Uuid::parse_str(raw).map_err(|_| IdentityError::InvalidUuid {
                    kind: $kind,
                    value: raw.to_owned(),
                })?;
                if value.get_version_num() != 7 {
                    return Err(IdentityError::UuidV7Required {
                        kind: $kind,
                        value: raw.to_owned(),
                    });
                }
                Ok(Self(value))
            }

            #[must_use]
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.hyphenated().fmt(formatter)
            }
        }

        impl FromStr for $name {
            type Err = IdentityError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_str(&self.to_string())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = String::deserialize(deserializer)?;
                Self::parse(&raw).map_err(de::Error::custom)
            }
        }
    };
}

uuid_v7_id!(ObjectId, "object");
uuid_v7_id!(ArtifactId, "artifact");
uuid_v7_id!(DerivationId, "derivation");
uuid_v7_id!(FindingId, "finding");
uuid_v7_id!(ReviewItemId, "review item");
uuid_v7_id!(RetrievalRequestId, "retrieval request");
uuid_v7_id!(EvidenceId, "evidence");
uuid_v7_id!(VaultId, "vault");
uuid_v7_id!(KeyId, "key");
uuid_v7_id!(InkDocumentId, "ink document");
uuid_v7_id!(InkLayerId, "ink layer");
uuid_v7_id!(InkStrokeId, "ink stroke");

/// 실제 byte content를 식별하는 SHA-256 content identity입니다.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlobId([u8; 32]);

impl BlobId {
    /// 이미 계산된 SHA-256 digest를 content identity로 감쌉니다.
    ///
    /// streaming writer처럼 전체 content를 메모리에 보관하지 않는 adapter가 사용합니다.
    #[must_use]
    pub const fn from_sha256_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// `sha256:<64 lowercase hex>` 형식만 허용합니다.
    ///
    /// # Errors
    ///
    /// algorithm prefix, 길이 또는 lowercase hexadecimal 형식이 다르면
    /// [`IdentityError::InvalidBlobId`]를 반환합니다.
    pub fn parse(raw: &str) -> Result<Self, IdentityError> {
        let Some(encoded) = raw.strip_prefix(SHA256_PREFIX) else {
            return Err(IdentityError::InvalidBlobId(raw.to_owned()));
        };
        if encoded.len() != SHA256_HEX_LENGTH
            || !encoded
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(IdentityError::InvalidBlobId(raw.to_owned()));
        }

        let mut digest = [0_u8; 32];
        hex::decode_to_slice(encoded, &mut digest)
            .map_err(|_| IdentityError::InvalidBlobId(raw.to_owned()))?;
        Ok(Self(digest))
    }

    #[must_use]
    pub fn digest(content: &[u8]) -> Self {
        Self(Sha256::digest(content).into())
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub fn storage_key(&self) -> String {
        hex::encode(self.0)
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{SHA256_PREFIX}{}", hex::encode(self.0))
    }
}

impl FromStr for BlobId {
    type Err = IdentityError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for BlobId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for BlobId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

/// 검증된 IANA media type 문자열입니다.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MediaType(String);

impl MediaType {
    /// MIME parser가 허용하는 canonical media type만 보존합니다.
    ///
    /// # Errors
    ///
    /// 빈 값이거나 MIME 문법으로 parse할 수 없으면 [`IdentityError`]를 반환합니다.
    pub fn parse(raw: &str) -> Result<Self, IdentityError> {
        let parsed = raw
            .parse::<mime::Mime>()
            .map_err(|_| IdentityError::InvalidMediaType(raw.to_owned()))?;
        Ok(Self(parsed.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MediaType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for MediaType {
    type Err = IdentityError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for MediaType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MediaType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum IdentityError {
    #[error("{kind} id is not a valid UUID: {value}")]
    InvalidUuid { kind: &'static str, value: String },
    #[error("{kind} id must be UUIDv7: {value}")]
    UuidV7Required { kind: &'static str, value: String },
    #[error("blob id must use 'sha256:' followed by 64 lowercase hexadecimal characters: {0}")]
    InvalidBlobId(String),
    #[error("invalid media type: {0}")]
    InvalidMediaType(String),
}

#[cfg(test)]
mod tests {
    use serde_json::{from_str, to_string};

    use super::{ArtifactId, BlobId, IdentityError, KeyId, MediaType, ObjectId, VaultId};

    const UUID_V7: &str = "01985000-0000-7000-8000-000000000001";
    const UUID_V4: &str = "550e8400-e29b-41d4-a716-446655440000";
    const BLOB_ID: &str = "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    #[test]
    fn uuid_id_types_require_version_seven() {
        assert_eq!(
            ObjectId::parse(UUID_V7).expect("UUIDv7").to_string(),
            UUID_V7
        );
        assert!(matches!(
            ArtifactId::parse(UUID_V4),
            Err(IdentityError::UuidV7Required {
                kind: "artifact",
                ..
            })
        ));
        assert!(matches!(
            ObjectId::parse("not-a-uuid"),
            Err(IdentityError::InvalidUuid { kind: "object", .. })
        ));
    }

    #[test]
    fn generated_object_ids_are_uuid_v7() {
        assert_eq!(ObjectId::generate().as_uuid().get_version_num(), 7);
    }

    #[test]
    fn generated_vault_and_key_ids_are_uuid_v7() {
        assert_eq!(VaultId::generate().as_uuid().get_version_num(), 7);
        assert_eq!(KeyId::generate().as_uuid().get_version_num(), 7);
    }

    #[test]
    fn uuid_ids_serialize_as_canonical_strings() {
        let id = ObjectId::parse(UUID_V7).expect("UUIDv7");
        assert_eq!(to_string(&id).expect("serialize"), format!("\"{UUID_V7}\""));
        assert_eq!(
            from_str::<ObjectId>(&format!("\"{UUID_V7}\"")).expect("deserialize"),
            id
        );
    }

    #[test]
    fn blob_ids_require_canonical_sha256_and_round_trip() {
        let blob_id = BlobId::parse(BLOB_ID).expect("valid blob id");
        assert_eq!(blob_id.to_string(), BLOB_ID);
        assert_eq!(
            from_str::<BlobId>(&to_string(&blob_id).expect("serialize")).expect("deserialize"),
            blob_id
        );
        assert_eq!(blob_id.storage_key(), &BLOB_ID[7..]);
    }

    #[test]
    fn blob_ids_reject_uppercase_wrong_length_and_algorithm() {
        assert!(BlobId::parse(&BLOB_ID.to_uppercase()).is_err());
        assert!(BlobId::parse("sha256:ab").is_err());
        assert!(BlobId::parse(&BLOB_ID.replacen("sha256:", "sha512:", 1)).is_err());
    }

    #[test]
    fn blob_digest_uses_sha256() {
        assert_eq!(
            BlobId::digest(b"KnowledgeOS").to_string(),
            "sha256:f0c640db7f14fe010f99f7f39383d4d3c8cd8c303a7c9375139e474515693ba3"
        );
        assert_eq!(
            BlobId::from_sha256_digest(*BlobId::digest(b"KnowledgeOS").as_bytes()),
            BlobId::digest(b"KnowledgeOS")
        );
    }

    #[test]
    fn media_type_is_parsed_and_canonicalized() {
        let media_type = MediaType::parse("Audio/WebM; CODECS=opus").expect("valid MIME");
        assert_eq!(media_type.as_str(), "audio/webm; codecs=opus");
        assert!(MediaType::parse("audio").is_err());
    }
}
