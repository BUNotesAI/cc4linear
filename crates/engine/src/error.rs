// Minimal stub — full implementation in Task 2

#[derive(Debug)]
pub enum EngineError {}

impl std::fmt::Display for EngineError {
    fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {}
    }
}

impl std::error::Error for EngineError {}
