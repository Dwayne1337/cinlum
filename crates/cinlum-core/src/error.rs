use thiserror::Error;

#[derive(Debug, Error, uniffi::Error)]
pub enum CinlumError {
    #[error("Network error: {message}")]
    Network { message: String },
    #[error("Authentication error: {message}")]
    Auth { message: String },
    #[error("Not found: {message}")]
    NotFound { message: String },
    #[error("Storage error: {message}")]
    Storage { message: String },
    #[error("Invalid input: {message}")]
    InvalidInput { message: String },
    #[error("Protocol error: {message}")]
    Protocol { message: String },
    #[error("Plex created profile {user_id}. {recovery}")]
    ManagedUserCreated { user_id: String, recovery: String },
    #[error("Internal error: {message}")]
    Internal { message: String },
    #[error("{message}")]
    ManagedUserCreationUncertain { message: String },
    #[error("{message}")]
    WatchedChangeAccepted { message: String },
}

impl From<reqwest::Error> for CinlumError {
    fn from(e: reqwest::Error) -> Self {
        Self::Network {
            message: if e.is_timeout() {
                "The server did not respond in time. Please try again.".into()
            } else if e.is_connect() {
                "Cannot connect to the server. Check your connection and server availability."
                    .into()
            } else {
                e.without_url().to_string()
            },
        }
    }
}

impl From<rusqlite::Error> for CinlumError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Storage {
            message: e.to_string(),
        }
    }
}

impl From<serde_json::Error> for CinlumError {
    fn from(e: serde_json::Error) -> Self {
        Self::Protocol {
            message: e.to_string(),
        }
    }
}

impl From<std::io::Error> for CinlumError {
    fn from(e: std::io::Error) -> Self {
        Self::Internal {
            message: e.to_string(),
        }
    }
}

pub type Result<T> = std::result::Result<T, CinlumError>;
