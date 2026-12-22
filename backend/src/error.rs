use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::epub::EpubError;

#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

#[derive(Debug, Deserialize)]
pub struct ChapterHrefQuery {
    pub href: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")] BadRequest(String),
    #[error("{0}")] Unauthorized(String),
    #[error("{0}")] Forbidden(String),
    #[error("{0}")] NotFound(String),
    #[error("{0}")] Conflict(String),
    #[error("Database error: {0}")] Db(#[from] sqlx::Error),
    #[error("Internal error: {0}")] Internal(String),
}

impl AppError {
    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal(msg.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::NotFound {
            Self::NotFound("文件不存在".into())
        } else {
            Self::Internal(e.to_string())
        }
    }
}

impl From<EpubError> for AppError {
    fn from(e: EpubError) -> Self {
        match e {
            EpubError::MissingEntry(m) => Self::NotFound(m),
            EpubError::ForbiddenAsset(m) => Self::Forbidden(format!("禁止访问的资源: {m}")),
            EpubError::Io(io) => Self::from(io),
            other => Self::Internal(other.to_string()),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code, message) = match &self {
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, "BAD_REQUEST", m.as_str()),
            Self::Unauthorized(m) => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", m.as_str()),
            Self::Forbidden(m) => (StatusCode::FORBIDDEN, "FORBIDDEN", m.as_str()),
            Self::NotFound(m) => (StatusCode::NOT_FOUND, "NOT_FOUND", m.as_str()),
            Self::Conflict(m) => (StatusCode::CONFLICT, "CONFLICT", m.as_str()),
            Self::Db(e) => {
                tracing::error!(error = %e, "database error");
                (StatusCode::INTERNAL_SERVER_ERROR, "DB_ERROR", "数据库操作失败")
            }
            Self::Internal(e) => {
                tracing::error!(error = %e, "internal server error");
                (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "服务器内部错误")
            }
        };
        (status, Json(json!({ "error": { "code": code, "message": message } }))).into_response()
    }
}

pub type AppResult<T> = Result<T, AppError>;

pub fn require_non_empty<'a>(val: &'a str, msg: &str) -> AppResult<&'a str> {
    let s = val.trim();
    if s.is_empty() { Err(AppError::BadRequest(msg.into())) } else { Ok(s) }
}

pub fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn bytes_response(body: impl Into<Body>, mime: &str, cache: Option<&str>) -> AppResult<Response> {
    let mut b = Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime);
    if let Some(c) = cache { b = b.header(CACHE_CONTROL, c); }
    b.body(body.into()).map_err(|e| AppError::internal(e.to_string()))
}
