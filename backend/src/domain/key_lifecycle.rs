//! 비밀 key material과 분리된 Vault key lifecycle 계약입니다.
//!
//! 이 모듈은 OS keyring, SQLite 또는 암호화 구현에 의존하지 않습니다. 저장 adapter와
//! provisioning service는 이 타입들이 검증한 metadata만 다룹니다.

use serde::{Deserialize, Deserializer, Serialize, de};
use thiserror::Error;

use super::knowledge_object::{
    identity::{KeyId, VaultId},
    manifest::Timestamp,
};

/// 서로 key material을 재사용해서는 안 되는 암호화 목적입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyPurpose {
    /// 재생성 가능한 protected object index payload를 보호합니다.
    ProtectedIndex,
    /// 향후 object별 data-encryption key를 wrapping하는 Vault root key입니다.
    VaultKeyEncryption,
}

impl KeyPurpose {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProtectedIndex => "protected_index",
            Self::VaultKeyEncryption => "vault_key_encryption",
        }
    }

    /// durable metadata의 canonical purpose를 해석합니다.
    ///
    /// # Errors
    ///
    /// 지원하지 않는 purpose이면 [`KeyLifecycleError::UnknownKeyPurpose`]를 반환합니다.
    pub fn parse_stored(raw: &str) -> Result<Self, KeyLifecycleError> {
        match raw {
            "protected_index" => Ok(Self::ProtectedIndex),
            "vault_key_encryption" => Ok(Self::VaultKeyEncryption),
            _ => Err(KeyLifecycleError::UnknownKeyPurpose),
        }
    }
}

/// 비밀값이 아닌 key lifecycle 상태입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    Provisioning,
    Active,
    Retiring,
    Retired,
    Lost,
}

impl KeyState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provisioning => "provisioning",
            Self::Active => "active",
            Self::Retiring => "retiring",
            Self::Retired => "retired",
            Self::Lost => "lost",
        }
    }

    /// durable metadata의 canonical state를 해석합니다.
    ///
    /// # Errors
    ///
    /// 지원하지 않는 state이면 [`KeyLifecycleError::UnknownKeyState`]를 반환합니다.
    pub fn parse_stored(raw: &str) -> Result<Self, KeyLifecycleError> {
        match raw {
            "provisioning" => Ok(Self::Provisioning),
            "active" => Ok(Self::Active),
            "retiring" => Ok(Self::Retiring),
            "retired" => Ok(Self::Retired),
            "lost" => Ok(Self::Lost),
            _ => Err(KeyLifecycleError::UnknownKeyState),
        }
    }

    fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Provisioning, Self::Active)
                | (Self::Active, Self::Retiring)
                | (Self::Retiring, Self::Retired)
                | (
                    Self::Provisioning | Self::Active | Self::Retiring | Self::Retired,
                    Self::Lost
                )
        )
    }
}

/// key material을 포함하지 않는 durable lifecycle metadata입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KeyMetadata {
    vault_id: VaultId,
    key_id: KeyId,
    purpose: KeyPurpose,
    state: KeyState,
    created_at: Timestamp,
    state_changed_at: Timestamp,
    revision: u64,
}

impl KeyMetadata {
    /// 아직 publish되지 않은 새 key의 최초 metadata를 만듭니다.
    #[must_use]
    pub const fn provisioning(
        vault_id: VaultId,
        key_id: KeyId,
        purpose: KeyPurpose,
        created_at: Timestamp,
    ) -> Self {
        Self {
            vault_id,
            key_id,
            purpose,
            state: KeyState::Provisioning,
            created_at,
            state_changed_at: created_at,
            revision: 1,
        }
    }

    /// durable adapter가 저장된 필드에서 metadata를 복원합니다.
    ///
    /// # Errors
    ///
    /// revision과 timestamp 불변식이 유효하지 않으면 거부합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn try_from_stored(
        vault_id: VaultId,
        key_id: KeyId,
        purpose: KeyPurpose,
        state: KeyState,
        created_at: Timestamp,
        state_changed_at: Timestamp,
        revision: u64,
    ) -> Result<Self, KeyLifecycleError> {
        let metadata = Self {
            vault_id,
            key_id,
            purpose,
            state,
            created_at,
            state_changed_at,
            revision,
        };
        metadata.validate()?;
        Ok(metadata)
    }

    /// 허용된 다음 상태로 이동한 새 metadata 값을 반환합니다.
    ///
    /// # Errors
    ///
    /// lifecycle graph에 없는 전이, 역행하는 timestamp 또는 revision overflow를 거부합니다.
    pub fn transitioned(
        mut self,
        next: KeyState,
        changed_at: Timestamp,
    ) -> Result<Self, KeyLifecycleError> {
        if !self.state.can_transition_to(next) {
            return Err(KeyLifecycleError::InvalidStateTransition {
                from: self.state,
                to: next,
            });
        }
        if changed_at < self.state_changed_at {
            return Err(KeyLifecycleError::TimestampMovedBackwards);
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(KeyLifecycleError::RevisionOverflow)?;
        self.state = next;
        self.state_changed_at = changed_at;
        Ok(self)
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn key_id(&self) -> KeyId {
        self.key_id
    }

    #[must_use]
    pub const fn purpose(&self) -> KeyPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn state(&self) -> KeyState {
        self.state
    }

    #[must_use]
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub const fn state_changed_at(&self) -> Timestamp {
        self.state_changed_at
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    fn validate(&self) -> Result<(), KeyLifecycleError> {
        if self.revision == 0 {
            return Err(KeyLifecycleError::ZeroRevision);
        }
        if self.state_changed_at < self.created_at {
            return Err(KeyLifecycleError::TimestampMovedBackwards);
        }
        if self.state == KeyState::Provisioning
            && (self.revision != 1 || self.state_changed_at != self.created_at)
        {
            return Err(KeyLifecycleError::InvalidProvisioningMetadata);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyMetadataDto {
    vault_id: VaultId,
    key_id: KeyId,
    purpose: KeyPurpose,
    state: KeyState,
    created_at: Timestamp,
    state_changed_at: Timestamp,
    revision: u64,
}

impl<'de> Deserialize<'de> for KeyMetadata {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let dto = KeyMetadataDto::deserialize(deserializer)?;
        let metadata = Self {
            vault_id: dto.vault_id,
            key_id: dto.key_id,
            purpose: dto.purpose,
            state: dto.state,
            created_at: dto.created_at,
            state_changed_at: dto.state_changed_at,
            revision: dto.revision,
        };
        metadata.validate().map_err(de::Error::custom)?;
        Ok(metadata)
    }
}

/// `(Vault, purpose)`별 현재 write key를 가리키는 non-secret pointer입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveKeyPointer {
    vault_id: VaultId,
    purpose: KeyPurpose,
    key_id: KeyId,
    generation: u64,
}

impl ActiveKeyPointer {
    /// active metadata와 일치하는 pointer를 만듭니다.
    ///
    /// `generation`은 metadata revision과 별개인 compare-and-swap token입니다.
    ///
    /// # Errors
    ///
    /// metadata가 `Active`가 아니거나 generation이 0이면 거부합니다.
    pub fn try_bind(metadata: &KeyMetadata, generation: u64) -> Result<Self, KeyLifecycleError> {
        if metadata.state != KeyState::Active {
            return Err(KeyLifecycleError::KeyIsNotActive(metadata.state));
        }
        if generation == 0 {
            return Err(KeyLifecycleError::ZeroGeneration);
        }
        Ok(Self {
            vault_id: metadata.vault_id,
            purpose: metadata.purpose,
            key_id: metadata.key_id,
            generation,
        })
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn purpose(&self) -> KeyPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn key_id(&self) -> KeyId {
        self.key_id
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveKeyPointerDto {
    vault_id: VaultId,
    purpose: KeyPurpose,
    key_id: KeyId,
    generation: u64,
}

impl<'de> Deserialize<'de> for ActiveKeyPointer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let dto = ActiveKeyPointerDto::deserialize(deserializer)?;
        if dto.generation == 0 {
            return Err(de::Error::custom(KeyLifecycleError::ZeroGeneration));
        }
        Ok(Self {
            vault_id: dto.vault_id,
            purpose: dto.purpose,
            key_id: dto.key_id,
            generation: dto.generation,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum KeyLifecycleError {
    #[error("key state cannot transition from {from:?} to {to:?}")]
    InvalidStateTransition { from: KeyState, to: KeyState },
    #[error("key lifecycle timestamp cannot move backwards")]
    TimestampMovedBackwards,
    #[error("key metadata revision must be greater than zero")]
    ZeroRevision,
    #[error("provisioning key metadata must remain at its initial revision and timestamp")]
    InvalidProvisioningMetadata,
    #[error("key metadata revision overflowed")]
    RevisionOverflow,
    #[error("active key pointer requires an Active key, found {0:?}")]
    KeyIsNotActive(KeyState),
    #[error("active key pointer generation must be greater than zero")]
    ZeroGeneration,
    #[error("stored key purpose is unknown")]
    UnknownKeyPurpose,
    #[error("stored key state is unknown")]
    UnknownKeyState,
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json, to_value};

    use super::{ActiveKeyPointer, KeyLifecycleError, KeyMetadata, KeyPurpose, KeyState};
    use crate::domain::knowledge_object::{
        identity::{KeyId, VaultId},
        manifest::Timestamp,
    };

    const VAULT_ID: &str = "01985000-0000-7000-8000-000000000001";
    const KEY_ID: &str = "01985000-0000-7000-8000-000000000002";

    fn timestamp(raw: &str) -> Timestamp {
        Timestamp::parse(raw).expect("valid timestamp")
    }

    fn provisioning() -> KeyMetadata {
        KeyMetadata::provisioning(
            VaultId::parse(VAULT_ID).expect("vault id"),
            KeyId::parse(KEY_ID).expect("key id"),
            KeyPurpose::ProtectedIndex,
            timestamp("2026-08-04T01:00:00Z"),
        )
    }

    #[test]
    fn valid_lifecycle_increments_revision_and_binds_active_pointer() {
        let active = provisioning()
            .transitioned(KeyState::Active, timestamp("2026-08-04T01:01:00Z"))
            .expect("activate");
        assert_eq!(active.revision(), 2);
        assert_eq!(active.state(), KeyState::Active);

        let pointer = ActiveKeyPointer::try_bind(&active, 1).expect("active pointer");
        assert_eq!(pointer.vault_id(), active.vault_id());
        assert_eq!(pointer.key_id(), active.key_id());
        assert_eq!(pointer.purpose(), active.purpose());
        assert_eq!(pointer.generation(), 1);

        let retired = active
            .transitioned(KeyState::Retiring, timestamp("2026-08-04T01:02:00Z"))
            .expect("retiring")
            .transitioned(KeyState::Retired, timestamp("2026-08-04T01:03:00Z"))
            .expect("retired");
        assert_eq!(retired.revision(), 4);
    }

    #[test]
    fn invalid_state_transitions_and_timestamp_regression_are_rejected() {
        assert!(matches!(
            provisioning().transitioned(KeyState::Retired, timestamp("2026-08-04T01:01:00Z")),
            Err(KeyLifecycleError::InvalidStateTransition { .. })
        ));
        assert_eq!(
            provisioning().transitioned(KeyState::Active, timestamp("2026-08-04T00:59:00Z")),
            Err(KeyLifecycleError::TimestampMovedBackwards)
        );

        let lost = provisioning()
            .transitioned(KeyState::Lost, timestamp("2026-08-04T01:01:00Z"))
            .expect("lost");
        assert!(matches!(
            lost.transitioned(KeyState::Active, timestamp("2026-08-04T01:02:00Z")),
            Err(KeyLifecycleError::InvalidStateTransition { .. })
        ));
    }

    #[test]
    fn active_pointer_rejects_unpublished_key_and_zero_generation() {
        assert_eq!(
            ActiveKeyPointer::try_bind(&provisioning(), 1),
            Err(KeyLifecycleError::KeyIsNotActive(KeyState::Provisioning))
        );
        let active = provisioning()
            .transitioned(KeyState::Active, timestamp("2026-08-04T01:01:00Z"))
            .expect("active");
        assert_eq!(
            ActiveKeyPointer::try_bind(&active, 0),
            Err(KeyLifecycleError::ZeroGeneration)
        );
    }

    #[test]
    fn validated_metadata_and_pointer_round_trip() {
        let active = provisioning()
            .transitioned(KeyState::Active, timestamp("2026-08-04T01:01:00Z"))
            .expect("active");
        let decoded: KeyMetadata = from_value(to_value(&active).expect("serialize metadata"))
            .expect("deserialize metadata");
        assert_eq!(decoded, active);

        let pointer = ActiveKeyPointer::try_bind(&active, 7).expect("pointer");
        let decoded: ActiveKeyPointer = from_value(to_value(&pointer).expect("serialize pointer"))
            .expect("deserialize pointer");
        assert_eq!(decoded, pointer);
    }

    #[test]
    fn deserialization_rejects_invalid_metadata_invariants() {
        let base = json!({
            "vault_id": VAULT_ID,
            "key_id": KEY_ID,
            "purpose": "protected_index",
            "state": "provisioning",
            "created_at": "2026-08-04T01:00:00Z",
            "state_changed_at": "2026-08-04T01:01:00Z",
            "revision": 2
        });
        assert!(from_value::<KeyMetadata>(base).is_err());

        let pointer = json!({
            "vault_id": VAULT_ID,
            "key_id": KEY_ID,
            "purpose": "protected_index",
            "generation": 0
        });
        assert!(from_value::<ActiveKeyPointer>(pointer).is_err());
    }
}
