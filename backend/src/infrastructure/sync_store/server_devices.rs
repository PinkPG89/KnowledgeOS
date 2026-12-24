use rusqlite::{OptionalExtension, params};
use zeroize::Zeroizing;

use crate::{
    application::key_lifecycle_service::KeyMaterialGenerator,
    domain::sync::{DeviceId, validate_device_name},
    infrastructure::os_random_key_generator::OsRandomKeyGenerator,
};

use super::{
    AuthenticatedDevice, RegisteredDevice, SyncStore, SyncStoreError, hash_device_token,
    load_meta_tx, now_rfc3339,
};

impl SyncStore {
    /// 계정에 바인딩된 동기화 기기를 등록하고 1회만 반환되는 32-byte 기기 토큰을 발급합니다.
    ///
    /// # Errors
    ///
    /// 기기 이름 검증, 난수 생성 또는 DB 기록에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn register_device(
        &self,
        account_id: &str,
        raw_device_name: &str,
    ) -> Result<RegisteredDevice, SyncStoreError> {
        let device_name = validate_device_name(raw_device_name)?;
        let raw_bytes = OsRandomKeyGenerator
            .generate()
            .map_err(|err| SyncStoreError::Integrity(format!("CSPRNG failed: {err}")))?;
        let token = Zeroizing::new(hex::encode(raw_bytes.as_ref()));
        let token_sha256 = hash_device_token(&token);
        let device_id = DeviceId::generate();
        let now = now_rfc3339();

        let conn = self.lock_conn()?;
        let meta = load_meta_tx(&conn)?;
        conn.execute(
            "INSERT INTO sync_devices (device_id, account_id, device_name, token_sha256, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                device_id.to_string(),
                account_id,
                device_name,
                token_sha256,
                now,
            ],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        Ok(RegisteredDevice {
            sync_vault_id: meta.sync_vault_id,
            log_generation: meta.log_generation,
            device_id,
            account_id: account_id.to_owned(),
            device_name,
            device_token: token,
        })
    }

    /// 등록된 기기의 접근 자격을 즉시 폐기합니다.
    ///
    /// # Errors
    ///
    /// 기기가 존재하지 않거나 다른 계정의 기기이면 [`SyncStoreError::UnauthorizedDevice`]를 반환합니다.
    pub fn revoke_device(
        &self,
        account_id: &str,
        device_id: DeviceId,
    ) -> Result<(), SyncStoreError> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE sync_devices
                 SET revoked_at = ?1
                 WHERE device_id = ?2 AND account_id = ?3 AND revoked_at IS NULL",
                params![now_rfc3339(), device_id.to_string(), account_id],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if changed == 0 {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        Ok(())
    }

    /// 특정 계정에 등록된 모든 활성 동기화 기기의 접근 자격을 즉시 일괄 폐기합니다.
    ///
    /// 계정 비활성화(`disabled`) 시 기존 동기화 기기가 추가 요청을 수행하지 못하도록 차단합니다.
    ///
    /// # Errors
    ///
    /// DB 업데이트에 실패하면 [`SyncStoreError::Database`]를 반환합니다.
    pub fn revoke_all_devices_for_account(
        &self,
        account_id: &str,
    ) -> Result<usize, SyncStoreError> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE sync_devices
                 SET revoked_at = ?1
                 WHERE account_id = ?2 AND revoked_at IS NULL",
                params![now_rfc3339(), account_id],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(changed)
    }

    /// Bearer 기기 토큰을 검증하고 활성(미폐기) 기기 정보를 반환합니다.
    ///
    /// # Errors
    ///
    /// 토큰이 잘못되었거나 기기가 폐기되었으면 [`SyncStoreError::UnauthorizedDevice`]를 반환합니다.
    pub fn authenticate_device(&self, token: &str) -> Result<AuthenticatedDevice, SyncStoreError> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        let digest = hash_device_token(token);
        let conn = self.lock_conn()?;
        let row: Option<(String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT device_id, account_id, device_name, revoked_at
                 FROM sync_devices
                 WHERE token_sha256 = ?1",
                params![digest],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let Some((raw_id, account_id, device_name, revoked_at)) = row else {
            return Err(SyncStoreError::UnauthorizedDevice);
        };
        if revoked_at.is_some() {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        Ok(AuthenticatedDevice {
            device_id: DeviceId::parse(&raw_id)?,
            account_id,
            device_name,
        })
    }

    /// 웹 세션 쿠키 인증과 결합된 `X-KnowledgeOS-Device-Id` 기기 소유권과 미폐기 상태를 검증합니다.
    ///
    /// 브라우저 PWA가 장기 `device_token`을 `IndexedDB`에 평문 저장하지 않고도
    /// `HttpOnly` 세션 쿠키와 등록된 `device_id`로 안전하게 동기화할 수 있게 합니다.
    ///
    /// # Errors
    ///
    /// 기기가 존재하지 않거나 다른 계정 소유이거나 폐기되었으면 [`SyncStoreError::UnauthorizedDevice`]를 반환합니다.
    pub fn authenticate_session_device(
        &self,
        account_id: &str,
        device_id: DeviceId,
    ) -> Result<AuthenticatedDevice, SyncStoreError> {
        let conn = self.lock_conn()?;
        let row: Option<(String, String, Option<String>)> = conn
            .query_row(
                "SELECT account_id, device_name, revoked_at
                 FROM sync_devices
                 WHERE device_id = ?1 AND account_id = ?2",
                params![device_id.to_string(), account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let Some((stored_account, device_name, revoked_at)) = row else {
            return Err(SyncStoreError::UnauthorizedDevice);
        };
        if revoked_at.is_some() {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        Ok(AuthenticatedDevice {
            device_id,
            account_id: stored_account,
            device_name,
        })
    }
}
