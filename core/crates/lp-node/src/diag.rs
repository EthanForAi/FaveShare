//! What the activity log says about this device's network and groups, so two devices' logs show
//! at a glance whether they can sync: their addresses (same network?) and a fingerprint of each
//! group they are in (same group?). Never the group id itself, nothing a user typed.

use crate::node::{lock, Inner};
use lp_crypto::membership;
use lp_model::SyncStore;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// Eight hex digits naming a group in the log: equal on every device of that group, different
/// for different groups, and not the group id (which the log must not reveal).
pub(crate) fn group_fingerprint(group_id: &[u8; 16]) -> String {
    let mut h = Sha256::new();
    h.update(b"lp-log-group");
    h.update(group_id);
    let d = h.finalize();
    lp_model::bytes::to_hex(&d[..4])
}

/// This device's IPv4 address on the network Bonjour uses: the source address the system picks
/// for the mDNS multicast group. `connect` on a UDP socket only picks a route; nothing is sent.
pub(crate) fn local_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).ok()?;
    sock.connect(SocketAddr::from((Ipv4Addr::new(224, 0, 0, 251), 5353)))
        .ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(a) if !a.is_unspecified() => Some(a),
        _ => None,
    }
}

/// One group's part of the summary: "none", or "<fingerprint> (<n> devices)" with ", removed"
/// when this device is no member of it any more.
pub(crate) fn group_part(
    cfg: Option<&lp_crypto::GroupConfig>,
    log: &[lp_model::MemberEntry],
    me: &lp_model::DeviceId,
    removed: bool,
) -> String {
    let Some(cfg) = cfg else {
        return "none".into();
    };
    let st = membership::derive(log);
    let n = st.members.iter().filter(|m| !m.removed).count();
    let gone = removed || !st.is_member(me);
    format!(
        "{} ({n} device{}{})",
        group_fingerprint(&cfg.group_id),
        if n == 1 { "" } else { "s" },
        if gone { ", removed" } else { "" }
    )
}

impl Inner {
    /// "address=… my_devices=… shared=…", for the log.
    pub(crate) fn net_summary(&self) -> String {
        let address = local_ipv4().map_or_else(|| "unknown".to_string(), |a| a.to_string());
        let removed = lock(&self.state).removed;
        let personal = group_part(
            self.group.config().ok().flatten().as_ref(),
            &self.store.membership_log().unwrap_or_default(),
            &self.device,
            removed,
        );
        let shared = group_part(
            self.shared.config().ok().flatten().as_ref(),
            &self.store.shared_log().unwrap_or_default(),
            &self.device,
            false,
        );
        format!("address={address} my_devices={personal} shared={shared}")
    }

    /// Log [`Inner::net_summary`] when it differs from the last one logged (at start, and each
    /// time sync may start again: the network, the group or the address may have changed).
    pub(crate) fn log_net_summary(&self) {
        let now = self.net_summary();
        let mut last = lock(&self.last_net_summary);
        if *last != now {
            tracing::info!("{now}");
            *last = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::DeviceId;

    // Case: fingerprints of group ids.
    // Expected: 8 lowercase hex digits; the same id gives the same fingerprint; two ids give
    // different ones; the fingerprint is not a prefix of the id's own hex.
    #[test]
    fn fingerprint_is_stable_short_and_not_the_id() {
        let a = group_fingerprint(&[7; 16]);
        let b = group_fingerprint(&[8; 16]);
        assert_eq!(a.len(), 8);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(a, group_fingerprint(&[7; 16]));
        assert_ne!(a, b);
        assert!(!lp_model::bytes::to_hex(&[7u8; 16]).starts_with(&a));
    }

    // Case: no group configuration.
    // Expected: "none", whatever the log holds.
    #[test]
    fn group_part_without_a_group_is_none() {
        assert_eq!(group_part(None, &[], &DeviceId([1; 16]), false), "none");
        assert_eq!(group_part(None, &[], &DeviceId([1; 16]), true), "none");
    }

    // Case: the local address.
    // Expected: when one is found it is a real IPv4 address (not 0.0.0.0); on a machine
    // without a network there may be none, and that is not an error.
    #[test]
    fn local_ipv4_is_never_unspecified() {
        if let Some(a) = local_ipv4() {
            assert!(!a.is_unspecified());
        }
    }
}
