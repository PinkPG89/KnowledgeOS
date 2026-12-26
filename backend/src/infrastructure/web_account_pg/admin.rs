use serde_json::json;
use uuid::Uuid;

use crate::application::web_access::{
    AuditEventRecord, CreateInviteRequest, CreatedInvite, HostedAuthError, HostedUserRecord,
    InvitePreview, InviteRecord, RegisterPendingRequest, RegisterWithInviteRequest,
    UpdateUserOutcome, UpdateUserRequest, hosted, passwords,
};

use super::{
    PgAuthStore,
    mapping::{
        INVITE_SELECT_COLS, USER_SELECT_COLS, insert_audit_tx, map_pg_err, parse_role,
        row_to_invite, row_to_user,
    },
};

impl PgAuthStore {
    pub(super) fn peek_invite_impl(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError> {
        let digest =
            hosted::invite_token_digest(raw_token).ok_or(HostedAuthError::InvalidInvite)?;
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT invite_id, suggested_user_id, display_name, doc_role, scope_root,
                            auto_create_user_folder,
                            to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.invitations
                     WHERE token_sha256 = $1
                       AND consumed_at IS NULL
                       AND revoked_at IS NULL
                       AND expires_at > NOW()",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidInvite)?;
            let raw_doc_role: String =
                row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            Ok(InvitePreview {
                invite_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                suggested_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                display_name: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                doc_role: parse_role(&raw_doc_role)?,
                scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
                auto_create_user_folder: row
                    .try_get(5)
                    .map_err(|_| HostedAuthError::Unavailable)?,
                expires_at: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
            })
        })
    }

    pub(super) fn register_with_invite_impl(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError> {
        hosted::validate_user_id(&request.user_id)?;
        let digest = hosted::invite_token_digest(&request.invite_token)
            .ok_or(HostedAuthError::InvalidInvite)?;
        let password_hash = hosted::hash_hosted_password(&request.password)?;
        let requested_display = request
            .display_name
            .as_deref()
            .map(hosted::validate_display_name)
            .transpose()?;
        let digest_slice: &[u8] = &digest;
        let kdf_version = passwords::CURRENT_KDF_VERSION;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let invite_row = tx
                .query_opt(
                    "SELECT invite_id, display_name, doc_role, scope_root,
                            auto_create_user_folder, storage_quota_bytes
                     FROM knowledgeos_auth.invitations
                     WHERE token_sha256 = $1
                       AND consumed_at IS NULL
                       AND revoked_at IS NULL
                       AND expires_at > NOW()
                     FOR UPDATE",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidInvite)?;

            let invite_id: String = invite_row
                .try_get(0)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let inv_display: String = invite_row
                .try_get(1)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let raw_doc_role: String = invite_row
                .try_get(2)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let inv_scope: String = invite_row
                .try_get(3)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let auto_folder: bool = invite_row
                .try_get(4)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let quota: Option<i64> = invite_row
                .try_get(5)
                .map_err(|_| HostedAuthError::Unavailable)?;

            let (display_name, scope_root) = hosted::resolve_invite_display_and_scope(
                &request.user_id,
                requested_display.clone(),
                &inv_display,
                &inv_scope,
                auto_folder,
            );

            let insert_sql = format!(
                "INSERT INTO knowledgeos_auth.users
                    (id, display_name, platform_role, status, doc_role, scope_root,
                     password_hash, kdf_version, storage_quota_bytes)
                 VALUES ($1, $2, 'user', 'active', $3, $4, $5, $6, $7)
                 RETURNING {USER_SELECT_COLS}"
            );
            let user_row = tx
                .query_one(
                    &insert_sql,
                    &[
                        &request.user_id,
                        &display_name,
                        &raw_doc_role,
                        &scope_root,
                        &password_hash,
                        &kdf_version,
                        &quota,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;

            tx.execute(
                "UPDATE knowledgeos_auth.invitations
                 SET consumed_by = $1, consumed_at = NOW()
                 WHERE invite_id = $2",
                &[&request.user_id, &invite_id],
            )
            .map_err(|err| map_pg_err(&err))?;

            insert_audit_tx(
                &mut tx,
                Some(&request.user_id),
                Some(&request.user_id),
                "user_registered",
                &json!({
                    "mode": "invite",
                    "invite_id": invite_id,
                    "doc_role": raw_doc_role,
                    "scope_root": scope_root,
                    "auto_create_user_folder": auto_folder,
                }),
            )?;

            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok((row_to_user(&user_row)?, auto_folder))
        })
    }

    pub(super) fn register_pending_approval_impl(
        &self,
        request: &RegisterPendingRequest,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        hosted::validate_user_id(&request.user_id)?;
        let display_name = hosted::validate_display_name(&request.display_name)?;
        let final_display = if display_name.is_empty() {
            request.user_id.clone()
        } else {
            display_name
        };
        let password_hash = hosted::hash_hosted_password(&request.password)?;
        let kdf_version = passwords::CURRENT_KDF_VERSION;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let insert_sql = format!(
                "INSERT INTO knowledgeos_auth.users
                    (id, display_name, platform_role, status, doc_role, scope_root,
                     password_hash, kdf_version)
                 VALUES ($1, $2, 'user', 'pending_approval', 'reader', '', $3, $4)
                 RETURNING {USER_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &insert_sql,
                    &[
                        &request.user_id,
                        &final_display,
                        &password_hash,
                        &kdf_version,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            insert_audit_tx(
                &mut tx,
                Some(&request.user_id),
                Some(&request.user_id),
                "user_registered",
                &json!({ "mode": "pending_approval" }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_user(&row)
        })
    }

    pub(super) fn create_invite_impl(
        &self,
        actor_user_id: &str,
        request: &CreateInviteRequest,
    ) -> Result<CreatedInvite, HostedAuthError> {
        let validated = hosted::validate_create_invite(request)?;
        let raw_token = hosted::generate_hex_secret()?;
        let digest = hosted::invite_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let digest_slice: &[u8] = &digest;
        let invite_id = Uuid::now_v7().to_string();
        let doc_role_str = request.doc_role.as_str();

        let record = self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let sql = format!(
                "INSERT INTO knowledgeos_auth.invitations
                    (invite_id, token_sha256, suggested_user_id, display_name, doc_role,
                     scope_root, auto_create_user_folder, storage_quota_bytes, created_by, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, NOW() + ($10::bigint * INTERVAL '1 hour'))
                 RETURNING {INVITE_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &sql,
                    &[
                        &invite_id,
                        &digest_slice,
                        &request.suggested_user_id,
                        &validated.display_name,
                        &doc_role_str,
                        &validated.scope_root,
                        &request.auto_create_user_folder,
                        &request.storage_quota_bytes,
                        &actor_user_id,
                        &validated.expires_in_hours,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                request.suggested_user_id.as_deref(),
                "invite_created",
                &json!({
                    "invite_id": invite_id,
                    "doc_role": doc_role_str,
                    "scope_root": validated.scope_root,
                    "auto_create_user_folder": request.auto_create_user_folder,
                }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_invite(&row)
        })?;

        Ok(CreatedInvite { record, raw_token })
    }

    pub(super) fn list_invites_impl(&self) -> Result<Vec<InviteRecord>, HostedAuthError> {
        let sql = format!(
            "SELECT {INVITE_SELECT_COLS} FROM knowledgeos_auth.invitations ORDER BY created_at DESC LIMIT 200"
        );
        self.with_client(|client| {
            let rows = client.query(&sql, &[]).map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_invite).collect()
        })
    }

    pub(super) fn revoke_invite_impl(
        &self,
        actor_user_id: &str,
        invite_id: &str,
    ) -> Result<(), HostedAuthError> {
        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let changed = tx
                .execute(
                    "UPDATE knowledgeos_auth.invitations
                     SET revoked_at = NOW()
                     WHERE invite_id = $1 AND revoked_at IS NULL AND consumed_at IS NULL",
                    &[&invite_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            if changed == 0 {
                return Err(HostedAuthError::InviteNotFound);
            }
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                None,
                "invite_revoked",
                &json!({ "invite_id": invite_id }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })
    }

    pub(super) fn list_users_impl(&self) -> Result<Vec<HostedUserRecord>, HostedAuthError> {
        let sql = format!("SELECT {USER_SELECT_COLS} FROM knowledgeos_auth.users ORDER BY id ASC");
        self.with_client(|client| {
            let rows = client.query(&sql, &[]).map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_user).collect()
        })
    }

    pub(super) fn update_user_impl(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        patch: &UpdateUserRequest,
    ) -> Result<UpdateUserOutcome, HostedAuthError> {
        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let select_sql = format!(
                "SELECT {USER_SELECT_COLS} FROM knowledgeos_auth.users WHERE id = $1 FOR UPDATE"
            );
            let existing_row = tx
                .query_opt(&select_sql, &[&target_user_id])
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::UserNotFound)?;
            let existing = row_to_user(&existing_row)?;
            let resolved = hosted::resolve_user_patch(&existing, patch)?;

            if resolved.needs_last_admin_check {
                let remaining: i64 = tx
                    .query_one(
                        "SELECT COUNT(*) FROM knowledgeos_auth.users
                         WHERE id <> $1 AND status = 'active' AND platform_role = 'ops_admin'",
                        &[&target_user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?
                    .try_get(0)
                    .map_err(|_| HostedAuthError::Unavailable)?;
                hosted::ensure_remaining_active_admin(usize::try_from(remaining).unwrap_or(0))?;
            }

            let status_str = resolved.next_status.as_str();
            let platform_str = resolved.next_platform.as_str();
            let doc_role_str = resolved.next_doc_role.as_str();
            let update_sql = format!(
                "UPDATE knowledgeos_auth.users
                 SET display_name = $2,
                     platform_role = $3,
                     status = $4,
                     doc_role = $5,
                     scope_root = $6,
                     storage_quota_bytes = $7,
                     updated_at = NOW(),
                     disabled_at = CASE
                         WHEN $4 = 'disabled' THEN COALESCE(disabled_at, NOW())
                         ELSE NULL
                     END
                 WHERE id = $1
                 RETURNING {USER_SELECT_COLS}"
            );
            let updated_row = tx
                .query_one(
                    &update_sql,
                    &[
                        &target_user_id,
                        &resolved.next_display,
                        &platform_str,
                        &status_str,
                        &doc_role_str,
                        &resolved.next_scope,
                        &resolved.next_quota,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            let updated = row_to_user(&updated_row)?;
            let (revoked_sessions, revoked_api_tokens) = apply_user_update_side_effects(
                &mut tx,
                actor_user_id,
                target_user_id,
                &resolved,
            )?;

            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(UpdateUserOutcome {
                user: updated,
                became_disabled: resolved.status_transition
                    == hosted::UserStatusTransition::Disabled,
                revoked_sessions,
                revoked_api_tokens,
            })
        })
    }

    pub(super) fn list_audit_events_impl(
        &self,
        limit: usize,
        before_seq: Option<i64>,
    ) -> Result<Vec<AuditEventRecord>, HostedAuthError> {
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        self.with_client(|client| {
            let rows = match before_seq {
                Some(cursor) => client.query(
                    "SELECT seq, actor_user_id, target_user_id, action, details_json::text,
                            to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.audit_events
                     WHERE seq < $1
                     ORDER BY seq DESC
                     LIMIT $2",
                    &[&cursor, &limit_i64],
                ),
                None => client.query(
                    "SELECT seq, actor_user_id, target_user_id, action, details_json::text,
                            to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.audit_events
                     ORDER BY seq DESC
                     LIMIT $1",
                    &[&limit_i64],
                ),
            }
            .map_err(|err| map_pg_err(&err))?;

            rows.into_iter()
                .map(|row| {
                    let raw_json: String =
                        row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
                    let details = serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({}));
                    Ok(AuditEventRecord {
                        seq: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                        actor_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                        target_user_id: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                        action: row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?,
                        details,
                        occurred_at: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
                    })
                })
                .collect()
        })
    }
}

fn apply_user_update_side_effects(
    tx: &mut postgres::Transaction<'_>,
    actor_user_id: &str,
    target_user_id: &str,
    resolved: &hosted::ResolvedUserPatch,
) -> Result<(u64, u64), HostedAuthError> {
    let platform_str = resolved.next_platform.as_str();
    let doc_role_str = resolved.next_doc_role.as_str();
    let mut revoked_sessions = 0_u64;
    let mut revoked_api_tokens = 0_u64;

    match resolved.status_transition {
        hosted::UserStatusTransition::Disabled => {
            revoked_sessions = tx
                .execute(
                    "UPDATE knowledgeos_auth.web_sessions
                     SET revoked_at = NOW()
                     WHERE user_id = $1 AND revoked_at IS NULL",
                    &[&target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            revoked_api_tokens = tx
                .execute(
                    "UPDATE knowledgeos_auth.api_tokens
                     SET revoked_at = NOW()
                     WHERE user_id = $1 AND revoked_at IS NULL",
                    &[&target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            insert_audit_tx(
                tx,
                Some(actor_user_id),
                Some(target_user_id),
                "user_disabled",
                &json!({
                    "revoked_sessions": revoked_sessions,
                    "revoked_api_tokens": revoked_api_tokens,
                }),
            )?;
        }
        hosted::UserStatusTransition::Approved => {
            insert_audit_tx(
                tx,
                Some(actor_user_id),
                Some(target_user_id),
                "user_approved",
                &json!({
                    "doc_role": doc_role_str,
                    "scope_root": resolved.next_scope,
                }),
            )?;
        }
        hosted::UserStatusTransition::Enabled => {
            insert_audit_tx(
                tx,
                Some(actor_user_id),
                Some(target_user_id),
                "user_enabled",
                &json!({
                    "doc_role": doc_role_str,
                    "scope_root": resolved.next_scope,
                }),
            )?;
        }
        hosted::UserStatusTransition::Unchanged => {}
    }

    if resolved.role_or_scope_changed
        && resolved.status_transition != hosted::UserStatusTransition::Approved
    {
        insert_audit_tx(
            tx,
            Some(actor_user_id),
            Some(target_user_id),
            "role_updated",
            &json!({
                "platform_role": platform_str,
                "doc_role": doc_role_str,
                "scope_root": resolved.next_scope,
            }),
        )?;
    }

    Ok((revoked_sessions, revoked_api_tokens))
}
