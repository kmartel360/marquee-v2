use marquee_domain::{DomainError, ParseEnumError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("{message}")]
    Validation {
        message: String,
        field: Option<String>,
    },

    #[error("{0}")]
    BadRequest(String),

    #[error("{0}")]
    Unauthorized(String),

    #[error("{0}")]
    Forbidden(String),

    #[error("{0}")]
    NotFound(String),

    #[error("{0}")]
    Conflict(String),

    #[error("internal error")]
    Internal(#[from] anyhow::Error),
}

impl CoreError {
    pub fn validation(message: impl Into<String>, field: Option<impl Into<String>>) -> Self {
        Self::Validation {
            message: message.into(),
            field: field.map(Into::into),
        }
    }
}

impl From<sea_orm::DbErr> for CoreError {
    fn from(err: sea_orm::DbErr) -> Self {
        Self::Internal(err.into())
    }
}

impl From<DomainError> for CoreError {
    fn from(err: DomainError) -> Self {
        Self::BadRequest(err.to_string())
    }
}

impl From<ParseEnumError> for CoreError {
    fn from(err: ParseEnumError) -> Self {
        Self::BadRequest(err.to_string())
    }
}

/// Returns `true` when a `sea_orm::DbErr` represents a SQLite or PostgreSQL unique/PK violation.
pub fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    if let Some(sql_err) = err.sql_err()
        && matches!(sql_err, sea_orm::SqlErr::UniqueConstraintViolation(_))
    {
        return true;
    }
    let msg = err.to_string();
    msg.contains("UNIQUE constraint failed")
        || msg.contains("PRIMARY KEY constraint failed")
        || msg.contains("duplicate key value violates unique constraint")
        || msg.contains("2067")
        || msg.contains("1555")
        || msg.contains("23505")
}

/// Returns `true` when a `sea_orm::DbErr` represents a SQLite or PostgreSQL foreign-key violation.
pub fn is_foreign_key_violation(err: &sea_orm::DbErr) -> bool {
    if let Some(sql_err) = err.sql_err()
        && matches!(sql_err, sea_orm::SqlErr::ForeignKeyConstraintViolation(_))
    {
        return true;
    }
    let msg = err.to_string();
    msg.contains("FOREIGN KEY constraint failed")
        || msg.contains("violates foreign key constraint")
        || msg.contains("787")
        || msg.contains("23503")
}
