use std::{
    collections::HashSet,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::Connection;
use time::OffsetDateTime;

use crate::{
    domain::{
        knowledge_object::identity::{BlobId, ObjectId},
        path::{AttachmentPath, CanonicalPath, MarkdownPath},
        sync::{
            DeviceId, EntityId, EntityKind, LinkedMarkdownUpdate, OperationId, SyncConflictDetails,
            SyncOperationPayload, validate_content_hash, validate_portable_sync_path,
        },
    },
    infrastructure::{
        blob_store::BlobStore,
        object_storage::{
            KnowledgeObjectStorage, ObjectStorageError, PublishInkRequest, UpdateInkRequest,
        },
        vault::VaultRoot,
    },
};

use super::{
    SyncStoreError, now_rfc3339, scope_allows_path,
    server_db::{
        EntityMutation, ensure_no_case_path_collision_tx, load_entity_by_id_tx,
        object_virtual_sync_path, resolve_or_create_parents, write_atomic_file,
    },
};

pub(super) struct ApplyContext<'a> {
    pub tx: &'a Connection,
    pub vault: &'a VaultRoot,
    pub blobs: &'a BlobStore,
    pub object_storage: Option<&'a Arc<dyn KnowledgeObjectStorage>>,
    pub max_markdown_bytes: u64,
    pub max_attachment_bytes: u64,
    pub account_id: &'a str,
    pub device_id: DeviceId,
    pub scope: Option<&'a CanonicalPath>,
    pub operation_id: OperationId,
}

pub(super) fn dispatch_operation(
    ctx: &ApplyContext<'_>,
    payload: &SyncOperationPayload,
) -> Result<Vec<EntityMutation>, SyncStoreError> {
    match payload {
        SyncOperationPayload::Create {
            entity_id,
            kind,
            path,
            content_utf8,
            blob_id,
        } => Ok(vec![apply_create(
            ctx,
            *entity_id,
            *kind,
            path,
            content_utf8.as_deref(),
            blob_id.as_deref(),
        )?]),
        SyncOperationPayload::Replace {
            entity_id,
            base_revision,
            base_hash,
            content_utf8,
        } => Ok(vec![apply_replace_markdown(
            ctx,
            *entity_id,
            *base_revision,
            base_hash,
            content_utf8,
        )?]),
        SyncOperationPayload::ReplaceAttachment {
            entity_id,
            base_revision,
            base_hash,
            blob_id,
        } => Ok(vec![apply_replace_attachment(
            ctx,
            *entity_id,
            *base_revision,
            base_hash,
            blob_id,
        )?]),
        SyncOperationPayload::Move {
            entity_id,
            base_revision,
            from_path,
            to_path,
        } => Ok(vec![apply_move(
            ctx,
            *entity_id,
            *base_revision,
            from_path,
            to_path,
        )?]),
        SyncOperationPayload::MoveWithLinks {
            entity_id,
            base_revision,
            from_path,
            to_path,
            link_updates,
        } => apply_move_with_links(
            ctx,
            *entity_id,
            *base_revision,
            from_path,
            to_path,
            link_updates,
        ),
        SyncOperationPayload::Trash {
            entity_id,
            base_revision,
            expected_path,
        } => Ok(vec![apply_trash(
            ctx,
            *entity_id,
            *base_revision,
            expected_path,
        )?]),
        SyncOperationPayload::Restore {
            entity_id,
            base_revision,
            target_path,
        } => Ok(vec![apply_restore(
            ctx,
            *entity_id,
            *base_revision,
            target_path.as_deref(),
        )?]),
        SyncOperationPayload::UpsertInkObject {
            object_id,
            base_revision,
            base_manifest_hash,
            path,
            ink_document_json,
        } => Ok(vec![apply_upsert_ink_object(
            ctx,
            *object_id,
            *base_revision,
            base_manifest_hash.as_deref(),
            path,
            ink_document_json,
        )?]),
    }
}

fn apply_create(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    kind: EntityKind,
    raw_path: &str,
    content_utf8: Option<&str>,
    raw_blob_id: Option<&str>,
) -> Result<EntityMutation, SyncStoreError> {
    if kind == EntityKind::KnowledgeObject {
        return Err(SyncStoreError::Integrity(
            "use upsert_ink_object to create knowledge objects".into(),
        ));
    }
    let canonical = validate_portable_sync_path(raw_path, kind)?;
    if !scope_allows_path(ctx.scope, canonical.as_str()) {
        return Err(SyncStoreError::Forbidden);
    }
    if let Some(existing) = load_entity_by_id_tx(ctx.tx, entity_id)? {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "entity_id already exists".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(ctx.tx, canonical.as_str(), None)?;

    let (content_hash, size_bytes) = match kind {
        EntityKind::Markdown => {
            let body = content_utf8.unwrap_or("");
            if body.len() as u64 > ctx.max_markdown_bytes {
                return Err(SyncStoreError::PayloadTooLarge);
            }
            let target = resolve_or_create_parents(ctx.vault, &canonical)?;
            ensure_target_absent(&target, &canonical)?;
            write_atomic_file(&target, body.as_bytes())?;
            let stored = ctx.blobs.store(Cursor::new(body.as_bytes()))?;
            (Some(stored.blob_id.to_string()), stored.size_bytes)
        }
        EntityKind::Attachment => {
            let blob_id = parse_required_blob_id(raw_blob_id)?;
            let bytes = read_verified_uploaded_blob(ctx.blobs, blob_id, ctx.max_attachment_bytes)?;
            let target = resolve_or_create_parents(ctx.vault, &canonical)?;
            ensure_target_absent(&target, &canonical)?;
            write_atomic_file(&target, &bytes)?;
            (Some(blob_id.to_string()), bytes.len() as u64)
        }
        EntityKind::Folder => {
            let target = resolve_or_create_parents(ctx.vault, &canonical)?;
            fs::create_dir_all(&target)?;
            (None, 0)
        }
        EntityKind::KnowledgeObject => unreachable!(),
    };

    Ok(EntityMutation {
        entity_id,
        kind,
        path: canonical.to_string(),
        revision: 1,
        content_hash,
        size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn apply_replace_markdown(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    base_hash: &str,
    content_utf8: &str,
) -> Result<EntityMutation, SyncStoreError> {
    validate_content_hash(base_hash)?;
    if content_utf8.len() as u64 > ctx.max_markdown_bytes {
        return Err(SyncStoreError::PayloadTooLarge);
    }
    let existing = load_entity_by_id_tx(ctx.tx, entity_id)?
        .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if !scope_allows_path(ctx.scope, &existing.path) {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.kind != EntityKind::Markdown {
        return Err(SyncStoreError::Integrity(
            "replace operation only supports markdown entities".into(),
        ));
    }
    ensure_matching_base(&existing, base_revision, base_hash)?;
    let canonical = MarkdownPath::parse(&existing.path)?.as_canonical().clone();
    let target = resolve_or_create_parents(ctx.vault, &canonical)?;
    write_atomic_file(&target, content_utf8.as_bytes())?;
    let stored = ctx.blobs.store(Cursor::new(content_utf8.as_bytes()))?;

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: existing.path,
        revision: existing.revision.saturating_add(1),
        content_hash: Some(stored.blob_id.to_string()),
        size_bytes: stored.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn apply_replace_attachment(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    base_hash: &str,
    raw_blob_id: &str,
) -> Result<EntityMutation, SyncStoreError> {
    validate_content_hash(base_hash)?;
    let blob_id = parse_required_blob_id(Some(raw_blob_id))?;
    let bytes = read_verified_uploaded_blob(ctx.blobs, blob_id, ctx.max_attachment_bytes)?;

    let existing = load_entity_by_id_tx(ctx.tx, entity_id)?
        .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if !scope_allows_path(ctx.scope, &existing.path) {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.kind != EntityKind::Attachment {
        return Err(SyncStoreError::Integrity(
            "replace_attachment requires an attachment entity".into(),
        ));
    }
    ensure_matching_base(&existing, base_revision, base_hash)?;

    let canonical = AttachmentPath::parse(&existing.path)?
        .as_canonical()
        .clone();
    let target = resolve_or_create_parents(ctx.vault, &canonical)?;
    write_atomic_file(&target, &bytes)?;

    Ok(EntityMutation {
        entity_id,
        kind: EntityKind::Attachment,
        path: existing.path,
        revision: existing.revision.saturating_add(1),
        content_hash: Some(blob_id.to_string()),
        size_bytes: bytes.len() as u64,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn apply_move(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    from_path: &str,
    to_path: &str,
) -> Result<EntityMutation, SyncStoreError> {
    let (existing, src, dst, to_canonical) =
        validate_move_plan(ctx, entity_id, base_revision, from_path, to_path)?;
    fs::rename(&src, &dst)?;

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: to_canonical.to_string(),
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

struct PreparedLinkedUpdate {
    entity_id: EntityId,
    path: String,
    next_revision: u64,
    target_file: PathBuf,
    backup_bytes: Vec<u8>,
    new_bytes: Vec<u8>,
}

fn apply_move_with_links(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    from_path: &str,
    to_path: &str,
    link_updates: &[LinkedMarkdownUpdate],
) -> Result<Vec<EntityMutation>, SyncStoreError> {
    let (existing, src, dst, to_canonical) =
        validate_move_plan(ctx, entity_id, base_revision, from_path, to_path)?;

    let mut seen_ids = HashSet::new();
    seen_ids.insert(entity_id);
    let mut prepared = Vec::with_capacity(link_updates.len());

    for item in link_updates {
        if !seen_ids.insert(item.entity_id) {
            return Err(SyncStoreError::Integrity(
                "duplicate entity_id in move_with_links bundle".into(),
            ));
        }
        validate_content_hash(&item.base_hash)?;
        if item.content_utf8.len() as u64 > ctx.max_markdown_bytes {
            return Err(SyncStoreError::PayloadTooLarge);
        }
        let linked = load_entity_by_id_tx(ctx.tx, item.entity_id)?
            .ok_or(SyncStoreError::EntityNotFound(item.entity_id))?;
        if !scope_allows_path(ctx.scope, &linked.path) {
            return Err(SyncStoreError::Forbidden);
        }
        if linked.kind != EntityKind::Markdown {
            return Err(SyncStoreError::Integrity(
                "linked update target must be markdown".into(),
            ));
        }
        ensure_matching_base(&linked, item.base_revision, &item.base_hash)?;

        let linked_canonical = MarkdownPath::parse(&linked.path)?.as_canonical().clone();
        let target_file = resolve_or_create_parents(ctx.vault, &linked_canonical)?;
        let backup_bytes = fs::read(&target_file)?;
        prepared.push(PreparedLinkedUpdate {
            entity_id: item.entity_id,
            path: linked.path,
            next_revision: linked.revision.saturating_add(1),
            target_file,
            backup_bytes,
            new_bytes: item.content_utf8.as_bytes().to_vec(),
        });
    }

    // Move primary file first, then apply all linked markdown files with full rollback on error.
    fs::rename(&src, &dst)?;
    let mut written_indices: Vec<usize> = Vec::with_capacity(prepared.len());
    for (idx, item) in prepared.iter().enumerate() {
        if let Err(err) = write_atomic_file(&item.target_file, &item.new_bytes) {
            for rollback_idx in written_indices.into_iter().rev() {
                let prev = &prepared[rollback_idx];
                let _ = write_atomic_file(&prev.target_file, &prev.backup_bytes);
            }
            let _ = fs::rename(&dst, &src);
            return Err(err);
        }
        written_indices.push(idx);
    }

    let now = now_rfc3339();
    let mut mutations = Vec::with_capacity(1 + prepared.len());
    mutations.push(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: to_canonical.to_string(),
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now.clone(),
    });

    for item in prepared {
        let stored = ctx.blobs.store(Cursor::new(item.new_bytes.as_slice()))?;
        mutations.push(EntityMutation {
            entity_id: item.entity_id,
            kind: EntityKind::Markdown,
            path: item.path,
            revision: item.next_revision,
            content_hash: Some(stored.blob_id.to_string()),
            size_bytes: stored.size_bytes,
            deleted: false,
            trashed_path: None,
            operation_id: Some(ctx.operation_id),
            device_id: Some(ctx.device_id),
            timestamp: now.clone(),
        });
    }

    Ok(mutations)
}

fn apply_trash(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    expected_path: &str,
) -> Result<EntityMutation, SyncStoreError> {
    let existing = load_entity_by_id_tx(ctx.tx, entity_id)?
        .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if !scope_allows_path(ctx.scope, &existing.path) {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.deleted || existing.revision != base_revision || existing.path != expected_path {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "trash base revision or path mismatch".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }

    let now = OffsetDateTime::now_utc();
    let date_prefix = format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    );
    let trashed_rel = format!("_trash/{date_prefix}/{}", existing.path);
    if existing.kind != EntityKind::KnowledgeObject {
        let src_canonical = CanonicalPath::parse(&existing.path)?;
        if let Ok(src) = ctx.vault.resolve_existing(&src_canonical) {
            let trash_canonical = CanonicalPath::parse(&trashed_rel)?;
            let dst = resolve_or_create_parents(ctx.vault, &trash_canonical)?;
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::rename(&src, &dst)?;
        }
    }

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: existing.path,
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: true,
        trashed_path: Some(trashed_rel),
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn apply_restore(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    target_path: Option<&str>,
) -> Result<EntityMutation, SyncStoreError> {
    let existing = load_entity_by_id_tx(ctx.tx, entity_id)?
        .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    let restore_raw = target_path.unwrap_or(&existing.path);
    let restore_canonical = validate_portable_sync_path(restore_raw, existing.kind)?;
    if !scope_allows_path(ctx.scope, &existing.path)
        || !scope_allows_path(ctx.scope, restore_canonical.as_str())
    {
        return Err(SyncStoreError::Forbidden);
    }
    if !existing.deleted || existing.revision != base_revision {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "restore requires deleted tombstone at matching base_revision".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(ctx.tx, restore_canonical.as_str(), Some(entity_id))?;

    if existing.kind != EntityKind::KnowledgeObject {
        let dst = resolve_or_create_parents(ctx.vault, &restore_canonical)?;
        if dst.exists() {
            return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
                reason: "restore destination already exists".into(),
                entity_id: Some(existing.entity_id),
                current_revision: Some(existing.revision),
                current_hash: existing.content_hash,
                current_path: Some(restore_canonical.as_str().to_owned()),
                deleted: Some(existing.deleted),
            })));
        }
        if let Some(trashed) = &existing.trashed_path {
            let trash_canonical = CanonicalPath::parse(trashed)?;
            let src = ctx
                .vault
                .resolve_existing(&trash_canonical)
                .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
            fs::rename(&src, &dst)?;
        }
    }

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: restore_canonical.to_string(),
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn apply_upsert_ink_object(
    ctx: &ApplyContext<'_>,
    object_id: ObjectId,
    base_revision: u64,
    base_manifest_hash: Option<&str>,
    raw_path: &str,
    ink_document_json: &str,
) -> Result<EntityMutation, SyncStoreError> {
    let storage = ctx
        .object_storage
        .ok_or_else(|| SyncStoreError::Integrity("object storage unavailable".into()))?;
    let entity_id = EntityId::from_uuid(*object_id.as_uuid());
    let canonical = validate_portable_sync_path(raw_path, EntityKind::KnowledgeObject)?;
    if !scope_allows_path(ctx.scope, canonical.as_str()) {
        return Err(SyncStoreError::Forbidden);
    }

    let scope_root = ctx.scope.map_or_else(String::new, CanonicalPath::to_string);
    let title = canonical
        .segments()
        .next_back()
        .unwrap_or("Ink Object")
        .to_owned();

    let summary = if base_revision == 0 {
        if let Ok(current) = storage.get_object(object_id, ctx.scope) {
            let current_path = object_virtual_sync_path(&current.summary);
            return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
                reason: "object_id already exists".into(),
                entity_id: Some(entity_id),
                current_revision: Some(current.summary.revision),
                current_hash: Some(current.summary.manifest_hash),
                current_path: Some(current_path),
                deleted: Some(false),
            })));
        }
        let published = storage
            .publish_ink(&PublishInkRequest {
                object_id: Some(object_id),
                idempotency_key: format!("sync-op-{}", ctx.operation_id),
                title,
                tags: Vec::new(),
                client: "knowledgeos-sync".into(),
                device_id: ctx.device_id.to_string(),
                captured_at: None,
                ink_json: ink_document_json.to_owned(),
                owner_account: ctx.account_id.to_owned(),
                scope_root,
            })
            .map_err(|err| map_object_storage_error(err, entity_id))?;
        published.summary
    } else {
        let base_hash = base_manifest_hash
            .ok_or_else(|| SyncStoreError::Integrity("base_manifest_hash is required".into()))?;
        validate_content_hash(base_hash)?;
        let current = storage
            .get_object(object_id, ctx.scope)
            .map_err(|err| map_object_storage_error(err, entity_id))?;
        if current.summary.revision != base_revision || current.summary.manifest_hash != base_hash {
            let current_path = object_virtual_sync_path(&current.summary);
            return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
                reason: "object base_revision or base_manifest_hash mismatch".into(),
                entity_id: Some(entity_id),
                current_revision: Some(current.summary.revision),
                current_hash: Some(current.summary.manifest_hash),
                current_path: Some(current_path),
                deleted: Some(false),
            })));
        }
        storage
            .update_ink(&UpdateInkRequest {
                object_id,
                base_manifest_hash: base_hash.to_owned(),
                title: current.summary.title,
                tags: current.summary.tags,
                ink_json: ink_document_json.to_owned(),
                scope: ctx.scope.cloned(),
            })
            .map_err(|err| map_object_storage_error(err, entity_id))?
    };

    Ok(EntityMutation {
        entity_id,
        kind: EntityKind::KnowledgeObject,
        path: object_virtual_sync_path(&summary),
        revision: summary.revision,
        content_hash: Some(summary.manifest_hash),
        size_bytes: summary.original_size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(ctx.operation_id),
        device_id: Some(ctx.device_id),
        timestamp: now_rfc3339(),
    })
}

fn map_object_storage_error(err: ObjectStorageError, entity_id: EntityId) -> SyncStoreError {
    match err {
        ObjectStorageError::Forbidden => SyncStoreError::Forbidden,
        ObjectStorageError::NotFound(_) => SyncStoreError::EntityNotFound(entity_id),
        ObjectStorageError::IdempotencyConflict => SyncStoreError::IdempotencyConflict,
        ObjectStorageError::Conflict {
            current_manifest_hash,
        } => SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "object manifest hash conflict".into(),
            entity_id: Some(entity_id),
            current_revision: None,
            current_hash: Some(current_manifest_hash),
            current_path: None,
            deleted: Some(false),
        })),
        other => SyncStoreError::Integrity(other.to_string()),
    }
}

fn validate_move_plan(
    ctx: &ApplyContext<'_>,
    entity_id: EntityId,
    base_revision: u64,
    from_path: &str,
    to_path: &str,
) -> Result<
    (
        crate::domain::sync::SyncEntityRecord,
        PathBuf,
        PathBuf,
        CanonicalPath,
    ),
    SyncStoreError,
> {
    let existing = load_entity_by_id_tx(ctx.tx, entity_id)?
        .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if existing.kind == EntityKind::KnowledgeObject {
        return Err(SyncStoreError::Integrity(
            "move is not supported for knowledge objects".into(),
        ));
    }
    let to_canonical = validate_portable_sync_path(to_path, existing.kind)?;
    if !scope_allows_path(ctx.scope, &existing.path)
        || !scope_allows_path(ctx.scope, to_canonical.as_str())
    {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.deleted || existing.revision != base_revision || existing.path != from_path {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "move base revision or source path mismatch".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(ctx.tx, to_canonical.as_str(), Some(entity_id))?;

    let from_canonical = CanonicalPath::parse(&existing.path)?;
    let src = ctx
        .vault
        .resolve_existing(&from_canonical)
        .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    let dst = resolve_or_create_parents(ctx.vault, &to_canonical)?;
    if dst.exists() && src != dst {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "move destination already exists".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(to_canonical.as_str().to_owned()),
            deleted: Some(false),
        })));
    }
    Ok((existing, src, dst, to_canonical))
}

fn ensure_matching_base(
    existing: &crate::domain::sync::SyncEntityRecord,
    base_revision: u64,
    base_hash: &str,
) -> Result<(), SyncStoreError> {
    if existing.deleted
        || existing.revision != base_revision
        || existing.content_hash.as_deref() != Some(base_hash)
    {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: if existing.deleted {
                "entity has been deleted (tombstone)".into()
            } else {
                "base_revision or base_hash mismatch".into()
            },
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash.clone(),
            current_path: Some(existing.path.clone()),
            deleted: Some(existing.deleted),
        })));
    }
    Ok(())
}

fn ensure_target_absent(target: &Path, canonical: &CanonicalPath) -> Result<(), SyncStoreError> {
    if target.exists() {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "target path already exists on disk".into(),
            entity_id: None,
            current_revision: None,
            current_hash: None,
            current_path: Some(canonical.as_str().to_owned()),
            deleted: Some(false),
        })));
    }
    Ok(())
}

fn parse_required_blob_id(raw: Option<&str>) -> Result<BlobId, SyncStoreError> {
    let raw = raw.ok_or_else(|| SyncStoreError::Integrity("blob_id is required".into()))?;
    BlobId::parse(raw).map_err(|_| SyncStoreError::Integrity("invalid blob_id format".into()))
}

fn read_verified_uploaded_blob(
    blobs: &BlobStore,
    blob_id: BlobId,
    max_bytes: u64,
) -> Result<Vec<u8>, SyncStoreError> {
    let path = blobs
        .resolve_verified(blob_id)
        .map_err(|_| SyncStoreError::BlobNotFound(blob_id))?;
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > max_bytes {
        return Err(SyncStoreError::PayloadTooLarge);
    }
    Ok(bytes)
}
