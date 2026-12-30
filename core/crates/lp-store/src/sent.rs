//! Items sent on purpose from another of this person's devices ("Send to …" in a phone's share
//! sheet, `docs/protocol-send.md`), and where this person's devices were last reached.
//!
//! * A sent item lands in History like a clip copied here: text in the row, a file already in
//!   the asset store (verified by the transfer). It is marked `sent`: it follows the History
//!   limits (retention, Clear, remove) instead of the 30-minute clipboard window, and it is
//!   never offered on to other devices.
//! * Routes: the Bonjour instance and addresses each of my devices was last reached at, so a
//!   phone that has just started (the share sheet) can dial a device before Bonjour answers,
//!   and so the iPhone app can hand them to its Share Extension.

use crate::Store;
use lp_model::{wall_ms, AssetHash, CoreError, DeviceId, FavoriteKind, RecordId, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Setting key holding the routes (JSON object keyed by device hex).
const ROUTES_KEY: &str = "sent.routes";
/// Routes kept at most (oldest dropped first).
const MAX_ROUTES: usize = 32;
/// Addresses kept per device.
const MAX_ENDPOINTS: usize = 8;

/// Where one of my devices was last reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentRoute {
    /// Its Bonjour instance name, if it was found by browsing.
    pub instance: Option<String>,
    /// `host:port` (or `[v6]:port`) it answered on, newest first.
    pub endpoints: Vec<String>,
    /// When (Unix ms).
    pub seen_ms: u64,
}

/// `[fe80::…]:port` with no `%interface`: the OS can't tell which network it is on.
fn is_unscoped_link_local(endpoint: &str) -> bool {
    endpoint
        .strip_prefix('[')
        .and_then(|e| e.split_once(']'))
        .and_then(|(host, _)| host.parse::<std::net::Ipv6Addr>().ok())
        .is_some_and(|ip| ip.segments()[0] & 0xffc0 == 0xfe80)
}

impl Store {
    /// Adds a text, link or code item sent by `from`. `None` when History is off here.
    pub fn add_sent_text(
        &self,
        from: &DeviceId,
        kind: FavoriteKind,
        text: &str,
    ) -> Result<Option<RecordId>> {
        if !kind.is_textual() {
            return Err(CoreError::Invalid("not a text kind".into()));
        }
        if text.is_empty() {
            return Err(CoreError::Invalid("empty text".into()));
        }
        if !self.settings()?.history_enabled {
            return Ok(None);
        }
        let id = self.history().insert_sent(
            from,
            kind,
            Some(text),
            None,
            None,
            Some(text.len() as u64),
            None,
            None,
            wall_ms(),
        )?;
        self.history().notify_changed();
        Ok(Some(id))
    }

    /// Adds a file `from` sent; its bytes must already be in the asset store under `hash`.
    /// `None` when History is off here.
    #[allow(clippy::too_many_arguments)]
    pub fn add_sent_file(
        &self,
        from: &DeviceId,
        kind: FavoriteKind,
        name: &str,
        mime: Option<&str>,
        size: u64,
        hash: &AssetHash,
        thumb: Option<&[u8]>,
    ) -> Result<Option<RecordId>> {
        if kind.is_textual() {
            return Err(CoreError::Invalid("not a file kind".into()));
        }
        if !self.paths.asset(hash).is_file() {
            return Err(CoreError::NotFound(format!("file {hash}")));
        }
        if !self.settings()?.history_enabled {
            return Ok(None);
        }
        let id = self.history().insert_sent(
            from,
            kind,
            None,
            Some(name).filter(|n| !n.is_empty()),
            mime,
            Some(size),
            Some(hash),
            thumb,
            wall_ms(),
        )?;
        self.history().notify_changed();
        Ok(Some(id))
    }

    /// Where my devices were last reached, by device.
    pub fn sent_routes(&self) -> Result<BTreeMap<DeviceId, SentRoute>> {
        let mut out = BTreeMap::new();
        let Some(Value::Object(m)) = self.get_setting(ROUTES_KEY)? else {
            return Ok(out);
        };
        for (k, v) in m {
            let Some(dev) = DeviceId::from_hex(&k) else {
                continue;
            };
            let instance = v.get("i").and_then(Value::as_str).map(str::to_string);
            let endpoints = v
                .get("e")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|e| e.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let seen_ms = v.get("t").and_then(Value::as_u64).unwrap_or(0);
            out.insert(
                dev,
                SentRoute {
                    instance,
                    endpoints,
                    seen_ms,
                },
            );
        }
        Ok(out)
    }

    /// Remembers that `device` answered at `endpoint` (its Bonjour `instance`, if known). See
    /// [`Store::note_sent_route_at`].
    pub fn note_sent_route(
        &self,
        device: &DeviceId,
        instance: Option<&str>,
        endpoint: &str,
    ) -> Result<()> {
        self.note_sent_route_at(device, instance, &[endpoint.to_string()])
    }

    /// Remembers that `device` was just reached (its Bonjour `instance`, if known) and how to
    /// dial it: `endpoints`, best first, move to the front; at most 8 per device and 32 devices
    /// are kept. A link-local IPv6 address without its interface can't be dialed ("No route to
    /// host"), so none is kept, also not those an older build stored: they filled the list and
    /// left the iPhone's share sheet no address that worked (2026-12-15).
    pub fn note_sent_route_at(
        &self,
        device: &DeviceId,
        instance: Option<&str>,
        endpoints: &[String],
    ) -> Result<()> {
        let mut all = self.sent_routes()?;
        let r = all.entry(*device).or_default();
        if let Some(i) = instance {
            r.instance = Some(i.to_string());
        }
        let mut list: Vec<String> = Vec::new();
        for e in endpoints.iter().chain(&r.endpoints) {
            if !is_unscoped_link_local(e) && !list.contains(e) {
                list.push(e.clone());
            }
        }
        list.truncate(MAX_ENDPOINTS);
        r.endpoints = list;
        r.seen_ms = wall_ms();
        while all.len() > MAX_ROUTES {
            let oldest = all
                .iter()
                .min_by_key(|(_, r)| r.seen_ms)
                .map(|(d, _)| *d)
                .expect("not empty");
            all.remove(&oldest);
        }
        self.save_routes(&all)
    }

    /// Forgets the routes of devices that are not in `keep` (removed devices).
    pub fn retain_sent_routes(&self, keep: &[DeviceId]) -> Result<()> {
        let mut all = self.sent_routes()?;
        let before = all.len();
        all.retain(|d, _| keep.contains(d));
        if all.len() != before {
            self.save_routes(&all)?;
        }
        Ok(())
    }

    fn save_routes(&self, all: &BTreeMap<DeviceId, SentRoute>) -> Result<()> {
        let mut m = Map::new();
        for (d, r) in all {
            m.insert(
                d.to_hex(),
                json!({ "i": r.instance, "e": r.endpoints, "t": r.seen_ms }),
            );
        }
        self.set_setting(ROUTES_KEY, &Value::Object(m))
    }
}
