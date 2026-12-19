use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    domain::knowledge_object::{
        identity::{BlobId, ObjectId},
        manifest::{KnowledgeObjectType, Timestamp},
    },
    infrastructure::object_storage::{
        ObjectDetail, ObjectReconcileReport, ObjectSummary, PublishInkRequest, UpdateInkRequest,
    },
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/objects", get(list_objects))
        .route("/objects/ink", post(publish_ink))
        .route("/objects/reconcile", post(reconcile_objects))
        .route("/objects/{object_id}", get(get_object))
        .route("/objects/{object_id}/ink", put(update_ink))
        .route("/objects/{object_id}/blobs/{blob_id}", get(get_object_blob))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishInkBody {
    #[serde(default)]
    object_id: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    title: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_client")]
    client: String,
    #[serde(default = "default_device_id")]
    device_id: String,
    #[serde(default)]
    captured_at: Option<String>,
    ink_document: Value,
}

fn default_client() -> String {
    "knowledgeos-client".to_owned()
}

fn default_device_id() -> String {
    "device-default".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateInkBody {
    base_manifest_hash: String,
    title: String,
    #[serde(default)]
    tags: Vec<String>,
    ink_document: Value,
}

#[derive(Debug, Serialize)]
struct ObjectSummaryResponse {
    object_id: String,
    object_type: &'static str,
    revision: u64,
    title: String,
    tags: Vec<String>,
    owner_account: String,
    scope_root: String,
    manifest_hash: String,
    original_blob_id: String,
    original_media_type: String,
    original_size_bytes: u64,
    captured_at: String,
    received_at: String,
    updated_at: String,
}

impl From<ObjectSummary> for ObjectSummaryResponse {
    fn from(summary: ObjectSummary) -> Self {
        Self {
            object_id: summary.object_id.to_string(),
            object_type: match summary.object_type {
                KnowledgeObjectType::VoiceNote => "voice_note",
                KnowledgeObjectType::InkNote => "ink_note",
            },
            revision: summary.revision,
            title: summary.title,
            tags: summary.tags,
            owner_account: summary.owner_account,
            scope_root: summary.scope_root,
            manifest_hash: summary.manifest_hash,
            original_blob_id: summary.original_blob_id,
            original_media_type: summary.original_media_type,
            original_size_bytes: summary.original_size_bytes,
            captured_at: summary.captured_at,
            received_at: summary.received_at,
            updated_at: summary.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct PublishInkResponse {
    replayed: bool,
    object: ObjectSummaryResponse,
}

#[derive(Debug, Serialize)]
struct ObjectListResponse {
    objects: Vec<ObjectSummaryResponse>,
}

#[derive(Debug, Serialize)]
struct ObjectDetailResponse {
    object: ObjectSummaryResponse,
    manifest: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    ink_document: Option<Value>,
}

#[derive(Debug, Serialize)]
struct ReconcileResponse {
    checked: usize,
    verified: usize,
    mismatched: Vec<String>,
}

impl From<ObjectReconcileReport> for ReconcileResponse {
    fn from(report: ObjectReconcileReport) -> Self {
        Self {
            checked: report.checked,
            verified: report.verified,
            mismatched: report.mismatched,
        }
    }
}

async fn publish_ink(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<PublishInkBody>, JsonRejection>,
) -> Result<(StatusCode, Json<PublishInkResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_object_request())?;
    let idempotency_key = headers
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or(payload.idempotency_key)
        .ok_or_else(ApiError::invalid_object_request)?;
    let object_id = payload
        .object_id
        .as_deref()
        .map(ObjectId::parse)
        .transpose()
        .map_err(|_| ApiError::invalid_object_request())?;
    let captured_at = payload
        .captured_at
        .as_deref()
        .map(Timestamp::parse)
        .transpose()
        .map_err(|_| ApiError::invalid_object_request())?;
    let ink_json = serde_json::to_string(&payload.ink_document)
        .map_err(|_| ApiError::invalid_object_request())?;

    let req = PublishInkRequest {
        object_id,
        idempotency_key,
        title: payload.title,
        tags: payload.tags,
        client: payload.client,
        device_id: payload.device_id,
        captured_at,
        ink_json,
        owner_account: access.id.clone(),
        scope_root: access
            .root
            .as_ref()
            .map_or_else(String::new, ToString::to_string),
    };

    let result = tokio::task::spawn_blocking(move || storage.publish_ink(&req))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_object_storage)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        Json(PublishInkResponse {
            replayed: result.replayed,
            object: result.summary.into(),
        }),
    ))
}

async fn update_ink(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    body: Result<Json<UpdateInkBody>, JsonRejection>,
) -> Result<Json<ObjectSummaryResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let object_id = ObjectId::parse(&raw_id).map_err(|_| ApiError::invalid_object_request())?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_object_request())?;
    let ink_json = serde_json::to_string(&payload.ink_document)
        .map_err(|_| ApiError::invalid_object_request())?;
    let req = UpdateInkRequest {
        object_id,
        base_manifest_hash: payload.base_manifest_hash,
        title: payload.title,
        tags: payload.tags,
        ink_json,
        scope: access.root.clone(),
    };
    let summary = tokio::task::spawn_blocking(move || storage.update_ink(&req))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_object_storage)?;
    Ok(Json(summary.into()))
}

async fn list_objects(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<ObjectListResponse>, ApiError> {
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let scope = access.root.clone();
    let objects = tokio::task::spawn_blocking(move || storage.list_objects(scope.as_ref()))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_object_storage)?;
    Ok(Json(ObjectListResponse {
        objects: objects.into_iter().map(Into::into).collect(),
    }))
}

async fn get_object(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<Json<ObjectDetailResponse>, ApiError> {
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let object_id = ObjectId::parse(&raw_id).map_err(|_| ApiError::invalid_object_request())?;
    let scope = access.root.clone();
    let detail: ObjectDetail =
        tokio::task::spawn_blocking(move || storage.get_object(object_id, scope.as_ref()))
            .await
            .map_err(|error| ApiError::task_failure(&error))?
            .map_err(ApiError::from_object_storage)?;

    let manifest = serde_json::to_value(&detail.manifest).map_err(|_| ApiError::internal())?;
    let ink_document = detail
        .ink_document
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ApiError::internal())?;

    Ok(Json(ObjectDetailResponse {
        object: detail.summary.into(),
        manifest,
        ink_document,
    }))
}

async fn get_object_blob(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path((raw_id, raw_blob_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let object_id = ObjectId::parse(&raw_id).map_err(|_| ApiError::invalid_object_request())?;
    let blob_id = BlobId::parse(&raw_blob_id).map_err(|_| ApiError::invalid_object_request())?;
    let scope = access.root.clone();
    let payload = tokio::task::spawn_blocking(move || {
        storage.get_object_blob(object_id, blob_id, scope.as_ref())
    })
    .await
    .map_err(|error| ApiError::task_failure(&error))?
    .map_err(ApiError::from_object_storage)?;

    let content_type =
        HeaderValue::from_str(&payload.media_type).map_err(|_| ApiError::internal())?;
    let etag = HeaderValue::from_str(&format!("\"{}\"", payload.blob_id))
        .map_err(|_| ApiError::internal())?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(header::ETAG, etag)
        .body(Body::from(payload.bytes))
        .map_err(|_| ApiError::internal())
}

async fn reconcile_objects(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<ReconcileResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::object_store_unavailable)?;
    let report = tokio::task::spawn_blocking(move || storage.reconcile())
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_object_storage)?;
    Ok(Json(ReconcileResponse::from(report)))
}
