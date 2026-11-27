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

    /// One sample of every `CoreError` variant. The `match` has no wildcard arm, so a new
    /// variant does not compile until it is added here (and so to the mapping test).
    fn one_of_each() -> Vec<CoreError> {
        let all = vec![
            CoreError::NoSpace { needed: 5 },
            CoreError::SourceMissing,
            CoreError::NotFound("x".into()),
            CoreError::Corrupt("c".into()),
            CoreError::WrongPassword,
            CoreError::WrongDeviceCode,
            CoreError::TooManyAttempts {
                retry_after_secs: 30,
            },
            CoreError::VersionMismatch {
                peer_min: 1,
                peer_max: 2,
                ours_min: 3,
                ours_max: 4,
            },
            CoreError::NotMember,
            CoreError::NoGroup,
            CoreError::NetworkNotAllowed,
            CoreError::Closed,
            CoreError::Timeout,
            CoreError::Invalid("i".into()),
            CoreError::Io("o".into()),
            CoreError::Db("d".into()),
            CoreError::Protocol("p".into()),
            CoreError::Crypto("k".into()),
        ];
        for e in &all {
            match e {
                CoreError::NoSpace { .. }
                | CoreError::SourceMissing
                | CoreError::NotFound(_)
                | CoreError::Corrupt(_)
                | CoreError::WrongPassword
                | CoreError::WrongDeviceCode
                | CoreError::TooManyAttempts { .. }
                | CoreError::VersionMismatch { .. }
                | CoreError::NotMember
                | CoreError::NoGroup
                | CoreError::NetworkNotAllowed
                | CoreError::Closed
                | CoreError::Timeout
                | CoreError::Invalid(_)
                | CoreError::Io(_)
                | CoreError::Db(_)
                | CoreError::Protocol(_)
                | CoreError::Crypto(_) => {}
            }
        }
        all
    }

    // Case: every CoreError variant (18, one sample each; the sample list is checked to be
    // exhaustive at compile time) converted to FfiError; and WrongPassword with attempts_left
    // None versus Some(0..=5).
    // Expected: each maps to exactly the same-named FfiError with the same payload, in order:
    // NoSpace{5}, SourceMissing, NotFound{"x"}, Corrupt{"c"}, WrongPassword{attempts_left: None},
    // WrongDeviceCode, TooManyAttempts{30}, VersionMismatch{1,2,3,4}, NotMember, NoGroup,
    // NetworkNotAllowed, Closed, Timeout, Invalid{"i"}, Io{"o"}, Db{"d"}, Protocol{"p"},
    // Crypto{"k"}; the 18 results are pairwise different. The conversion never invents an
    // estimate (attempts_left is None; only `join` fills it in); WrongPassword with Some(n) is a
    // different value for every n and differs from None, and both forms read
    // "wrong group password".
    #[test]
    fn every_core_error_maps() {
        let expected = vec![
            FfiError::NoSpace { needed: 5 },
            FfiError::SourceMissing,
            FfiError::NotFound { what: "x".into() },
            FfiError::Corrupt { detail: "c".into() },
            FfiError::WrongPassword {
                attempts_left: None,
            },
            FfiError::WrongDeviceCode,
            FfiError::TooManyAttempts {
                retry_after_secs: 30,
            },
            FfiError::VersionMismatch {
                peer_min: 1,
                peer_max: 2,
                ours_min: 3,
                ours_max: 4,
            },
            FfiError::NotMember,
            FfiError::NoGroup,
            FfiError::NetworkNotAllowed,
            FfiError::Closed,
            FfiError::Timeout,
            FfiError::Invalid { detail: "i".into() },
            FfiError::Io { detail: "o".into() },
            FfiError::Db { detail: "d".into() },
            FfiError::Protocol { detail: "p".into() },
            FfiError::Crypto { detail: "k".into() },
        ];
        let got: Vec<FfiError> = one_of_each().into_iter().map(FfiError::from).collect();
        assert_eq!(got.len(), 18);
        assert_eq!(got, expected);
        for (i, a) in got.iter().enumerate() {
            for b in &got[i + 1..] {
                assert_ne!(a, b);
            }
        }

        // attempts_left: None from the conversion; Some(n) only from join.
        let none = FfiError::from(CoreError::WrongPassword);
        assert_eq!(
            none,
            FfiError::WrongPassword {
                attempts_left: None
            }
        );
        assert_eq!(none.to_string(), "wrong group password");
        let somes: Vec<FfiError> = (0..=5)
            .map(|n| FfiError::WrongPassword {
                attempts_left: Some(n),
            })
            .collect();
        for (i, s) in somes.iter().enumerate() {
            assert_ne!(*s, none);
            assert_eq!(s.to_string(), "wrong group password");
            for t in &somes[i + 1..] {
                assert_ne!(s, t);
            }
        }
    }
}

/// The complete mapping table and the message of every case.
#[cfg(test)]
mod table_tests {
    use super::*;

    // Case: every `CoreError` variant, one by one (payloads included: empty, unicode, 0 and
    // u64::MAX).
    // Expected: the `FfiError` case of the same name with the same payload; `WrongPassword`
    // gets `attempts_left: None` (only `join` fills it in).
    #[test]
    fn all_eighteen_core_errors_map_one_to_one() {
        let rows: Vec<(CoreError, FfiError)> = vec![
            (
                CoreError::NoSpace { needed: 0 },
                FfiError::NoSpace { needed: 0 },
            ),
            (
                CoreError::NoSpace { needed: u64::MAX },
                FfiError::NoSpace { needed: u64::MAX },
            ),
            (CoreError::SourceMissing, FfiError::SourceMissing),
            (
                CoreError::NotFound("favorite 00ff".into()),
                FfiError::NotFound {
                    what: "favorite 00ff".into(),
                },
            ),
            (
                CoreError::NotFound(String::new()),
                FfiError::NotFound {
                    what: String::new(),
                },
            ),
            (
                CoreError::Corrupt("stored identity".into()),
                FfiError::Corrupt {
                    detail: "stored identity".into(),
                },
            ),
            (
                CoreError::WrongPassword,
                FfiError::WrongPassword {
                    attempts_left: None,
                },
            ),
            (CoreError::WrongDeviceCode, FfiError::WrongDeviceCode),
            (
                CoreError::TooManyAttempts {
                    retry_after_secs: 300,
                },
                FfiError::TooManyAttempts {
                    retry_after_secs: 300,
                },
            ),
            (
                CoreError::VersionMismatch {
                    peer_min: 99,
                    peer_max: 100,
                    ours_min: 1,
                    ours_max: 2,
                },
                FfiError::VersionMismatch {
                    peer_min: 99,
                    peer_max: 100,
                    ours_min: 1,
                    ours_max: 2,
                },
            ),
            (CoreError::NotMember, FfiError::NotMember),
            (CoreError::NoGroup, FfiError::NoGroup),
            (CoreError::NetworkNotAllowed, FfiError::NetworkNotAllowed),
            (CoreError::Closed, FfiError::Closed),
            (CoreError::Timeout, FfiError::Timeout),
            (
                CoreError::Invalid("名字太长 🚫".into()),
                FfiError::Invalid {
                    detail: "名字太长 🚫".into(),
                },
            ),
            (
                CoreError::Io("disk".into()),
                FfiError::Io {
                    detail: "disk".into(),
                },
            ),
            (
                CoreError::Db("locked".into()),
                FfiError::Db {
                    detail: "locked".into(),
                },
            ),
            (
                CoreError::Protocol("join refused".into()),
                FfiError::Protocol {
                    detail: "join refused".into(),
                },
            ),
            (
                CoreError::Crypto("argon2".into()),
                FfiError::Crypto {
                    detail: "argon2".into(),
                },
            ),
        ];
        for (core, ffi) in rows {
            let label = format!("{core:?}");
            assert_eq!(FfiError::from(core), ffi, "{label}");
        }
    }

    // Case: a `std::io::Error` (file not found; permission denied) converted to `FfiError`.
    // Expected: `Io` with the OS error text as detail.
    #[test]
    fn io_errors_become_io_with_the_os_text() {
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied,
        ] {
            let e = std::io::Error::new(kind, "the reason");
            assert_eq!(
                FfiError::from(e),
                FfiError::Io {
                    detail: "the reason".into()
                },
                "{kind:?}"
            );
        }
    }

    // Case: a foreign callback threw something that is not an `FfiError`.
    // Expected: `Internal` carrying the callback's reason text.
    #[test]
    fn unexpected_callback_errors_become_internal() {
        let e = uniffi::UnexpectedUniFFICallbackError {
            reason: "NSError 42".into(),
        };
        assert_eq!(
            FfiError::from(e),
            FfiError::Internal {
                detail: "NSError 42".into()
            }
        );
    }

    // Case: the diagnostic message (`Display`) of every `FfiError` case.
    // Expected: the fixed English text in the row (the apps never show these; logs do).
    #[test]
    fn display_text_of_every_case() {
        let d = |s: &str| s.to_string();
        let rows: Vec<(FfiError, &str)> = vec![
            (
                FfiError::NoSpace { needed: 12 },
                "not enough free space: need 12 bytes",
            ),
            (
                FfiError::SourceMissing,
                "the original file is missing or unreadable",
            ),
            (FfiError::NotFound { what: d("id x") }, "not found: id x"),
            (
                FfiError::Corrupt { detail: d("hash") },
                "data failed verification: hash",
            ),
            (
                FfiError::WrongPassword {
                    attempts_left: Some(3),
                },
                "wrong group password",
            ),
            (FfiError::WrongDeviceCode, "wrong or expired device code"),
            (
                FfiError::TooManyAttempts {
                    retry_after_secs: 30,
                },
                "too many attempts; retry after 30 s",
            ),
            (
                FfiError::VersionMismatch {
                    peer_min: 1,
                    peer_max: 1,
                    ours_min: 2,
                    ours_max: 2,
                },
                "incompatible protocol version",
            ),
            (FfiError::NotMember, "device is not a member of this group"),
            (FfiError::NoGroup, "no sync group on this device"),
            (
                FfiError::NetworkNotAllowed,
                "sync is not allowed on the current network",
            ),
            (FfiError::Closed, "connection closed"),
            (FfiError::Timeout, "timed out"),
            (
                FfiError::Invalid { detail: d("empty") },
                "invalid input: empty",
            ),
            (FfiError::Io { detail: d("disk") }, "i/o error: disk"),
            (FfiError::Db { detail: d("busy") }, "database error: busy"),
            (
                FfiError::Protocol { detail: d("frame") },
                "protocol error: frame",
            ),
            (FfiError::Crypto { detail: d("mac") }, "crypto error: mac"),
            (
                FfiError::Internal { detail: d("bug") },
                "internal error: bug",
            ),
        ];
        assert_eq!(rows.len(), 19, "one row per FfiError case");
        for (e, want) in rows {
            assert_eq!(e.to_string(), want);
        }
    }
}
