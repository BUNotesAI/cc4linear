use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use tracing::{debug, info};

use crate::EngineError;

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    session_id TEXT PRIMARY KEY,
    issue_id TEXT NOT NULL,
    issue_identifier TEXT,
    repo_id TEXT NOT NULL,
    pane_id TEXT,
    work_dir TEXT,
    branch TEXT,
    repo_path TEXT,
    status TEXT NOT NULL DEFAULT 'running',
    bytes_read INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS issue_repos (
    issue_id TEXT PRIMARY KEY,
    repo_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS activities (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    body_len INTEGER,
    signal TEXT,
    status TEXT NOT NULL DEFAULT 'ok',
    error_msg TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
";

#[derive(Debug)]
#[allow(dead_code)] // fields read from SQLite, used as query API expands
pub(crate) struct SessionRow {
    pub session_id: String,
    pub issue_id: String,
    pub issue_identifier: String,
    pub repo_id: String,
    pub pane_id: Option<String>,
    pub work_dir: String,
    pub branch: Option<String>,
    pub repo_path: String,
    pub status: String,
    pub bytes_read: i64,
}

#[derive(Debug)]
#[allow(dead_code)] // fields read from SQLite, used as query API expands
pub(crate) struct ActivityRow {
    pub id: i64,
    pub session_id: String,
    pub body_len: i64,
    pub signal: String,
    pub status: String,
    pub error_msg: Option<String>,
    pub created_at: String,
}

pub(crate) struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Open (or create) the SQLite database at `path`.
    /// Sets WAL journal mode + foreign keys, then runs schema migration.
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        let conn = Connection::open(path)
            .map_err(|e| EngineError::Config(format!("failed to open database: {e}")))?;

        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
            .map_err(|e| EngineError::Config(format!("failed to set pragmas: {e}")))?;

        info!(path = %path.display(), "database opened");

        conn.execute_batch(SCHEMA_V1)
            .map_err(|e| EngineError::Config(format!("schema migration failed: {e}")))?;

        debug!("schema migration complete");

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ---- sessions ----

    #[allow(clippy::too_many_arguments)]
    pub fn insert_session(
        &self,
        session_id: &str,
        issue_id: &str,
        issue_identifier: &str,
        repo_id: &str,
        pane_id: Option<&str>,
        work_dir: &str,
        branch: Option<&str>,
        repo_path: &str,
    ) -> Result<(), EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (session_id, issue_id, issue_identifier, repo_id, pane_id, work_dir, branch, repo_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![session_id, issue_id, issue_identifier, repo_id, pane_id, work_dir, branch, repo_path],
        )
        .map_err(|e| EngineError::Config(format!("insert_session failed: {e}")))?;

        info!(session_id, issue_id, "session inserted");
        Ok(())
    }

    #[allow(dead_code)] // query API for future use (diagnostics, admin tools)
    pub fn get_session(&self, session_id: &str) -> Result<Option<SessionRow>, EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT session_id, issue_id, issue_identifier, repo_id, pane_id, work_dir, branch, repo_path, status, bytes_read
             FROM sessions WHERE session_id = ?1",
            params![session_id],
            |row| {
                Ok(SessionRow {
                    session_id: row.get(0)?,
                    issue_id: row.get(1)?,
                    issue_identifier: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    repo_id: row.get(3)?,
                    pane_id: row.get(4)?,
                    work_dir: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    branch: row.get(6)?,
                    repo_path: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    status: row.get(8)?,
                    bytes_read: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(|e| EngineError::Config(format!("get_session failed: {e}")))
    }

    pub fn get_active_sessions(&self) -> Result<Vec<SessionRow>, EngineError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT session_id, issue_id, issue_identifier, repo_id, pane_id, work_dir, branch, repo_path, status, bytes_read
                 FROM sessions WHERE status = 'running'",
            )
            .map_err(|e| EngineError::Config(format!("get_active_sessions failed: {e}")))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(SessionRow {
                    session_id: row.get(0)?,
                    issue_id: row.get(1)?,
                    issue_identifier: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    repo_id: row.get(3)?,
                    pane_id: row.get(4)?,
                    work_dir: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    branch: row.get(6)?,
                    repo_path: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    status: row.get(8)?,
                    bytes_read: row.get(9)?,
                })
            })
            .map_err(|e| EngineError::Config(format!("get_active_sessions query failed: {e}")))?;

        let mut result = Vec::new();
        for row in rows {
            result.push(
                row.map_err(|e| EngineError::Config(format!("get_active_sessions row failed: {e}")))?,
            );
        }
        Ok(result)
    }

    /// Check if this issue has any prior session (regardless of status).
    /// Used to decide whether to resume CC or start fresh.
    pub fn has_prior_session(&self, issue_id: &str) -> Result<bool, EngineError> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE issue_id = ?1",
                params![issue_id],
                |row| row.get(0),
            )
            .map_err(|e| EngineError::Config(format!("has_prior_session failed: {e}")))?;
        debug!(issue_id, count, "checked prior sessions for issue");
        Ok(count > 0)
    }

    #[allow(dead_code)]
    pub fn find_session_by_issue(&self, issue_id: &str) -> Result<Option<String>, EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT session_id FROM sessions WHERE issue_id = ?1 AND status = 'running'",
            params![issue_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| EngineError::Config(format!("find_session_by_issue failed: {e}")))
    }

    pub fn update_bytes_read(
        &self,
        session_id: &str,
        bytes_read: i64,
    ) -> Result<(), EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE sessions SET bytes_read = ?1, updated_at = datetime('now') WHERE session_id = ?2",
            params![bytes_read, session_id],
        )
        .map_err(|e| EngineError::Config(format!("update_bytes_read failed: {e}")))?;
        Ok(())
    }

    pub fn complete_session(&self, session_id: &str, status: &str) -> Result<(), EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE sessions SET status = ?1, updated_at = datetime('now') WHERE session_id = ?2",
            params![status, session_id],
        )
        .map_err(|e| EngineError::Config(format!("complete_session failed: {e}")))?;
        Ok(())
    }

    // ---- issue_repos ----

    pub fn upsert_issue_repo(&self, issue_id: &str, repo_id: &str) -> Result<(), EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO issue_repos (issue_id, repo_id)
             VALUES (?1, ?2)
             ON CONFLICT(issue_id) DO UPDATE SET repo_id = excluded.repo_id",
            params![issue_id, repo_id],
        )
        .map_err(|e| EngineError::Config(format!("upsert_issue_repo failed: {e}")))?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn get_issue_repo(&self, issue_id: &str) -> Result<Option<String>, EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT repo_id FROM issue_repos WHERE issue_id = ?1",
            params![issue_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| EngineError::Config(format!("get_issue_repo failed: {e}")))
    }

    // ---- activities ----

    pub fn record_activity(
        &self,
        session_id: &str,
        body_len: i64,
        signal: &str,
        status: &str,
        error_msg: Option<&str>,
    ) -> Result<(), EngineError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO activities (session_id, body_len, signal, status, error_msg)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, body_len, signal, status, error_msg],
        )
        .map_err(|e| EngineError::Config(format!("record_activity failed: {e}")))?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn get_activities(&self, session_id: &str) -> Result<Vec<ActivityRow>, EngineError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, session_id, body_len, signal, status, error_msg, created_at
                 FROM activities WHERE session_id = ?1 ORDER BY id ASC",
            )
            .map_err(|e| EngineError::Config(format!("get_activities failed: {e}")))?;

        let rows = stmt
            .query_map(params![session_id], |row| {
                Ok(ActivityRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    body_len: row.get::<_, Option<i64>>(2)?.unwrap_or_default(),
                    signal: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    status: row.get(4)?,
                    error_msg: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| EngineError::Config(format!("get_activities query failed: {e}")))?;

        let mut result = Vec::new();
        for row in rows {
            result.push(
                row.map_err(|e| EngineError::Config(format!("get_activities row failed: {e}")))?,
            );
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> Store {
        Store::open(Path::new(":memory:")).unwrap()
    }

    #[test]
    fn test_insert_and_get_session() {
        let store = test_store();
        store
            .insert_session(
                "sess-1",
                "issue-1",
                "PROJ-1",
                "repo-1",
                Some("tmux-pane-1"),
                "/tmp/work",
                Some("feat/branch"),
                "/tmp/repo",
            )
            .unwrap();

        let row = store.get_session("sess-1").unwrap().unwrap();
        assert_eq!(row.session_id, "sess-1");
        assert_eq!(row.issue_id, "issue-1");
        assert_eq!(row.issue_identifier, "PROJ-1");
        assert_eq!(row.repo_id, "repo-1");
        assert_eq!(row.pane_id.as_deref(), Some("tmux-pane-1"));
        assert_eq!(row.work_dir, "/tmp/work");
        assert_eq!(row.branch.as_deref(), Some("feat/branch"));
        assert_eq!(row.repo_path, "/tmp/repo");
        assert_eq!(row.status, "running");
        assert_eq!(row.bytes_read, 0);
    }

    #[test]
    fn test_get_session_not_found() {
        let store = test_store();
        let row = store.get_session("nonexistent").unwrap();
        assert!(row.is_none());
    }

    #[test]
    fn test_update_bytes_read() {
        let store = test_store();
        store
            .insert_session(
                "sess-2",
                "issue-2",
                "PROJ-2",
                "repo-2",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();

        store.update_bytes_read("sess-2", 4096).unwrap();

        let row = store.get_session("sess-2").unwrap().unwrap();
        assert_eq!(row.bytes_read, 4096);
    }

    #[test]
    fn test_complete_session() {
        let store = test_store();
        store
            .insert_session(
                "sess-3",
                "issue-3",
                "PROJ-3",
                "repo-3",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();

        store.complete_session("sess-3", "completed").unwrap();

        let row = store.get_session("sess-3").unwrap().unwrap();
        assert_eq!(row.status, "completed");
    }

    #[test]
    fn test_get_active_sessions() {
        let store = test_store();
        store
            .insert_session(
                "sess-4a",
                "issue-4a",
                "PROJ-4A",
                "repo-4",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();
        store
            .insert_session(
                "sess-4b",
                "issue-4b",
                "PROJ-4B",
                "repo-4",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();

        store.complete_session("sess-4a", "completed").unwrap();

        let active = store.get_active_sessions().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].session_id, "sess-4b");
    }

    #[test]
    fn test_find_session_by_issue() {
        let store = test_store();
        store
            .insert_session(
                "sess-5",
                "issue-5",
                "PROJ-5",
                "repo-5",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();

        let found = store.find_session_by_issue("issue-5").unwrap();
        assert_eq!(found.as_deref(), Some("sess-5"));

        let not_found = store.find_session_by_issue("issue-999").unwrap();
        assert!(not_found.is_none());
    }

    #[test]
    fn test_has_prior_session() {
        let store = test_store();

        // No sessions yet
        assert!(!store.has_prior_session("issue-prior").unwrap());

        // Insert a running session
        store
            .insert_session(
                "sess-prior-1",
                "issue-prior",
                "PROJ-P",
                "repo-p",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();
        assert!(store.has_prior_session("issue-prior").unwrap());

        // Complete it — still counts as prior
        store.complete_session("sess-prior-1", "completed").unwrap();
        assert!(store.has_prior_session("issue-prior").unwrap());

        // Other issues unaffected
        assert!(!store.has_prior_session("issue-other").unwrap());
    }

    #[test]
    fn test_issue_repo_mapping() {
        let store = test_store();

        // Insert
        store.upsert_issue_repo("issue-6", "repo-6a").unwrap();
        let repo = store.get_issue_repo("issue-6").unwrap();
        assert_eq!(repo.as_deref(), Some("repo-6a"));

        // Upsert (update)
        store.upsert_issue_repo("issue-6", "repo-6b").unwrap();
        let repo = store.get_issue_repo("issue-6").unwrap();
        assert_eq!(repo.as_deref(), Some("repo-6b"));
    }

    #[test]
    fn test_record_activity() {
        let store = test_store();
        store
            .insert_session(
                "sess-7",
                "issue-7",
                "PROJ-7",
                "repo-7",
                None,
                "/tmp/work",
                None,
                "/tmp/repo",
            )
            .unwrap();

        store
            .record_activity("sess-7", 1024, "thought", "ok", None)
            .unwrap();
        store
            .record_activity("sess-7", 0, "error", "error", Some("something went wrong"))
            .unwrap();

        let activities = store.get_activities("sess-7").unwrap();
        assert_eq!(activities.len(), 2);

        // First activity
        assert_eq!(activities[0].session_id, "sess-7");
        assert_eq!(activities[0].body_len, 1024);
        assert_eq!(activities[0].signal, "thought");
        assert_eq!(activities[0].status, "ok");
        assert!(activities[0].error_msg.is_none());

        // Second activity
        assert_eq!(activities[1].session_id, "sess-7");
        assert_eq!(activities[1].body_len, 0);
        assert_eq!(activities[1].signal, "error");
        assert_eq!(activities[1].status, "error");
        assert_eq!(
            activities[1].error_msg.as_deref(),
            Some("something went wrong")
        );

        // Verify ordering (id should be ascending)
        assert!(activities[0].id < activities[1].id);
    }
}
