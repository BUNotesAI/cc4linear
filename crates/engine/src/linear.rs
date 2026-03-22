use std::sync::Arc;

use reqwest::Client;
use serde_json::Value;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

use crate::EngineError;

const LINEAR_API_URL: &str = "https://api.linear.app/graphql";
const LINEAR_OAUTH_URL: &str = "https://api.linear.app/oauth/token";

pub(crate) struct OAuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
}

pub(crate) struct LinearClient {
    client: Client,
    token: Arc<RwLock<OAuthToken>>,
    client_id: String,
    client_secret: String,
    config_path: std::path::PathBuf,
}

impl LinearClient {
    pub fn new(token: OAuthToken, client_id: String, client_secret: String, config_path: std::path::PathBuf) -> Self {
        if client_id.is_empty() {
            warn!("linearClientId not set — token refresh will fail");
        }
        if client_secret.is_empty() {
            warn!("linearClientSecret not set — token refresh will fail");
        }
        debug!(
            token_prefix = %&token.access_token[..token.access_token.len().min(15)],
            has_refresh = token.refresh_token.is_some(),
            "LinearClient initialized"
        );

        Self {
            client: Client::new(),
            token: Arc::new(RwLock::new(token)),
            client_id,
            client_secret,
            config_path,
        }
    }

    pub async fn graphql(&self, query: &str) -> Result<Value, EngineError> {
        let response = self.execute_graphql(query).await?;
        let status = response.status();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            info!("received 401 from Linear API, attempting token refresh");
            self.refresh_token().await?;
            let retry_response = self.execute_graphql(query).await?;
            let retry_status = retry_response.status();
            if !retry_status.is_success() {
                return Err(EngineError::Linear(format!(
                    "Linear API returned {retry_status} after token refresh"
                )));
            }
            return retry_response
                .json::<Value>()
                .await
                .map_err(EngineError::Http);
        }

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            warn!(status = %status, body = %body, "Linear API non-success response");
            return Err(EngineError::Linear(format!(
                "Linear API returned {status}"
            )));
        }

        response.json::<Value>().await.map_err(EngineError::Http)
    }

    async fn execute_graphql(
        &self,
        query: &str,
    ) -> Result<reqwest::Response, EngineError> {
        let token = self.token.read().await;
        let body = serde_json::json!({ "query": query });
        let query_preview = &query[..query.len().min(80)];
        debug!(query_preview, "sending GraphQL request");

        let response = self
            .client
            .post(LINEAR_API_URL)
            .header("Authorization", format!("Bearer {}", token.access_token))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(EngineError::Http)?;

        debug!(status = %response.status(), "GraphQL response received");
        Ok(response)
    }

    pub async fn refresh_token(&self) -> Result<(), EngineError> {
        let refresh_token = {
            let token = self.token.read().await;
            token.refresh_token.clone().ok_or_else(|| {
                EngineError::Linear("no refresh token available".into())
            })?
        };

        debug!("refreshing Linear OAuth token");

        let response = self
            .client
            .post(LINEAR_OAUTH_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("refresh_token", &refresh_token),
            ])
            .send()
            .await
            .map_err(EngineError::Http)?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(EngineError::Linear(format!(
                "token refresh failed: {status} — {body}"
            )));
        }

        let data: Value = response.json().await.map_err(EngineError::Http)?;

        let new_access = data["access_token"]
            .as_str()
            .ok_or_else(|| {
                EngineError::Linear("missing access_token in refresh response".into())
            })?
            .to_string();

        let new_refresh = data["refresh_token"].as_str().map(String::from);

        let mut token = self.token.write().await;
        token.access_token = new_access;
        if let Some(rt) = new_refresh {
            token.refresh_token = Some(rt);
        }

        info!("Linear OAuth token refreshed");

        // Persist new tokens to config.json so they survive restarts
        if let Err(e) = self.persist_tokens(&token.access_token, &token.refresh_token) {
            warn!(error = %e, "failed to persist refreshed tokens to config.json");
        }

        Ok(())
    }

    /// Write refreshed tokens back to config.json (read-modify-write).
    fn persist_tokens(
        &self,
        access_token: &str,
        refresh_token: &Option<String>,
    ) -> Result<(), EngineError> {
        let content = std::fs::read_to_string(&self.config_path)?;
        let mut config: Value = serde_json::from_str(&content)
            .map_err(|e| EngineError::Linear(format!("failed to parse config.json: {e}")))?;

        config["linearToken"] = Value::String(access_token.to_string());
        if let Some(rt) = refresh_token {
            config["linearRefreshToken"] = Value::String(rt.clone());
        }

        let updated = serde_json::to_string_pretty(&config)
            .map_err(|e| EngineError::Linear(format!("failed to serialize config.json: {e}")))?;
        std::fs::write(&self.config_path, updated)?;

        debug!(path = %self.config_path.display(), "persisted refreshed tokens to config.json");
        Ok(())
    }

    pub async fn get_issue(&self, id: &str) -> Result<Value, EngineError> {
        let query = issue_query(id);
        let response = self.graphql(&query).await?;

        if let Some(errors) = response.get("errors") {
            warn!(errors = %errors, "Linear GraphQL errors in get_issue");
            return Err(EngineError::Linear(format!(
                "GraphQL errors: {errors}"
            )));
        }

        Ok(response["data"]["issue"].clone())
    }

    pub async fn post_activity(
        &self,
        session_id: &str,
        content_type: &str,
        body: &str,
        signal: &str,
    ) -> Result<(), EngineError> {
        let mutation = create_activity_mutation(session_id, content_type, body, signal);
        let response = self.graphql(&mutation).await?;

        if let Some(errors) = response.get("errors") {
            warn!(errors = %errors, "Linear GraphQL errors in post_activity");
            return Err(EngineError::Linear(format!(
                "GraphQL errors: {errors}"
            )));
        }

        debug!(session_id, signal, "posted agent activity to Linear");
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn update_issue_state(
        &self,
        issue_id: &str,
        state_id: &str,
    ) -> Result<(), EngineError> {
        let mutation = format!(
            r#"mutation {{ issueUpdate(id: "{issue_id}", input: {{ stateId: "{state_id}" }}) {{ success }} }}"#
        );
        let response = self.graphql(&mutation).await?;

        if let Some(errors) = response.get("errors") {
            warn!(errors = %errors, "Linear GraphQL errors in update_issue_state");
            return Err(EngineError::Linear(format!(
                "GraphQL errors: {errors}"
            )));
        }

        debug!(issue_id, state_id, "updated issue state");
        Ok(())
    }
}

fn issue_query(id: &str) -> String {
    format!(
        r#"query {{
  issue(id: "{id}") {{
    id
    identifier
    title
    description
    url
    branchName
    project {{ id name }}
    team {{ key name }}
    state {{ id name type }}
    labels {{ nodes {{ name }} }}
  }}
}}"#
    )
}

fn escape_graphql_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn create_activity_mutation(
    session_id: &str,
    content_type: &str,
    body: &str,
    signal: &str,
) -> String {
    let escaped_body = escape_graphql_string(body);
    // signal is a GraphQL enum — no quotes
    // content is a JSONObject scalar — needs quoted keys
    // Linear API only allows signal on "response" type activities
    let signal_field = if content_type == "response" {
        format!("\n    signal: {signal}")
    } else {
        String::new()
    };
    format!(
        r#"mutation {{
  agentActivityCreate(input: {{
    agentSessionId: "{session_id}"
    content: {{ type: "{content_type}", body: "{escaped_body}" }}{signal_field}
  }}) {{
    success
  }}
}}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_issue_query_structure() {
        let query = issue_query("issue-123");
        assert_eq!(
            query,
            r#"query {
  issue(id: "issue-123") {
    id
    identifier
    title
    description
    url
    branchName
    project { id name }
    team { key name }
    state { id name type }
    labels { nodes { name } }
  }
}"#
        );
    }

    #[test]
    fn test_create_activity_mutation_response() {
        let mutation =
            create_activity_mutation("sess-1", "response", "Hello from agent", "continue");
        assert_eq!(
            mutation,
            r#"mutation {
  agentActivityCreate(input: {
    agentSessionId: "sess-1"
    content: { type: "response", body: "Hello from agent" }
    signal: continue
  }) {
    success
  }
}"#
        );
    }

    #[test]
    fn test_create_activity_mutation_thought_no_signal() {
        let mutation =
            create_activity_mutation("sess-1", "thought", "Analyzing the codebase", "continue");
        assert_eq!(
            mutation,
            r#"mutation {
  agentActivityCreate(input: {
    agentSessionId: "sess-1"
    content: { type: "thought", body: "Analyzing the codebase" }
  }) {
    success
  }
}"#
        );
    }

    #[test]
    fn test_create_activity_mutation_escapes_special_chars() {
        let mutation = create_activity_mutation(
            "sess-2",
            "response",
            "line1\nline2\twith \"quotes\" and \\backslash",
            "stop",
        );
        assert_eq!(
            mutation,
            r#"mutation {
  agentActivityCreate(input: {
    agentSessionId: "sess-2"
    content: { type: "response", body: "line1\nline2\twith \"quotes\" and \\backslash" }
    signal: stop
  }) {
    success
  }
}"#
        );
    }

    #[test]
    fn test_escape_graphql_string() {
        assert_eq!(escape_graphql_string(r#"say "hi""#), r#"say \"hi\""#);
        assert_eq!(escape_graphql_string("a\nb"), r"a\nb");
        assert_eq!(escape_graphql_string("a\\b"), r"a\\b");
        assert_eq!(escape_graphql_string("a\tb"), r"a\tb");
        assert_eq!(escape_graphql_string("a\r\nb"), r"a\r\nb");
    }
}
