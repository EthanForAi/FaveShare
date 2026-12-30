//! Where my devices were last reached (`sent.routes`, `docs/protocol-send.md` §5).

mod common;

use common::*;
use lp_model::DeviceId;

const MAC: DeviceId = DeviceId([7; 16]);

fn endpoints(s: &lp_store::Store) -> Vec<String> {
    s.sent_routes().unwrap()[&MAC].endpoints.clone()
}

// Case: a device reached by name and address, again at the same name with another address.
// Expected: the newest first, the name once and in front, the old address after the new one.
#[test]
fn the_newest_endpoints_come_first_without_repeats() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let at = |e: &[&str]| {
        let e: Vec<String> = e.iter().map(|e| e.to_string()).collect();
        s.note_sent_route_at(&MAC, Some("lp-mac"), &e).unwrap();
    };
    at(&["Mac.local:49154", "10.0.0.5:49154"]);
    at(&["Mac.local:49154", "192.168.3.224:49154"]);
    assert_eq!(
        endpoints(&s),
        ["Mac.local:49154", "192.168.3.224:49154", "10.0.0.5:49154"]
    );
    assert_eq!(
        s.sent_routes().unwrap()[&MAC].instance.as_deref(),
        Some("lp-mac")
    );
}

// Case: link-local IPv6 addresses without an interface (fe80:: to febf::), one with its
// interface, a global and a unique-local IPv6 address, and an IPv4 link-local one.
// Expected: only those without an interface are left out; the instance and the time are kept
// even when nothing else is.
#[test]
fn a_link_local_address_without_its_interface_is_not_kept() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    s.note_sent_route(&MAC, Some("lp-mac"), "[fe80::1]:49154")
        .unwrap();
    let r = s.sent_routes().unwrap()[&MAC].clone();
    assert!(r.endpoints.is_empty());
    assert_eq!(r.instance.as_deref(), Some("lp-mac"));
    assert!(r.seen_ms > 0);
    for e in [
        "[febf::1]:1",
        "[fec0::1]:1",
        "[fd00::1]:1",
        "[2001:db8::1]:1",
        "169.254.1.2:1",
        "[fe80::1%en0]:1",
    ] {
        s.note_sent_route(&MAC, None, e).unwrap();
    }
    assert_eq!(
        endpoints(&s),
        [
            "[fe80::1%en0]:1",
            "169.254.1.2:1",
            "[2001:db8::1]:1",
            "[fd00::1]:1",
            "[fec0::1]:1"
        ]
    );
}

// Case: a list as the user's iPhone had it (2026-12-13): seven link-local addresses stored by an
// older build and one real one; then the device is reached by name.
// Expected: the old link-local ones are gone; the name is first, the real address stays.
#[test]
fn addresses_an_older_build_stored_are_cleaned_up() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let mut old: Vec<String> = (1..=7).map(|n| format!("[fe80::{n}]:49154")).collect();
    old.insert(2, "10.243.113.55:49154".into());
    s.set_setting(
        "sent.routes",
        &serde_json::json!({ MAC.to_hex(): { "i": "lp-mac", "e": old, "t": 5 } }),
    )
    .unwrap();
    s.note_sent_route_at(
        &MAC,
        None,
        &["Mac.local:49154".into(), "[fe80::9]:49154".into()],
    )
    .unwrap();
    assert_eq!(endpoints(&s), ["Mac.local:49154", "10.243.113.55:49154"]);
    assert_eq!(
        s.sent_routes().unwrap()[&MAC].instance.as_deref(),
        Some("lp-mac")
    );
}

// Case: ten different addresses, one after the other.
// Expected: the newest eight, newest first.
#[test]
fn at_most_eight_endpoints_are_kept() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    for n in 1..=10 {
        s.note_sent_route(&MAC, None, &format!("10.0.0.{n}:7000"))
            .unwrap();
    }
    let want: Vec<String> = (3..=10).rev().map(|n| format!("10.0.0.{n}:7000")).collect();
    assert_eq!(endpoints(&s), want);
}
