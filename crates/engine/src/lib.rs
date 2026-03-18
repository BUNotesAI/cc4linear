mod config;
mod error;
mod webhook;

pub use error::EngineError;

pub enum EngineStatus {
    Idle,
    Busy,
}

pub struct Engine;

impl Engine {
    pub async fn start(_config_path: &std::path::Path) -> Result<Self, EngineError> {
        todo!()
    }

    pub async fn shutdown(&self) {
        todo!()
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus::Idle
    }
}
