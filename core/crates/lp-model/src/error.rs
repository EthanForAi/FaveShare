//! The core's error type. Every variant maps to a user-facing category in the apps.

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("not enough free space: need {needed} bytes")]
    NoSpace { needed: u64 },
    #[error("the original file is missing or unreadable")]
    SourceMissing,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("data failed verification: {0}")]
    Corrupt(String),
    #[error("wrong group password")]
    WrongPassword,
    #[error("wrong or expired device code")]
    WrongDeviceCode,
    #[error("too many attempts; retry after {retry_after_secs} s")]
    TooManyAttempts { retry_after_secs: u64 },
    #[error("peer speaks protocol {peer_min}..={peer_max}, we speak {ours_min}..={ours_max}")]
    VersionMismatch {
        peer_min: u32,
        peer_max: u32,
        ours_min: u32,
        ours_max: u32,
    },
    #[error("device is not a member of this group")]
    NotMember,
    #[error("no sync group on this device")]
    NoGroup,
    #[error("sync is not allowed on the current network")]
    NetworkNotAllowed,
    #[error("connection closed")]
    Closed,
    #[error("timed out")]
    Timeout,
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("i/o error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("crypto error: {0}")]
    Crypto(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;

impl From<std::io::Error> for CoreError {
    fn from(e: std::io::Error) -> Self {
        CoreError::Io(e.to_string())
    }
}
