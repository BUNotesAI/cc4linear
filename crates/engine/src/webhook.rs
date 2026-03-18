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

/// Simple sliding-window rate limiter using atomic operations.
struct RateLimiter {
    count: std::sync::atomic::AtomicU64,
    window_start: std::sync::atomic::AtomicU64,
    max_requests: u64,
    window_secs: u64,
}

impl RateLimiter {
    fn new(max_requests: u64, window_secs: u64) -> Self {
        Self {
            count: std::sync::atomic::AtomicU64::new(0),
            window_start: std::sync::atomic::AtomicU64::new(now_secs()),
            max_requests,
            window_secs,
        }
    }

    fn allow(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let now = now_secs();
        let start = self.window_start.load(Relaxed);
        if now - start >= self.window_secs {
            // New window — reset counter
            self.window_start.store(now, Relaxed);
            self.count.store(1, Relaxed);
            return true;
        }
        let prev = self.count.fetch_add(1, Relaxed);
        prev < self.max_requests
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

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

    // Rate limit: 60 requests per 60 seconds on webhook endpoint
    let rate_limiter = Arc::new(RateLimiter::new(60, 60));
    let webhook_routes = Router::new()
        .route("/webhook", post(handle_webhook))
        .with_state(shared)
        .layer(axum::middleware::from_fn(move |req, next: axum::middleware::Next| {
            let rl = Arc::clone(&rate_limiter);
            async move {
                if !rl.allow() {
                    warn!("webhook rate limit exceeded");
                    return (StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded").into_response();
                }
                next.run(req).await.into_response()
            }
        }));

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

    #[test]
    fn test_rate_limiter_allows_within_limit() {
        let rl = RateLimiter::new(3, 60);
        assert!(rl.allow());
        assert!(rl.allow());
        assert!(rl.allow());
        assert!(!rl.allow()); // 4th request exceeds limit of 3
    }

    #[test]
    fn test_rate_limiter_resets_after_window() {
        let rl = RateLimiter::new(2, 1); // 2 req per 1 second
        assert!(rl.allow());
        assert!(rl.allow());
        assert!(!rl.allow());
        // Simulate window expiry by manually setting window_start to the past
        rl.window_start.store(
            now_secs() - 2,
            std::sync::atomic::Ordering::Relaxed,
        );
        assert!(rl.allow()); // new window, should be allowed
    }
}
