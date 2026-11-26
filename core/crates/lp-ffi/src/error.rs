//! The error type every fallible FFI call throws.

use lp_model::CoreError;

/// Closed set of error categories (architecture §11.2). The apps map each case to the wording
/// in PRD §14; `detail` strings are for diagnostics only and never contain user content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("not enough free space: need {needed} bytes")]
    NoSpace { needed: u64 },
    #[error("the original file is missing or unreadable")]
    SourceMissing,
    #[error("not found: {what}")]
    NotFound { what: String },
    #[error("data failed verification: {detail}")]
    Corrupt { detail: String },
    /// `attempts_left` is this device's estimate of the tries left before the admitting
    /// device locks this address out (it counts its own failures against that address);
    /// `None` when unknown.
    #[error("wrong group password")]
    WrongPassword { attempts_left: Option<u32> },
    /// "Another of my devices" with a code the chosen device did not show (or it expired).
    #[error("wrong or expired device code")]
    WrongDeviceCode,
    #[error("too many attempts; retry after {retry_after_secs} s")]
    TooManyAttempts { retry_after_secs: u64 },
    #[error("incompatible protocol version")]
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
    #[error("invalid input: {detail}")]
    Invalid { detail: String },
    #[error("i/o error: {detail}")]
    Io { detail: String },
    #[error("database error: {detail}")]
    Db { detail: String },
    #[error("protocol error: {detail}")]
    Protocol { detail: String },
    #[error("crypto error: {detail}")]
    Crypto { detail: String },
    /// A bug or an unexpected failure in a foreign callback (e.g. a Swift `SecretStore` threw an
    /// error that is not an `FfiError`). Not part of `CoreError`.
    #[error("internal error: {detail}")]
    Internal { detail: String },
}

impl From<CoreError> for FfiError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::NoSpace { needed } => Self::NoSpace { needed },
            CoreError::SourceMissing => Self::SourceMissing,
            CoreError::NotFound(what) => Self::NotFound { what },
            CoreError::Corrupt(detail) => Self::Corrupt { detail },
            CoreError::WrongPassword => Self::WrongPassword {
                attempts_left: None,
            },
            CoreError::WrongDeviceCode => Self::WrongDeviceCode,
            CoreError::TooManyAttempts { retry_after_secs } => {
                Self::TooManyAttempts { retry_after_secs }
            }
            CoreError::VersionMismatch {
                peer_min,
                peer_max,
                ours_min,
                ours_max,
            } => Self::VersionMismatch {
                peer_min,
                peer_max,
                ours_min,
                ours_max,
            },
            CoreError::NotMember => Self::NotMember,
            CoreError::NoGroup => Self::NoGroup,
            CoreError::NetworkNotAllowed => Self::NetworkNotAllowed,
            CoreError::Closed => Self::Closed,
            CoreError::Timeout => Self::Timeout,
            CoreError::Invalid(detail) => Self::Invalid { detail },
            CoreError::Io(detail) => Self::Io { detail },
            CoreError::Db(detail) => Self::Db { detail },
            CoreError::Protocol(detail) => Self::Protocol { detail },
            CoreError::Crypto(detail) => Self::Crypto { detail },
        }
    }
}

/// Lets foreign trait methods (Swift callbacks) throw arbitrary errors: anything that is not an
/// `FfiError` arrives as `Internal`.
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Internal { detail: e.reason }
    }
}

impl From<std::io::Error> for FfiError {
    fn from(e: std::io::Error) -> Self {
        CoreError::from(e).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_core_error_maps() {
        let cases = [
            (
                CoreError::NoSpace { needed: 5 },
                FfiError::NoSpace { needed: 5 },
            ),
            (
                CoreError::NotFound("x".into()),
                FfiError::NotFound { what: "x".into() },
            ),
            (
                CoreError::TooManyAttempts {
                    retry_after_secs: 30,
                },
                FfiError::TooManyAttempts {
                    retry_after_secs: 30,
                },
            ),
            (
                CoreError::VersionMismatch {
                    peer_min: 1,
                    peer_max: 2,
                    ours_min: 3,
                    ours_max: 4,
                },
                FfiError::VersionMismatch {
                    peer_min: 1,
                    peer_max: 2,
                    ours_min: 3,
                    ours_max: 4,
                },
            ),
            (CoreError::NetworkNotAllowed, FfiError::NetworkNotAllowed),
            (
                CoreError::WrongPassword,
                FfiError::WrongPassword {
                    attempts_left: None,
                },
            ),
            (CoreError::SourceMissing, FfiError::SourceMissing),
            (CoreError::WrongDeviceCode, FfiError::WrongDeviceCode),
            (
                CoreError::Invalid("i".into()),
                FfiError::Invalid { detail: "i".into() },
            ),
            (CoreError::Timeout, FfiError::Timeout),
            (
                CoreError::Crypto("c".into()),
                FfiError::Crypto { detail: "c".into() },
            ),
        ];
        for (core, ffi) in cases {
            assert_eq!(FfiError::from(core), ffi);
        }
    }
}
