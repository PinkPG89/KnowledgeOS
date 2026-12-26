use std::time::Duration;

use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::application::web_access::{
    AccountStatus, ApiTokenRecord, CreateApiTokenRequest, CreatedApiToken, HostedAuthError,
    HostedAuthOutcome, WebAccess, hosted, passwords,
};

use super::{
    PgAuthStore,
    mapping::{
        API_TOKEN_SELECT_COLS, insert_audit_tx, map_pg_err, parse_platform_role, parse_role,
        parse_status, row_to_api_token,
    },
};

impl PgAuthStore {
    pub(super) fn authenticate_password_impl(
        &self,
        user_id: &str,
        password: &str,
    ) -> Result<HostedAuthOutcome, HostedAuthError> {
        let row_data: Option<(String, String, String, String, String)> =
            self.with_client(|client| {
                let row = client
                    .query_opt(
                        "SELECT status, platform_role, doc_role, scope_root, password_hash
                         FROM knowledgeos_auth.users
                         WHERE id = $1",
                        &[&user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?;
                match row {
                    Some(r) => Ok(Some((
                        r.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(3).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
                    ))),
                    None => Ok(None),
                }
            })?;

        let hash = row_data
            .as_ref()
            .map_or(self.dummy_password_hash.as_str(), |d| d.4.as_str());
        let verified = passwords::verify_password(password, hash);
        let Some((raw_status, raw_platform, raw_doc_role, scope_root, _)) = row_data else {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        };
        if !verified {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        }
        match parse_status(&raw_status)? {
            AccountStatus::Active => {
                let access = hosted::access_from_fields(
                    user_id.to_owned(),
                    parse_role(&raw_doc_role)?,
                    &scope_root,
                    parse_platform_role(&raw_platform)?,
                )?;
                Ok(HostedAuthOutcome::Active(access))
            }
            AccountStatus::PendingApproval => Ok(HostedAuthOutcome::PendingApproval),
            AccountStatus::Disabled => Ok(HostedAuthOutcome::Disabled),
        }
    }

    pub(super) fn issue_session_impl(
        &self,
        user_id: &str,
        previous_token: Option<&str>,
        ttl: Duration,
    ) -> Result<Zeroizing<String>, HostedAuthError> {
        let token = hosted::generate_hex_secret()?;
        let digest = hosted::hosted_session_digest(&token).ok_or(HostedAuthError::Unavailable)?;
        let prev_digest = previous_token.and_then(hosted::hosted_session_digest);
        let session_id = Uuid::now_v7().to_string();
        let ttl_secs = i64::try_from(ttl.as_secs()).unwrap_or(8 * 3600);
        let digest_slice: &[u8] = &digest;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            if let Some(prev) = prev_digest {
                let prev_slice: &[u8] = &prev;
                tx.execute(
                    "UPDATE knowledgeos_auth.web_sessions
                     SET revoked_at = NOW()
                     WHERE token_sha256 = $1 AND revoked_at IS NULL",
                    &[&prev_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            }
            tx.execute(
                "INSERT INTO knowledgeos_auth.web_sessions
                    (session_id, user_id, token_sha256, expires_at)
                 VALUES ($1, $2, $3, NOW() + ($4::bigint * INTERVAL '1 second'))",
                &[&session_id, &user_id, &digest_slice, &ttl_secs],
            )
            .map_err(|err| map_pg_err(&err))?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })?;
        Ok(token)
    }

    pub(super) fn resolve_session_impl(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, HostedAuthError> {
        let digest = hosted::hosted_session_digest(token).ok_or(HostedAuthError::InvalidSession)?;
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT s.session_id, u.id, u.doc_role, u.scope_root, u.platform_role
                     FROM knowledgeos_auth.web_sessions s
                     JOIN knowledgeos_auth.users u ON u.id = s.user_id
                     WHERE s.token_sha256 = $1
                       AND s.revoked_at IS NULL
                       AND s.expires_at > NOW()
                       AND u.status = 'active'",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidSession)?;
            let session_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let user_id: String = row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            if expected_account.is_some_and(|exp| exp != user_id) {
                return Err(HostedAuthError::InvalidSession);
            }
            let raw_doc_role: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            let scope_root: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
            let _ = client.execute(
                "UPDATE knowledgeos_auth.web_sessions
                 SET last_seen_at = NOW()
                 WHERE session_id = $1 AND last_seen_at < NOW() - INTERVAL '1 minute'",
                &[&session_id],
            );
            hosted::access_from_fields(
                user_id,
                parse_role(&raw_doc_role)?,
                &scope_root,
                parse_platform_role(&raw_platform)?,
            )
        })
    }

    pub(super) fn revoke_session_impl(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), HostedAuthError> {
        let Some(digest) = token.and_then(hosted::hosted_session_digest) else {
            return Ok(());
        };
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT user_id FROM knowledgeos_auth.web_sessions WHERE token_sha256 = $1",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            if let Some(row) = row {
                let user_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
                if expected_account.is_some_and(|exp| exp != user_id) {
                    return Err(HostedAuthError::InvalidSession);
                }
                client
                    .execute(
                        "UPDATE knowledgeos_auth.web_sessions
                         SET revoked_at = NOW()
                         WHERE token_sha256 = $1 AND revoked_at IS NULL",
                        &[&digest_slice],
                    )
                    .map_err(|err| map_pg_err(&err))?;
            }
            Ok(())
        })
    }

    pub(super) fn resolve_active_access_impl(
        &self,
        user_id: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError> {
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT doc_role, scope_root, platform_role
                     FROM knowledgeos_auth.users
                     WHERE id = $1 AND status = 'active'",
                    &[&user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let raw_doc_role: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let scope_root: String = row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            Ok(Some(hosted::access_from_fields(
                user_id.to_owned(),
                parse_role(&raw_doc_role)?,
                &scope_root,
                parse_platform_role(&raw_platform)?,
            )?))
        })
    }

    pub(super) fn authenticate_api_token_impl(
        &self,
        expected_account: Option<&str>,
        raw_token: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError> {
        let Some(digest) = hosted::api_token_digest(raw_token) else {
            return Ok(None);
        };
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT t.token_id, t.doc_role, t.scope_root,
                            u.id, u.doc_role, u.scope_root, u.platform_role
                     FROM knowledgeos_auth.api_tokens t
                     JOIN knowledgeos_auth.users u ON u.id = t.user_id
                     WHERE t.token_sha256 = $1
                       AND t.revoked_at IS NULL
                       AND (t.expires_at IS NULL OR t.expires_at > NOW())
                       AND u.status = 'active'",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let token_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_token_role: String =
                row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            let token_scope_root: String =
                row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            let user_id: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            if expected_account.is_some_and(|exp| exp != user_id) {
                return Ok(None);
            }
            let raw_user_role: String =
                row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
            let user_scope_root: String =
                row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String =
                row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?;

            let user_access = hosted::access_from_fields(
                user_id,
                parse_role(&raw_user_role)?,
                &user_scope_root,
                parse_platform_role(&raw_platform)?,
            )?;
            let effective = hosted::intersect_token_access(
                &user_access,
                parse_role(&raw_token_role)?,
                &token_scope_root,
            )?;
            if effective.is_some() {
                let _ = client.execute(
                    "UPDATE knowledgeos_auth.api_tokens SET last_used_at = NOW() WHERE token_id = $1",
                    &[&token_id],
                );
            }
            Ok(effective)
        })
    }

    pub(super) fn create_api_token_impl(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        request: &CreateApiTokenRequest,
    ) -> Result<CreatedApiToken, HostedAuthError> {
        let label = hosted::validate_token_label(&request.label)?;
        let expires_days = hosted::validate_token_expiry_days(request.expires_in_days)?;
        let raw_token = hosted::generate_api_token_secret()?;
        let digest = hosted::api_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let digest_slice: &[u8] = &digest;
        let token_id = Uuid::now_v7().to_string();
        let doc_role_str = request.doc_role.as_str();

        let record = self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let user_row = tx
                .query_opt(
                    "SELECT status, doc_role, scope_root, platform_role
                     FROM knowledgeos_auth.users WHERE id = $1",
                    &[&target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::UserNotFound)?;
            let raw_status: String = user_row
                .try_get(0)
                .map_err(|_| HostedAuthError::Unavailable)?;
            if parse_status(&raw_status)? != AccountStatus::Active {
                return Err(HostedAuthError::InvalidInput("target account is not active"));
            }
            let raw_user_role: String = user_row
                .try_get(1)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let user_scope: String = user_row
                .try_get(2)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = user_row
                .try_get(3)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let user_access = hosted::access_from_fields(
                target_user_id.to_owned(),
                parse_role(&raw_user_role)?,
                &user_scope,
                parse_platform_role(&raw_platform)?,
            )?;
            let scope_root = hosted::ensure_token_within_owner_scope(
                &user_access,
                request.doc_role,
                &request.scope_root,
            )?;

            let sql = format!(
                "INSERT INTO knowledgeos_auth.api_tokens
                    (token_id, user_id, label, token_sha256, doc_role, scope_root, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6,
                    CASE WHEN $7::bigint IS NULL THEN NULL ELSE NOW() + ($7::bigint * INTERVAL '1 day') END)
                 RETURNING {API_TOKEN_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &sql,
                    &[
                        &token_id,
                        &target_user_id,
                        &label,
                        &digest_slice,
                        &doc_role_str,
                        &scope_root,
                        &expires_days,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;

            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                Some(target_user_id),
                "api_token_created",
                &json!({
                    "token_id": token_id,
                    "label": label,
                    "doc_role": doc_role_str,
                    "scope_root": scope_root,
                }),
            )?;

            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_api_token(&row)
        })?;

        Ok(CreatedApiToken { record, raw_token })
    }

    pub(super) fn list_api_tokens_impl(
        &self,
        target_user_id: &str,
    ) -> Result<Vec<ApiTokenRecord>, HostedAuthError> {
        let sql = format!(
            "SELECT {API_TOKEN_SELECT_COLS}
             FROM knowledgeos_auth.api_tokens
             WHERE user_id = $1
             ORDER BY created_at DESC"
        );
        self.with_client(|client| {
            let rows = client
                .query(&sql, &[&target_user_id])
                .map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_api_token).collect()
        })
    }

    pub(super) fn revoke_api_token_impl(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        token_id: &str,
    ) -> Result<(), HostedAuthError> {
        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let changed = tx
                .execute(
                    "UPDATE knowledgeos_auth.api_tokens
                     SET revoked_at = NOW()
                     WHERE token_id = $1 AND user_id = $2 AND revoked_at IS NULL",
                    &[&token_id, &target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            if changed == 0 {
                return Err(HostedAuthError::TokenNotFound);
            }
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                Some(target_user_id),
                "api_token_revoked",
                &json!({ "token_id": token_id }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })
    }
}
