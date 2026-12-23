use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{application::web_access::WebAccess, state::AppState};

use super::{
    protocol::{
        ERR_INVALID_PARAMS, ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, JSONRPC_VERSION,
        JsonRpcRequest, JsonRpcResponse, negotiate_protocol_version,
    },
    tools::{call_tool, list_tools},
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    #[serde(default)]
    protocol_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CallToolParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

/// 단일 JSON-RPC 2.0 MCP 요청을 처리합니다.
///
/// JSON-RPC notification(`id` 없음)이면 `None`을 반환합니다.
pub async fn handle_message(
    state: &AppState,
    access: &WebAccess,
    raw: Value,
) -> Option<JsonRpcResponse> {
    let Ok(request) = serde_json::from_value::<JsonRpcRequest>(raw) else {
        return Some(JsonRpcResponse::error(
            Value::Null,
            ERR_INVALID_REQUEST,
            "invalid JSON-RPC 2.0 request object",
        ));
    };

    if request.jsonrpc != JSONRPC_VERSION {
        return request
            .id
            .map(|id| JsonRpcResponse::error(id, ERR_INVALID_REQUEST, "jsonrpc must be '2.0'"));
    }

    // Notifications (no id)
    let id = request.id?;

    match request.method.as_str() {
        "initialize" => Some(JsonRpcResponse::success(
            id,
            build_initialize_result(access, request.params),
        )),
        "ping" => Some(JsonRpcResponse::success(id, json!({}))),
        "tools/list" => {
            let definitions = list_tools(access);
            Some(JsonRpcResponse::success(
                id,
                json!({ "tools": definitions }),
            ))
        }
        "tools/call" => Some(handle_tools_call(state, access, id, request.params).await),
        other => Some(JsonRpcResponse::error(
            id,
            ERR_METHOD_NOT_FOUND,
            format!("method not found: {other}"),
        )),
    }
}

fn build_initialize_result(access: &WebAccess, params: Option<Value>) -> Value {
    let params: InitializeParams = params
        .map(serde_json::from_value)
        .transpose()
        .ok()
        .flatten()
        .unwrap_or(InitializeParams {
            protocol_version: None,
        });
    let negotiated = negotiate_protocol_version(params.protocol_version.as_deref());
    let scope_desc = access
        .root
        .as_ref()
        .map_or_else(|| "entire Vault".to_owned(), |r| format!("folder '{r}'"));
    let mode_desc = if access.can_edit() {
        "read and write (base_hash required for update_note)"
    } else {
        "read-only"
    };
    json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": "knowledgeos-mcp",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": format!(
            "KnowledgeOS built-in MCP server. Active scope: {scope_desc}; permissions: {mode_desc}. Always call fetch before update_note to obtain base_hash."
        )
    })
}

async fn handle_tools_call(
    state: &AppState,
    access: &WebAccess,
    id: Value,
    raw_params: Option<Value>,
) -> JsonRpcResponse {
    let Some(raw_params) = raw_params else {
        return JsonRpcResponse::error(id, ERR_INVALID_PARAMS, "missing params for tools/call");
    };
    let Ok(params) = serde_json::from_value::<CallToolParams>(raw_params) else {
        return JsonRpcResponse::error(id, ERR_INVALID_PARAMS, "invalid params for tools/call");
    };
    let started = Instant::now();
    if let Ok(result) = call_tool(state, access, &params.name, params.arguments).await {
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::info!(
            target: "knowledgeos_audit",
            account = %access.id,
            role = ?access.role,
            scope = access.root.as_ref().map_or("", |root| root.as_str()),
            tool = %params.name,
            is_error = result.is_error,
            duration_ms,
            "mcp tool call completed"
        );
        let result_json = serde_json::to_value(result).unwrap_or_else(|_| json!({}));
        JsonRpcResponse::success(id, result_json)
    } else {
        tracing::warn!(
            target: "knowledgeos_audit",
            account = %access.id,
            role = ?access.role,
            tool = %params.name,
            "mcp unknown tool call rejected"
        );
        JsonRpcResponse::error(
            id,
            ERR_METHOD_NOT_FOUND,
            format!("unknown tool '{}'", params.name),
        )
    }
}
