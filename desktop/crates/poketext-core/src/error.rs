use thiserror::Error;

#[derive(Debug, Error)]
pub enum PoketextError {
    /// Bad input from the caller (Python `ValueError`) -> HTTP 400.
    #[error("{0}")]
    InvalidInput(String),
    /// Missing resource -> HTTP 404.
    #[error("{0}")]
    NotFound(String),
    /// Anything else -> HTTP 500.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl PoketextError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        PoketextError::InvalidInput(msg.into())
    }
    pub fn http_status(&self) -> u16 {
        match self {
            PoketextError::InvalidInput(_) => 400,
            PoketextError::NotFound(_) => 404,
            PoketextError::Other(_) => 500,
        }
    }
}

impl From<serde_json::Error> for PoketextError {
    fn from(e: serde_json::Error) -> Self {
        PoketextError::InvalidInput(e.to_string())
    }
}

pub type Result<T, E = PoketextError> = std::result::Result<T, E>;
