use postgres::{Row, error::SqlState};
use serde_json::Value;

use crate::application::web_access::{
    AccountStatus, ApiTokenRecord, HostedAuthError, HostedUserRecord, InviteRecord, PlatformRole,
    Role,
};

pub(super) const USER_SELECT_COLS: &str = "\
    id, display_name, platform_role, status, vault_id, doc_role, scope_root, \
    storage_quota_bytes, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(disabled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

pub(super) const INVITE_SELECT_COLS: &str = "\
    invite_id, suggested_user_id, display_name, doc_role, scope_root, \
    auto_create_user_folder, storage_quota_bytes, created_by, \
    to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    consumed_by, \
    to_char(consumed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    CASE \
        WHEN consumed_at IS NOT NULL THEN 'consumed' \
        WHEN revoked_at IS NOT NULL THEN 'revoked' \
        WHEN expires_at <= NOW() THEN 'expired' \
        ELSE 'active' \
    END";

pub(super) const API_TOKEN_SELECT_COLS: &str = "\
    token_id, user_id, label, doc_role, scope_root, \
    to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(last_used_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

pub(super) fn parse_role(role: &str) -> Result<Role, HostedAuthError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(HostedAuthError::Unavailable),
    }
}

pub(super) fn parse_platform_role(role: &str) -> Result<PlatformRole, HostedAuthError> {
    match role {
        "user" => Ok(PlatformRole::User),
        "ops_admin" => Ok(PlatformRole::OpsAdmin),
        _ => Err(HostedAuthError::Unavailable),
    }
}

pub(super) fn parse_status(status: &str) -> Result<AccountStatus, HostedAuthError> {
    match status {
        "pending_approval" => Ok(AccountStatus::PendingApproval),
        "active" => Ok(AccountStatus::Active),
        "disabled" => Ok(AccountStatus::Disabled),
        _ => Err(HostedAuthError::Unavailable),
    }
}

pub(super) fn row_to_user(row: &Row) -> Result<HostedUserRecord, HostedAuthError> {
    let raw_platform: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
    let raw_status: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    let raw_doc_role: String = row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(HostedUserRecord {
        id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        display_name: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        platform_role: parse_platform_role(&raw_platform)?,
        status: parse_status(&raw_status)?,
        vault_id: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        storage_quota_bytes: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
        updated_at: row.try_get(9).map_err(|_| HostedAuthError::Unavailable)?,
        disabled_at: row.try_get(10).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

pub(super) fn row_to_invite(row: &Row) -> Result<InviteRecord, HostedAuthError> {
    let raw_doc_role: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(InviteRecord {
        invite_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        suggested_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        display_name: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        auto_create_user_folder: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
        storage_quota_bytes: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        created_by: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        expires_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
        consumed_by: row.try_get(9).map_err(|_| HostedAuthError::Unavailable)?,
        consumed_at: row.try_get(10).map_err(|_| HostedAuthError::Unavailable)?,
        revoked_at: row.try_get(11).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(12).map_err(|_| HostedAuthError::Unavailable)?,
        status: row.try_get(13).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

pub(super) fn row_to_api_token(row: &Row) -> Result<ApiTokenRecord, HostedAuthError> {
    let raw_doc_role: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(ApiTokenRecord {
        token_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        label: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        expires_at: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
        last_used_at: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        revoked_at: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

pub(super) fn map_pg_err(err: &postgres::Error) -> HostedAuthError {
    if err.code() == Some(&SqlState::UNIQUE_VIOLATION) {
        HostedAuthError::AccountAlreadyExists
    } else {
        tracing::error!(%err, "PostgreSQL hosted auth query failed");
        HostedAuthError::Unavailable
    }
}

pub(super) fn insert_audit_tx(
    tx: &mut postgres::Transaction<'_>,
    actor_user_id: Option<&str>,
    target_user_id: Option<&str>,
    action: &str,
    details: &Value,
) -> Result<(), HostedAuthError> {
    let serialized = serde_json::to_string(details).map_err(|_| HostedAuthError::Unavailable)?;
    tx.execute(
        "INSERT INTO knowledgeos_auth.audit_events (actor_user_id, target_user_id, action, details_json)
         VALUES ($1, $2, $3, $4::text::jsonb)",
        &[&actor_user_id, &target_user_id, &action, &serialized],
    )
    .map_err(|err| map_pg_err(&err))?;
    Ok(())
}
