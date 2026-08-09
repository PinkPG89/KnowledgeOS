use thiserror::Error;

use crate::domain::{key_lifecycle::KeyPurpose, knowledge_object::identity::VaultId};

/// 사용자가 승인하는 native key 변경 종류입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyProvisioningAction {
    Provision,
    Rotate,
}

impl KeyProvisioningAction {
    #[must_use]
    pub const fn confirmation_verb(self) -> &'static str {
        match self {
            Self::Provision => "PROVISION",
            Self::Rotate => "ROTATE",
        }
    }
}

/// UI 또는 local command가 사용자에게 보여줄 non-secret 변경 요청입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyProvisioningRequest {
    vault_id: VaultId,
    purpose: KeyPurpose,
    action: KeyProvisioningAction,
}

impl KeyProvisioningRequest {
    #[must_use]
    pub const fn new(
        vault_id: VaultId,
        purpose: KeyPurpose,
        action: KeyProvisioningAction,
    ) -> Self {
        Self {
            vault_id,
            purpose,
            action,
        }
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
    pub const fn action(&self) -> KeyProvisioningAction {
        self.action
    }

    /// local command에서 사용자가 그대로 입력해야 하는 confirmation phrase입니다.
    #[must_use]
    pub fn required_confirmation(&self) -> String {
        format!(
            "{} {} {}",
            self.action.confirmation_verb(),
            self.vault_id,
            self.purpose.as_str()
        )
    }

    /// 정확한 confirmation phrase를 단발성 approval capability로 바꿉니다.
    ///
    /// 공백 정규화나 대소문자 변환을 하지 않습니다. 이 확인은 사용자를 인증하지 않으므로
    /// trusted local command/UI adapter만 호출해야 하며 startup/background worker는 호출하지
    /// 않아야 합니다.
    ///
    /// # Errors
    ///
    /// 입력이 정확히 일치하지 않으면 fail-closed합니다.
    pub fn confirm(
        self,
        supplied_confirmation: &str,
    ) -> Result<ExplicitKeyProvisioningApproval, KeyProvisioningApprovalError> {
        if supplied_confirmation != self.required_confirmation() {
            return Err(KeyProvisioningApprovalError::ConfirmationMismatch);
        }
        Ok(ExplicitKeyProvisioningApproval { request: self })
    }
}

/// 한 번의 service 호출에서 소유권이 소비되는 명시적 승인 capability입니다.
///
/// 의도적으로 `Clone`, `Copy`, `Serialize`, `Deserialize`를 구현하지 않습니다. HTTP API에서
/// 사용할 때는 이 타입을 client가 직접 만들게 하지 않고 authenticated server-side challenge를
/// 소비해 생성해야 합니다.
#[derive(Eq, PartialEq)]
pub struct ExplicitKeyProvisioningApproval {
    request: KeyProvisioningRequest,
}

impl ExplicitKeyProvisioningApproval {
    #[must_use]
    pub const fn request(&self) -> &KeyProvisioningRequest {
        &self.request
    }

    pub(crate) const fn into_request(self) -> KeyProvisioningRequest {
        self.request
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum KeyProvisioningApprovalError {
    #[error("native key operation confirmation did not match the required phrase")]
    ConfirmationMismatch,
}

#[cfg(test)]
mod tests {
    use super::{KeyProvisioningAction, KeyProvisioningApprovalError, KeyProvisioningRequest};
    use crate::domain::{key_lifecycle::KeyPurpose, knowledge_object::identity::VaultId};

    #[test]
    fn exact_confirmation_creates_matching_single_use_capability() {
        let vault_id = VaultId::parse("01985000-0000-7000-8000-000000000001").expect("vault");
        let request = KeyProvisioningRequest::new(
            vault_id,
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Provision,
        );
        let phrase = request.required_confirmation();
        assert_eq!(
            phrase,
            "PROVISION 01985000-0000-7000-8000-000000000001 protected_index"
        );

        let approval = request.confirm(&phrase).expect("approval");
        assert_eq!(approval.request(), &request);
    }

    #[test]
    fn normalization_typo_and_wrong_action_fail_closed() {
        let request = KeyProvisioningRequest::new(
            VaultId::generate(),
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Rotate,
        );
        let phrase = request.required_confirmation();
        for invalid in [
            phrase.to_lowercase(),
            format!(" {phrase}"),
            phrase.replace("ROTATE", "PROVISION"),
        ] {
            assert!(matches!(
                request.confirm(&invalid),
                Err(KeyProvisioningApprovalError::ConfirmationMismatch)
            ));
        }
    }
}
