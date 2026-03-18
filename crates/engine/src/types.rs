use serde_json::Value;

#[derive(Debug, Clone)]
#[allow(dead_code)] // fields parsed from webhook, used as pipeline expands
pub(crate) struct IssueMinimal {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    pub branch_name: Option<String>,
    pub project_key: Option<String>,
    pub team_key: String,
    pub state_name: String,
    pub state_type: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Signal {
    Stop,
    Continue,
    Auth,
    Select,
}

impl Signal {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "stop" => Some(Signal::Stop),
            "continue" => Some(Signal::Continue),
            "auth" => Some(Signal::Auth),
            "select" => Some(Signal::Select),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // fields parsed from webhook, used as pipeline expands
pub(crate) struct IssueChanges {
    pub title: Option<String>,
    pub description: Option<String>,
    pub previous_title: Option<String>,
    pub previous_description: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum WebhookEvent {
    SessionCreated {
        issue: Box<IssueMinimal>,
        session_id: String,
        comment: Option<String>,
        guidance: Vec<String>,
    },
    SessionPrompted {
        session_id: String,
        body: String,
        signal: Option<Signal>,
    },
    IssueUpdated {
        issue_id: String,
        changes: IssueChanges,
    },
    Unassigned {
        issue_id: String,
    },
}

impl WebhookEvent {
    pub fn parse(payload: &Value) -> Option<Self> {
        let action = payload.get("action")?.as_str()?;
        let event_type = payload.get("type")?.as_str()?;

        match (event_type, action) {
            ("AgentSessionEvent", "created") => {
                // AgentSessionEvent: fields at top level (no "data" wrapper)
                let session = payload.get("agentSession")?;
                let issue_data = session.get("issue")?;
                let issue = IssueMinimal {
                    id: issue_data.get("id")?.as_str()?.to_string(),
                    identifier: issue_data.get("identifier")?.as_str()?.to_string(),
                    title: issue_data.get("title")?.as_str()?.to_string(),
                    description: issue_data
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    url: issue_data.get("url")?.as_str()?.to_string(),
                    branch_name: issue_data
                        .get("branchName")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    project_key: issue_data
                        .get("project")
                        .and_then(|p| p.get("key"))
                        .and_then(|k| k.as_str())
                        .map(String::from),
                    team_key: issue_data
                        .get("team")
                        .and_then(|t| t.get("key"))
                        .and_then(|k| k.as_str())?
                        .to_string(),
                    state_name: issue_data
                        .get("state")
                        .and_then(|s| s.get("name"))
                        .and_then(|n| n.as_str())
                        .unwrap_or("Unknown")
                        .to_string(),
                    state_type: issue_data
                        .get("state")
                        .and_then(|s| s.get("type"))
                        .and_then(|t| t.as_str())
                        .unwrap_or("unknown")
                        .to_string(),
                    labels: issue_data
                        .get("labels")
                        .and_then(|l| l.get("nodes"))
                        .and_then(|n| n.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|l| l.get("name").and_then(|n| n.as_str()))
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default(),
                };

                let session_id = session.get("id")?.as_str()?.to_string();
                let comment = session
                    .get("comment")
                    .and_then(|c| c.get("body"))
                    .and_then(|b| b.as_str())
                    .map(String::from);

                // guidance is at payload top level
                let guidance = payload
                    .get("guidance")
                    .and_then(|g| g.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();

                Some(WebhookEvent::SessionCreated {
                    issue: Box::new(issue),
                    session_id,
                    comment,
                    guidance,
                })
            }
            ("AgentSessionEvent", "prompted") => {
                // prompted: fields at top level, has both agentSession and agentActivity
                let activity = payload.get("agentActivity")?;
                let session = payload.get("agentSession")?;
                let session_id = session.get("id")?.as_str()?.to_string();
                let body = activity
                    .get("content")
                    .and_then(|c| c.get("body"))
                    .and_then(|b| b.as_str())?
                    .to_string();
                let signal = activity
                    .get("signal")
                    .and_then(|s| s.as_str())
                    .and_then(Signal::parse);

                Some(WebhookEvent::SessionPrompted {
                    session_id,
                    body,
                    signal,
                })
            }
            ("AppUserNotification", "issueUnassignedFromYou") => {
                // AppUserNotification: notification data at top level
                let notification = payload.get("notification")?;
                let issue_id = notification.get("issueId")?.as_str()?.to_string();
                Some(WebhookEvent::Unassigned { issue_id })
            }
            ("Issue", "update") => {
                // Issue: standard entity webhook with "data" wrapper
                let data = payload.get("data")?;
                let issue_id = data.get("id")?.as_str()?.to_string();
                let updated_from = payload.get("updatedFrom");
                let changes = IssueChanges {
                    title: data.get("title").and_then(|v| v.as_str()).map(String::from),
                    description: data
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    previous_title: updated_from
                        .and_then(|u| u.get("title"))
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    previous_description: updated_from
                        .and_then(|u| u.get("description"))
                        .and_then(|v| v.as_str())
                        .map(String::from),
                };
                Some(WebhookEvent::IssueUpdated { issue_id, changes })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_session_created() {
        let payload = serde_json::json!({
            "action": "created",
            "type": "AgentSessionEvent",
            "agentSession": {
                "id": "sess-123",
                "issue": {
                    "id": "issue-456",
                    "identifier": "PROJ-42",
                    "title": "Fix bug",
                    "description": "The bug description",
                    "url": "https://linear.app/team/issue/PROJ-42",
                    "branchName": "feat/proj-42-fix-bug",
                    "project": { "key": "my-project" },
                    "team": { "key": "PROJ" },
                    "state": { "name": "In Progress", "type": "started" },
                    "labels": { "nodes": [{"name": "Bug"}] }
                },
                "comment": {
                    "body": "Please fix this"
                }
            },
            "guidance": ["Use TDD", "Write tests first"]
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionCreated {
                issue,
                session_id,
                comment,
                guidance,
            } => {
                assert_eq!(session_id, "sess-123");
                assert_eq!(issue.id, "issue-456");
                assert_eq!(issue.identifier, "PROJ-42");
                assert_eq!(issue.title, "Fix bug");
                assert_eq!(issue.description.as_deref(), Some("The bug description"));
                assert_eq!(issue.url, "https://linear.app/team/issue/PROJ-42");
                assert_eq!(issue.branch_name.as_deref(), Some("feat/proj-42-fix-bug"));
                assert_eq!(issue.project_key.as_deref(), Some("my-project"));
                assert_eq!(issue.team_key, "PROJ");
                assert_eq!(issue.state_name, "In Progress");
                assert_eq!(issue.state_type, "started");
                assert_eq!(issue.labels, vec!["Bug"]);
                assert_eq!(comment.as_deref(), Some("Please fix this"));
                assert_eq!(guidance, vec!["Use TDD", "Write tests first"]);
            }
            _ => panic!("expected SessionCreated"),
        }
    }

    #[test]
    fn test_parse_session_prompted() {
        let payload = serde_json::json!({
            "action": "prompted",
            "type": "AgentSessionEvent",
            "agentSession": {
                "id": "sess-123",
                "issue": { "id": "issue-1", "identifier": "PROJ-1", "title": "Test",
                           "url": "https://linear.app/x", "team": { "key": "PROJ" },
                           "state": { "name": "In Progress", "type": "started" } }
            },
            "agentActivity": {
                "content": { "body": "Can you also add tests?" },
                "user": { "id": "usr-1", "name": "Alex" },
                "signal": null
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionPrompted {
                session_id,
                body,
                signal,
            } => {
                assert_eq!(session_id, "sess-123");
                assert_eq!(body, "Can you also add tests?");
                assert!(signal.is_none());
            }
            _ => panic!("expected SessionPrompted"),
        }
    }

    #[test]
    fn test_parse_stop_signal() {
        let payload = serde_json::json!({
            "action": "prompted",
            "type": "AgentSessionEvent",
            "agentSession": {
                "id": "sess-123",
                "issue": { "id": "issue-1", "identifier": "PROJ-1", "title": "Test",
                           "url": "https://linear.app/x", "team": { "key": "PROJ" },
                           "state": { "name": "In Progress", "type": "started" } }
            },
            "agentActivity": {
                "content": { "body": "stop" },
                "user": { "id": "usr-1", "name": "Alex" },
                "signal": "stop"
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionPrompted { signal, .. } => {
                assert_eq!(signal, Some(Signal::Stop));
            }
            _ => panic!("expected SessionPrompted"),
        }
    }

    #[test]
    fn test_parse_unassigned() {
        let payload = serde_json::json!({
            "action": "issueUnassignedFromYou",
            "type": "AppUserNotification",
            "notification": {
                "issueId": "issue-789"
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::Unassigned { issue_id } => {
                assert_eq!(issue_id, "issue-789");
            }
            _ => panic!("expected Unassigned"),
        }
    }

    #[test]
    fn test_parse_issue_updated() {
        let payload = serde_json::json!({
            "action": "update",
            "type": "Issue",
            "data": {
                "id": "issue-100",
                "title": "New Title",
                "description": "New desc"
            },
            "updatedFrom": {
                "title": "Old Title"
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::IssueUpdated { issue_id, changes } => {
                assert_eq!(issue_id, "issue-100");
                assert_eq!(changes.title.as_deref(), Some("New Title"));
                assert_eq!(changes.description.as_deref(), Some("New desc"));
                assert_eq!(changes.previous_title.as_deref(), Some("Old Title"));
                assert!(changes.previous_description.is_none());
            }
            _ => panic!("expected IssueUpdated"),
        }
    }

    #[test]
    fn test_parse_unknown_returns_none() {
        let payload = serde_json::json!({
            "action": "delete",
            "type": "Comment",
            "data": {}
        });

        let event = WebhookEvent::parse(&payload);
        assert!(event.is_none());
    }
}
