use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("config error: {0}")]
    Config(String),

    #[error("webhook error: {0}")]
    Webhook(String),

    #[error("linear API error: {0}")]
    Linear(String),

    #[error("runner error: {0}")]
    Runner(String),

    #[error("workdir error: {0}")]
    Workdir(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
}
