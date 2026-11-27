//! Password stretching: `verifier = Argon2id(password, salt)`.

use lp_model::{CoreError, Result};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Argon2id cost parameters. They travel with the group configuration (and in the join
/// challenge) so they can be raised later without breaking existing groups.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Passes.
    pub t: u32,
    /// Lanes.
    pub p: u32,
}

impl KdfParams {
    /// Production parameters: 64 MiB, 8 passes, 1 lane (Argon2id v1.3, 32-byte output);
    /// measured 170 ms on an M4 Pro (release build); slower M-series chips and iPhones are
    /// expected to stay under ~300 ms (to be measured on devices).
    /// See `docs/protocol.md` for the measured cost.
    pub const DEFAULT: KdfParams = KdfParams {
        m_kib: 64 * 1024,
        t: 8,
        p: 1,
    };
    /// Lowest parameters accepted when a group is created or its password changed.
    pub const MIN: KdfParams = KdfParams {
        m_kib: 19 * 1024,
        t: 2,
        p: 1,
    };
    /// Highest parameters a joiner accepts from an admitter (protects against a malicious
    /// admitter asking for gigabytes of memory).
    pub const MAX: KdfParams = KdfParams {
        m_kib: 512 * 1024,
        t: 16,
        p: 8,
    };
    /// Very cheap parameters for tests only. Never use in a real group.
    pub const INSECURE_TEST: KdfParams = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    /// Whether the parameters are within the range a joiner accepts.
    pub fn within_max(&self) -> bool {
        self.m_kib <= Self::MAX.m_kib
            && self.t <= Self::MAX.t
            && self.p <= Self::MAX.p
            && self.p >= 1
            && self.t >= 1
    }
    /// Whether the parameters meet the production floor.
    pub fn meets_min(&self) -> bool {
        self.m_kib >= Self::MIN.m_kib && self.t >= Self::MIN.t && self.p >= Self::MIN.p
    }
}

/// Minimum password length in characters (PRD: at least 10).
pub const MIN_PASSWORD_CHARS: usize = 10;

/// Check the group password rules.
pub fn check_password_rules(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(CoreError::Invalid(format!(
            "password must have at least {MIN_PASSWORD_CHARS} characters"
        )));
    }
    Ok(())
}

/// `Argon2id(password, salt)` with 32 bytes of output. CPU- and memory-heavy (about
/// 0.2 s with [`KdfParams::DEFAULT`]); call from a blocking context.
pub fn derive_verifier(
    password: &str,
    salt: &[u8; 16],
    params: KdfParams,
) -> Result<Zeroizing<[u8; 32]>> {
    if !params.within_max() {
        return Err(CoreError::Invalid("KDF parameters out of range".into()));
    }
    let p = argon2::Params::new(params.m_kib, params.t, params.p, Some(32))
        .map_err(|e| CoreError::Crypto(format!("argon2 params: {e}")))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p);
    let mut out = Zeroizing::new([0u8; 32]);
    a.hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|e| CoreError::Crypto(format!("argon2: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: passwords "short", 9 digits, 10 digits, 9 and 10 Chinese characters.
    // Expected: 9 digits and 9 Chinese characters are rejected, 10 of either are accepted (length in
    // characters, not bytes); "short" is rejected.
    #[test]
    fn password_rules() {
        assert!(check_password_rules("short").is_err());
        assert!(check_password_rules("123456789").is_err());
        assert!(check_password_rules("1234567890").is_ok());
        // Counted in characters, not bytes.
        assert!(check_password_rules("密码密码密码密码密").is_err());
        assert!(check_password_rules("密码密码密码密码密码").is_ok());
    }

    // Case: derive with the same password and salt twice, a one-letter-different password, another
    // salt, and memory cost 1 << 30 KiB.
    // Expected: the same inputs give equal verifiers, a changed password or salt gives a different
    // one, and the huge memory cost returns an error.
    #[test]
    fn verifier_depends_on_password_and_salt() {
        let p = KdfParams::INSECURE_TEST;
        let a = derive_verifier("correct horse", &[1; 16], p).unwrap();
        let b = derive_verifier("correct horse", &[1; 16], p).unwrap();
        let c = derive_verifier("correct horsf", &[1; 16], p).unwrap();
        let d = derive_verifier("correct horse", &[2; 16], p).unwrap();
        assert_eq!(*a, *b);
        assert_ne!(*a, *c);
        assert_ne!(*a, *d);
        assert!(derive_verifier(
            "x",
            &[0; 16],
            KdfParams {
                m_kib: 1 << 30,
                t: 1,
                p: 1
            }
        )
        .is_err());
    }

    /// Prints the cost of the production parameters. Run with
    /// `cargo test -p lp-crypto --release -- --ignored kdf_timing --nocapture`.
    // Case: 5 hashes each with the DEFAULT and MIN parameters (ignored; manual timing run).
    // Expected: every derive_verifier call returns Ok; the time per hash is only printed, not checked.
    #[test]
    #[ignore]
    fn kdf_timing() {
        for params in [KdfParams::DEFAULT, KdfParams::MIN] {
            let start = std::time::Instant::now();
            let n = 5;
            for _ in 0..n {
                derive_verifier("correct horse battery", &[7; 16], params).unwrap();
            }
            println!("{params:?}: {:?} per hash", start.elapsed() / n);
        }
    }
}
