use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};

/// Fehler einer Anfrage. `User` enthält einen deutschen Text, der so in der Oberfläche erscheint.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{1}")]
    User(StatusCode, String),
    /// Interner Fehler: wird protokolliert, der Benutzer sieht keine Einzelheiten.
    #[error(transparent)]
    Internal(#[from] Box<dyn std::error::Error + Send + Sync>),
}
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn bad(msg: impl Into<String>) -> Self { Self::User(StatusCode::BAD_REQUEST, msg.into()) }
    pub fn conflict(msg: impl Into<String>) -> Self { Self::User(StatusCode::CONFLICT, msg.into()) }
    pub fn forbidden(msg: impl Into<String>) -> Self { Self::User(StatusCode::FORBIDDEN, msg.into()) }
    pub fn not_found(msg: impl Into<String>) -> Self { Self::User(StatusCode::NOT_FOUND, msg.into()) }
    pub fn internal(e: impl std::error::Error + Send + Sync + 'static) -> Self { Self::Internal(Box::new(e)) }
}
impl From<rusqlite::Error> for Error { fn from(e: rusqlite::Error) -> Self { Self::internal(e) } }
impl From<std::io::Error> for Error { fn from(e: std::io::Error) -> Self { Self::internal(e) } }

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (code, msg) = match self {
            Self::User(code, msg) => (code, msg),
            Self::Internal(e) => {
                tracing::error!("{e}");
                (StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler, Einzelheiten stehen im Protokoll des Panels".into())
            }
        };
        (code, Json(serde_json::json!({ "error": msg }))).into_response()
    }
}
