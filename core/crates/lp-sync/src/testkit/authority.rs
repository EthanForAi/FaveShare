//! A permissive group authority for tests.

use lp_model::{DeviceId, GroupAuthority, MemberEntry, MemberOp, People, Result};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// Accepts every new entry (no signature checks). Membership follows the log: `Add` makes a
/// device a member, `Remove` removes it. With no `Add` entries at all, everyone is a member.
/// The group configuration blob starts with a big-endian `u32` epoch; the newest epoch wins.
/// [`GroupAuthority::people`] is the single-person view unless set with
/// [`TestAuthority::set_people`].
#[derive(Default)]
pub struct TestAuthority {
    config: Mutex<Option<Vec<u8>>>,
    people: Mutex<Option<People>>,
}

impl TestAuthority {
    pub fn new() -> Self {
        Self::default()
    }
    /// With an initial group configuration.
    pub fn with_config(blob: Vec<u8>) -> Self {
        TestAuthority {
            config: Mutex::new(Some(blob)),
            people: Mutex::new(None),
        }
    }
    /// Use this device → person view (teams).
    pub fn set_people(&self, people: People) {
        if let Ok(mut p) = self.people.lock() {
            *p = Some(people);
        }
    }
    /// Current configuration.
    pub fn config(&self) -> Option<Vec<u8>> {
        self.config.lock().ok().and_then(|c| c.clone())
    }
    /// Make a configuration blob for `epoch`.
    pub fn config_blob(epoch: u32, payload: &[u8]) -> Vec<u8> {
        let mut v = epoch.to_be_bytes().to_vec();
        v.extend_from_slice(payload);
        v
    }
    fn epoch(b: &[u8]) -> Option<u32> {
        Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
    }
}

impl GroupAuthority for TestAuthority {
    fn accept_members(
        &self,
        local_log: &[MemberEntry],
        incoming: &[MemberEntry],
    ) -> Vec<MemberEntry> {
        let mut seen: BTreeSet<_> = local_log.iter().map(|e| e.id).collect();
        incoming
            .iter()
            .filter(|e| seen.insert(e.id))
            .cloned()
            .collect()
    }

    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool {
        if !log.iter().any(|e| matches!(e.op, MemberOp::Add { .. })) {
            return true;
        }
        let mut member = false;
        for e in log {
            match &e.op {
                MemberOp::Add { device: d, .. } if d == device => member = true,
                MemberOp::Remove { device: d } if d == device => member = false,
                _ => {}
            }
        }
        member
    }

    fn people(&self, _log: &[MemberEntry]) -> People {
        self.people
            .lock()
            .ok()
            .and_then(|p| p.clone())
            .unwrap_or_default()
    }

    fn group_config(&self) -> Option<Vec<u8>> {
        self.config()
    }

    fn apply_group_config(&self, blob: &[u8]) -> Result<bool> {
        let new = Self::epoch(blob)
            .ok_or_else(|| lp_model::CoreError::Invalid("bad group config".into()))?;
        let mut c = self
            .config
            .lock()
            .map_err(|_| lp_model::CoreError::Invalid("lock".into()))?;
        let cur = c.as_deref().and_then(Self::epoch);
        if cur.is_none_or(|e| new > e) {
            *c = Some(blob.to_vec());
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
