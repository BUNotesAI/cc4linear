/// MCP (Model Context Protocol) JSON-RPC endpoint for cc4linear-tools.
///
/// Implements a minimal JSON-RPC 2.0 handler that exposes tools to CC:
/// - `linear_query`: forwards a GraphQL query to Linear API
use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{debug, warn};

use crate::linear::LinearClient;

#[derive(Debug, Deserialize)]
#[allow(dead_code)] // jsonrpc field required by JSON-RPC spec, validated implicitly
pub(crate) struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: String,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcResponse {
    fn success(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    fn error(id: Value, code: i64, message: String) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(JsonRpcError { code, message }),
        }
    }
}

pub(crate) async fn handle_mcp(
    State(linear): State<Arc<LinearClient>>,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    debug!(method = %req.method, "MCP request");

    let response = match req.method.as_str() {
        "tools/list" => handle_tools_list(req.id),
        "tools/call" => handle_tools_call(req.id, req.params, &linear).await,
        _ => JsonRpcResponse::error(
            req.id,
            -32601,
            format!("method not found: {}", req.method),
        ),
    };

    (StatusCode::OK, Json(response))
}

fn handle_tools_list(id: Value) -> JsonRpcResponse {
    let tools = serde_json::json!({
        "tools": [
            {
                "name": "linear_query",
                "description": "Execute a GraphQL query against the Linear API. Use this to query issues, projects, teams, users, and other Linear data.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "The GraphQL query string"
                        }
                    },
                    "required": ["query"]
                }
            }
        ]
    });
    JsonRpcResponse::success(id, tools)
}

async fn handle_tools_call(
    id: Value,
    params: Value,
    linear: &LinearClient,
) -> JsonRpcResponse {
    let tool_name = params
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("");

    match tool_name {
        "linear_query" => {
            let query = params
                .get("arguments")
                .and_then(|a| a.get("query"))
                .and_then(|q| q.as_str());

            let Some(query) = query else {
                return JsonRpcResponse::error(
                    id,
                    -32602,
                    "missing required argument: query".into(),
                );
            };

            match linear.graphql(query).await {
                Ok(result) => {
                    debug!("linear_query succeeded");
                    JsonRpcResponse::success(
                        id,
                        serde_json::json!({
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&result).unwrap_or_default()
                            }]
                        }),
                    )
                }
                Err(e) => {
                    warn!(error = %e, "linear_query failed");
                    JsonRpcResponse::success(
                        id,
                        serde_json::json!({
                            "content": [{
                                "type": "text",
                                "text": format!("Error: {e}")
                            }],
                            "isError": true
                        }),
                    )
                }
            }
        }
        _ => JsonRpcResponse::error(id, -32602, format!("unknown tool: {tool_name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_jsonrpc_request() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
        let parsed: JsonRpcRequest = serde_json::from_str(req).unwrap();
        assert_eq!(parsed.method, "tools/list");
        assert_eq!(parsed.id, 1);
    }

    #[test]
    fn test_parse_jsonrpc_request_string_id() {
        let req = r#"{"jsonrpc":"2.0","id":"abc","method":"tools/call","params":{"name":"linear_query","arguments":{"query":"{ viewer { id } }"}}}"#;
        let parsed: JsonRpcRequest = serde_json::from_str(req).unwrap();
        assert_eq!(parsed.method, "tools/call");
        assert_eq!(parsed.id, "abc");
        assert_eq!(
            parsed.params["arguments"]["query"].as_str().unwrap(),
            "{ viewer { id } }"
        );
    }

    #[test]
    fn test_tools_list_response() {
        let resp = handle_tools_list(serde_json::json!(1));
        assert!(resp.result.is_some());
        let tools = resp.result.unwrap();
        let tool_list = tools["tools"].as_array().unwrap();
        assert_eq!(tool_list.len(), 1);
        assert_eq!(tool_list[0]["name"], "linear_query");
    }

    #[test]
    fn test_jsonrpc_error_response() {
        let resp = JsonRpcResponse::error(serde_json::json!(1), -32601, "not found".into());
        assert!(resp.error.is_some());
        assert_eq!(resp.error.as_ref().unwrap().code, -32601);
        assert_eq!(resp.error.as_ref().unwrap().message, "not found");
        assert!(resp.result.is_none());
    }

    #[test]
    fn test_jsonrpc_success_response() {
        let resp = JsonRpcResponse::success(serde_json::json!(2), serde_json::json!({"data": "ok"}));
        assert!(resp.result.is_some());
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["data"], "ok");
    }
}
