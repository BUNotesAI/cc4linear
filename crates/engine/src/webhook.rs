use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::types::WebhookEvent;

type HmacSha256 = Hmac<Sha256>;

pub(crate) struct WebhookState {
    pub(crate) webhook_secret: String,
    pub(crate) event_tx: mpsc::Sender<WebhookEvent>,
}

pub(crate) fn verify_signature(body: &[u8], signature: &str, secret: &str) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        warn!("failed to create HMAC from secret");
        return false;
    };
    mac.update(body);
    let Ok(sig_bytes) = hex::decode(signature) else {
        return false;
    };
    mac.verify_slice(&sig_bytes).is_ok()
}

pub(crate) fn webhook_router(
    state: WebhookState,
    linear: Arc<crate::linear::LinearClient>,
) -> Router {
    let shared = Arc::new(state);

    let webhook_routes = Router::new()
        .route("/webhook", post(handle_webhook))
        .with_state(shared);

    // /mcp and /status are local-only — reject requests arriving via Cloudflare tunnel
    let local_routes = Router::new()
        .route("/mcp", post(crate::mcp::handle_mcp))
        .with_state(linear)
        .layer(axum::middleware::from_fn(reject_tunnel_requests));

    let status_routes = Router::new()
        .route("/status", get(handle_status))
        .layer(axum::middleware::from_fn(reject_tunnel_requests));

    webhook_routes.merge(local_routes).merge(status_routes)
}

/// Middleware that rejects requests arriving through Cloudflare tunnel.
/// Tunnel-proxied requests carry `Cf-Connecting-IP` header; local requests don't.
async fn reject_tunnel_requests(
    headers: HeaderMap,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> impl IntoResponse {
    if headers.contains_key("cf-connecting-ip") {
        debug!("rejected tunnel request to local-only endpoint");
        return (StatusCode::FORBIDDEN, "local access only").into_response();
    }
    next.run(request).await.into_response()
}

async fn handle_webhook(
    State(state): State<Arc<WebhookState>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let Some(sig) = headers.get("linear-signature").and_then(|v| v.to_str().ok()) else {
        debug!("webhook request missing linear-signature header");
        return (StatusCode::UNAUTHORIZED, "missing signature").into_response();
    };

    if !verify_signature(&body, sig, &state.webhook_secret) {
        debug!("webhook signature verification failed");
        return (StatusCode::UNAUTHORIZED, "invalid signature").into_response();
    }

    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            warn!("webhook payload is not valid JSON: {e}");
            return (StatusCode::BAD_REQUEST, "invalid json").into_response();
        }
    };

    let action = payload["action"].as_str().unwrap_or("unknown");
    let event_type = payload["type"].as_str().unwrap_or("unknown");
    let top_keys: Vec<&str> = payload.as_object().map(|o| o.keys().map(|k| k.as_str()).collect()).unwrap_or_default();
    debug!(action, event_type, ?top_keys, "received webhook event");

    match WebhookEvent::parse(&payload) {
        Some(event) => {
            debug!(?event, "parsed webhook event");
            if let Err(e) = state.event_tx.try_send(event) {
                warn!("failed to send webhook event: {e}");
            }
        }
        None => debug!(action, event_type, "unhandled webhook event type"),
    }

    (StatusCode::OK, axum::Json(serde_json::json!({"success": true}))).into_response()
}

async fn handle_status() -> impl IntoResponse {
    axum::Json(serde_json::json!({"status": "ok"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_verify_signature_valid() {
        let secret = "test-webhook-secret";
        let body = b"hello world";

        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        let signature = hex::encode(mac.finalize().into_bytes());

        assert!(verify_signature(body, &signature, secret));
    }

    #[test]
    fn test_verify_signature_invalid() {
        let secret = "test-webhook-secret";
        let body = b"hello world";

        assert!(!verify_signature(body, "bad-signature", secret));
    }
}
