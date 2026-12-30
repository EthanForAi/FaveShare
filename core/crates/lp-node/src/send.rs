//! "Send to …" (`docs/protocol-send.md`): a phone's share sheet sends photos, videos, files,
//! text and links straight to one of the same person's devices, which puts them in History
//! (and, if its app's setting says so, on the clipboard). No sync session, no library record.
//!
//! * A connection of its own (`Preamble::Send`), Noise XX with a prologue of its own
//!   ([`SEND_PROLOGUE`] + the My devices group id), so a send can never be mistaken for a sync
//!   session or the other way round.
//! * The receiver accepts only a current member of its My devices group that is the **same
//!   person** as itself. Teammates can't send here.
//! * The sender checks that the device that answered is the one it meant (its Noise key is the
//!   target's key in the membership log, or in the [`SendKit`]).
//! * Files are sent whole, in order, after the receiver says how much of each it has
//!   (resume after a cut; an identical file already here is not sent again). Each file is
//!   verified against its SHA-256 before it is shown.
//! * The sender can be the running node ([`Node::send_items`], Android, the iPhone app) or a
//!   helper process holding only a [`SendKit`] ([`send_with_kit`], the iPhone Share
//!   Extension): the kit has the device's Noise key, never its signing key.

use crate::node::{lock, Inner, Node};
use crate::wire::Preamble;
use lp_crypto::membership;
use lp_crypto::{secure_initiate, secure_respond, DeviceIdentity};
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::clips::{CLIP_MAX_TEXT_BYTES, CLIP_THUMB_MAX_BYTES};
use lp_model::ids::Key32;
use lp_model::{
    AssetHash, AssetPresence, AssetStore, CoreError, CoreEvent, DeviceId, DeviceKind, EventSink,
    FavoriteKind, FrameReceiver, FrameSender, RecordId, Result, SyncStore, MAX_FRAME_BYTES,
};
use lp_net::{dial_endpoint, Endpoint, SocketOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

/// Prologue prefix of a send connection; the My devices group id follows.
pub const SEND_PROLOGUE: &[u8] = b"localpocket-send-v1";
/// Items in one send.
pub const MAX_SEND_ITEMS: usize = 100;
/// Bytes of one chunk frame (a frame may carry up to 2 MiB).
pub const SEND_CHUNK_BYTES: usize = 256 * 1024;
/// How long either side waits for the other's next message.
pub const SEND_STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest file or picture name kept.
const MAX_NAME_CHARS: usize = 255;
/// Start offset meaning "already here, don't send it".
const SKIP: u64 = u64::MAX;
/// Kit format version.
const KIT_VERSION: u32 = 1;

fn send_prologue(group_id: &[u8; 16]) -> Vec<u8> {
    let mut p = SEND_PROLOGUE.to_vec();
    p.extend_from_slice(group_id);
    p
}

// ------------------------------------------------------------------ public types

/// One thing to send: text (`text`) or a file on this device (`path`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendItem {
    pub kind: FavoriteKind,
    /// File name shown on the other device (files); ignored for text.
    pub name: Option<String>,
    pub mime: Option<String>,
    /// Text, link or code (textual kinds).
    pub text: Option<String>,
    /// The file to send (file kinds). Read twice: hashed first, then sent.
    pub path: Option<PathBuf>,
    /// A small JPEG preview (≤ 24 KB) the other device shows in History; optional.
    pub thumb: Option<Vec<u8>>,
}

/// Why the other device said no.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendRefusal {
    /// History is turned off there.
    HistoryOff,
    /// Not enough free space there.
    NoSpace { needed: u64 },
    /// It isn't one of my devices (another person's, or it left the group).
    NotYourDevice,
    /// It is receiving the same file another way right now; try again shortly.
    Busy,
    /// It runs a version of FaveShare without "Send to …".
    NeedsUpdate,
}

/// How a send ended (transport failures are `Err`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// `stored` items are in the other device's History; `failed` arrived damaged or could
    /// not be written there.
    Sent {
        stored: u32,
        failed: u32,
    },
    Refused(SendRefusal),
}

/// Bytes sent so far of the bytes that have to go (files already there don't count).
pub trait SendProgress: Send + Sync {
    fn progress(&self, done: u64, total: u64);
}

/// One of my devices this device can send to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendTarget {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    /// A sync session with it is running now (it is reachable).
    pub online: bool,
    /// When it was last reached at a known address (Unix ms), 0 if never.
    pub last_seen_ms: u64,
}

impl SendTarget {
    /// Computers first, then online, then by name.
    fn order_key(&self) -> (bool, bool, String) {
        let computer = matches!(self.kind, DeviceKind::Mac | DeviceKind::Windows);
        (!computer, !self.online, self.name.to_lowercase())
    }
}

/// A device a [`SendKit`] can send to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitTarget {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub dh_pub: Key32,
    /// Bonjour instance it was last found under (the extension matches browse results).
    #[serde(default)]
    pub instance: Option<String>,
    /// `host:port` it last answered on, newest first.
    #[serde(default)]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub last_seen_ms: u64,
}

/// Everything a helper process needs to send as this device: the device id, its Noise key
/// (secret: keep the kit in the Keychain), the My devices group id and the devices of my
/// person. No signing key, no group secret, no password.
#[derive(Serialize, Deserialize)]
pub struct SendKit {
    pub v: u32,
    pub device: DeviceId,
    #[serde(with = "lp_model::bytes::vec_bytes")]
    key: Vec<u8>,
    #[serde(with = "lp_model::bytes::vec_bytes")]
    group_id: Vec<u8>,
    /// This device's name (what the other device shows as the sender).
    pub name: String,
    pub targets: Vec<KitTarget>,
}

impl Drop for SendKit {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

impl SendKit {
    /// Reads a kit made by [`Node::send_kit`].
    pub fn decode(bytes: &[u8]) -> Result<SendKit> {
        let kit: SendKit = from_cbor(bytes).map_err(|_| CoreError::Corrupt("send kit".into()))?;
        if kit.v != KIT_VERSION || kit.key.len() != 32 || kit.group_id.len() != 16 {
            return Err(CoreError::Corrupt("send kit".into()));
        }
        Ok(kit)
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        Ok(Zeroizing::new(to_cbor(self)?))
    }

    fn identity(&self) -> DeviceIdentity {
        let mut k = Zeroizing::new([0u8; 32]);
        k.copy_from_slice(&self.key);
        DeviceIdentity::noise_only(self.device, &k)
    }

    fn group_id(&self) -> [u8; 16] {
        let mut g = [0u8; 16];
        g.copy_from_slice(&self.group_id);
        g
    }
}

// ------------------------------------------------------------------ wire messages

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct OfferItem {
    /// `FavoriteKind::as_str`.
    kind: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mime: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    hash: Option<AssetHash>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "lp_model::bytes::opt_vec_bytes"
    )]
    thumb: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Msg {
    /// Sender → receiver, first: what comes.
    Offer { items: Vec<OfferItem> },
    /// Receiver → sender. `start[i]`: offset to send item `i` from (`u64::MAX`: don't send
    /// it; text items and files already here). `refusal`: a [`refusal_code`] when `ok` is false.
    Answer {
        ok: bool,
        #[serde(default)]
        refusal: Option<String>,
        #[serde(default)]
        needed: u64,
        #[serde(default)]
        start: Vec<u64>,
    },
    /// Sender → receiver: bytes of item `i` at `offset`.
    Chunk {
        i: u32,
        offset: u64,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        data: Vec<u8>,
    },
    /// Sender → receiver: item `i` is complete.
    End { i: u32 },
    /// Receiver → sender: item `i` verified and in History (`ok`), or not.
    Got { i: u32, ok: bool },
    /// Receiver → sender, last: how many items are in History.
    Done { stored: u32 },
}

fn refusal_code(r: SendRefusal) -> &'static str {
    match r {
        SendRefusal::HistoryOff => "history_off",
        SendRefusal::NoSpace { .. } => "no_space",
        SendRefusal::NotYourDevice => "not_yours",
        SendRefusal::Busy => "busy",
        SendRefusal::NeedsUpdate => "needs_update",
    }
}

fn refusal_from(code: Option<&str>, needed: u64) -> SendRefusal {
    match code {
        Some("history_off") => SendRefusal::HistoryOff,
        Some("no_space") => SendRefusal::NoSpace { needed },
        Some("busy") => SendRefusal::Busy,
        Some("not_yours") => SendRefusal::NotYourDevice,
        // A refusal this build doesn't know: the receiver is newer.
        _ => SendRefusal::NeedsUpdate,
    }
}

async fn send_msg<S: FrameSender>(tx: &mut S, m: &Msg) -> Result<()> {
    let b = to_cbor(m)?;
    if b.len() > MAX_FRAME_BYTES {
        return Err(CoreError::Invalid("too much text in one send".into()));
    }
    tx.send(b).await
}

async fn recv_msg<R: FrameReceiver>(rx: &mut R) -> Result<Option<Msg>> {
    match tokio::time::timeout(SEND_STEP_TIMEOUT, rx.recv()).await {
        Err(_) => Err(CoreError::Timeout),
        Ok(Err(e)) => Err(e),
        Ok(Ok(None)) => Ok(None),
        Ok(Ok(Some(f))) => from_cbor(&f)
            .map(Some)
            .map_err(|_| CoreError::Protocol("bad send message".into())),
    }
}

/// The file name kept on the receiving side: no path separators or control characters, at
/// most 255 characters. `None` if nothing is left.
fn clean_name(n: &str) -> Option<String> {
    let s: String = n
        .chars()
        .map(|c| match c {
            '/' | '\\' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(MAX_NAME_CHARS)
        .collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

// ------------------------------------------------------------------ sending

/// Hashes the files and builds the offer (blocking: reads every file once).
fn prepare(items: &[SendItem]) -> Result<Vec<OfferItem>> {
    if items.is_empty() {
        return Err(CoreError::Invalid("nothing to send".into()));
    }
    if items.len() > MAX_SEND_ITEMS {
        return Err(CoreError::Invalid(format!(
            "at most {MAX_SEND_ITEMS} items at a time"
        )));
    }
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let thumb = it
            .thumb
            .clone()
            .filter(|t| !t.is_empty() && t.len() <= CLIP_THUMB_MAX_BYTES);
        if it.kind.is_textual() {
            let text = it.text.clone().unwrap_or_default();
            if text.is_empty() {
                return Err(CoreError::Invalid("empty text".into()));
            }
            if text.len() > CLIP_MAX_TEXT_BYTES {
                return Err(CoreError::Invalid("text too long to send".into()));
            }
            out.push(OfferItem {
                kind: it.kind.as_str().to_string(),
                name: None,
                mime: None,
                size: text.len() as u64,
                text: Some(text),
                hash: None,
                thumb: None,
            });
            continue;
        }
        let path = it
            .path
            .as_ref()
            .ok_or_else(|| CoreError::Invalid("a file item needs a file".into()))?;
        let (hash, size) = hash_file(path)?;
        let name = it.name.as_deref().and_then(clean_name).or_else(|| {
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(clean_name)
        });
        out.push(OfferItem {
            kind: it.kind.as_str().to_string(),
            name,
            mime: it.mime.clone().filter(|m| !m.is_empty() && m.len() <= 255),
            size,
            text: None,
            hash: Some(hash),
            thumb,
        });
    }
    Ok(out)
}

fn hash_file(path: &std::path::Path) -> Result<(AssetHash, u64)> {
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => CoreError::SourceMissing,
        _ => CoreError::Io(e.to_string()),
    };
    let mut f = std::fs::File::open(path).map_err(io)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n_total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        n_total += n as u64;
    }
    Ok((AssetHash(h.finalize().into()), n_total))
}

/// An address to try, and whether it is one the target was known to answer on (only those
/// count as "it needs an update" when they close at once).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub endpoint: Endpoint,
    pub known: bool,
}

/// Turns route and Bonjour addresses into candidates, known ones first, without repeats.
pub(crate) fn candidates(known: &[String], other: &[String]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for (list, is_known) in [(known, true), (other, false)] {
        for s in list {
            let Ok(ep) = s.parse::<Endpoint>() else {
                continue;
            };
            if out.iter().any(|c| c.endpoint == ep) {
                continue;
            }
            out.push(Candidate {
                endpoint: ep,
                known: is_known,
            });
        }
    }
    out
}

/// The Share Extension's candidates: what a Bonjour browse found just now first, then the kit's
/// last-known addresses. The kit's can be stale (an old port, a `.local` name the extension
/// resolves slowly, an address from another network), and each one that hangs costs a whole
/// connect timeout before the next is dialed: with them first, a photo send to a Mac that was
/// right there timed out after 13–29 s (2026-12-03). An address in both lists stays `known`.
pub(crate) fn kit_candidates(kit: &[String], fresh: &[String]) -> Vec<Candidate> {
    let known: Vec<Endpoint> = candidates(kit, &[])
        .into_iter()
        .map(|c| c.endpoint)
        .collect();
    let mut out = candidates(fresh, kit);
    for c in &mut out {
        c.known = known.contains(&c.endpoint);
    }
    out
}

/// Dials the candidates until the target answers, then sends. Returns the outcome and the
/// address that worked.
pub(crate) async fn deliver(
    identity: &DeviceIdentity,
    group_id: &[u8; 16],
    target_dh: Key32,
    candidates: Vec<Candidate>,
    items: Vec<SendItem>,
    progress: Option<Arc<dyn SendProgress>>,
    connect_timeout: Duration,
) -> Result<(SendOutcome, Option<Endpoint>)> {
    let files = items.clone();
    let offer = tokio::task::spawn_blocking(move || prepare(&files))
        .await
        .map_err(|_| CoreError::Io("hashing stopped".into()))??;
    let prologue = send_prologue(group_id);
    let mut last = CoreError::NotFound("the device is not reachable on this network".into());
    let mut needs_update = false;
    // Addresses that couldn't be dialed are tried again, after a pause, until the dial window
    // is over. The first dial of a share sheet often fails at once (iOS local network access
    // settling in a new extension process: "No route to host") or while Wi-Fi wakes up, and a
    // second try a moment later works: the user had to tap the device again every time.
    let window_end = tokio::time::Instant::now() + dial_window(connect_timeout);
    let mut round = 0usize;
    let mut todo = candidates;
    while !todo.is_empty() {
        let mut undialed: Vec<Candidate> = Vec::new();
        for c in todo {
            let left = window_end.saturating_duration_since(tokio::time::Instant::now());
            let timeout = if round == 0 {
                connect_timeout
            } else {
                connect_timeout.min(left)
            };
            let conn = match dial_endpoint(&c.endpoint, timeout, &SocketOptions::default()).await {
                Ok(conn) => conn,
                Err(e) => {
                    last = e;
                    undialed.push(c);
                    continue;
                }
            };
            let (mut tx, rx, _) = conn.into_parts();
            if let Err(e) = tx.send(Preamble::Send.encode()).await {
                last = e;
                continue;
            }
            let hs = tokio::time::timeout(
                SEND_STEP_TIMEOUT,
                secure_initiate(tx, rx, identity, &prologue),
            )
            .await;
            let (stx, srx, key) = match hs {
                Ok(Ok(x)) => x,
                Ok(Err(CoreError::Closed)) => {
                    // An older FaveShare closes a connection kind it doesn't know at once.
                    if c.known {
                        needs_update = true;
                    }
                    last = CoreError::Closed;
                    continue;
                }
                Ok(Err(e)) => {
                    last = e;
                    continue;
                }
                Err(_) => {
                    last = CoreError::Timeout;
                    continue;
                }
            };
            if key != target_dh {
                // Another of my devices (or a stale address): not the one I meant.
                continue;
            }
            let outcome = run_sender(stx, srx, &items, &offer, progress.as_deref()).await?;
            return Ok((outcome, Some(c.endpoint)));
        }
        // Every address answered, or one said it is too old: nothing to dial again.
        if undialed.is_empty() || needs_update {
            break;
        }
        let pause = redial_pause(round);
        if tokio::time::Instant::now() + pause >= window_end {
            break;
        }
        tokio::time::sleep(pause).await;
        round += 1;
        todo = undialed;
    }
    if needs_update {
        return Ok((SendOutcome::Refused(SendRefusal::NeedsUpdate), None));
    }
    Err(last)
}

/// How long [`deliver`] keeps redialing addresses that couldn't be dialed: two and a half
/// connect timeouts (10 s for the share sheet's 4 s).
pub(crate) fn dial_window(connect_timeout: Duration) -> Duration {
    connect_timeout.saturating_mul(5) / 2
}

/// The pause before redial round `round + 1`: 250 ms, 500 ms, then 1 s.
pub(crate) fn redial_pause(round: usize) -> Duration {
    Duration::from_millis(match round {
        0 => 250,
        1 => 500,
        _ => 1000,
    })
}

async fn run_sender<S: FrameSender, R: FrameReceiver>(
    mut tx: S,
    mut rx: R,
    items: &[SendItem],
    offer: &[OfferItem],
    progress: Option<&dyn SendProgress>,
) -> Result<SendOutcome> {
    send_msg(
        &mut tx,
        &Msg::Offer {
            items: offer.to_vec(),
        },
    )
    .await?;
    let start = match recv_msg(&mut rx).await? {
        Some(Msg::Answer {
            ok: true, start, ..
        }) if start.len() == offer.len() => start,
        Some(Msg::Answer {
            ok: false,
            refusal,
            needed,
            ..
        }) => {
            return Ok(SendOutcome::Refused(refusal_from(
                refusal.as_deref(),
                needed,
            )))
        }
        Some(_) => return Err(CoreError::Protocol("unexpected answer".into())),
        None => return Err(CoreError::Closed),
    };
    let total: u64 = offer
        .iter()
        .zip(&start)
        .filter(|(o, s)| o.hash.is_some() && **s != SKIP)
        .map(|(o, s)| o.size.saturating_sub(*s))
        .sum();
    let mut done = 0u64;
    if let Some(p) = progress {
        p.progress(0, total);
    }
    let mut failed = 0u32;
    for (i, (o, s)) in offer.iter().zip(&start).enumerate() {
        if o.hash.is_none() || *s == SKIP {
            continue;
        }
        if *s > o.size {
            return Err(CoreError::Protocol("bad start offset".into()));
        }
        let path = items[i]
            .path
            .clone()
            .ok_or_else(|| CoreError::Invalid("a file item needs a file".into()))?;
        let mut f = std::fs::File::open(&path).map_err(|_| CoreError::SourceMissing)?;
        f.seek(SeekFrom::Start(*s))
            .map_err(|e| CoreError::Io(e.to_string()))?;
        let mut offset = *s;
        let mut buf = vec![0u8; SEND_CHUNK_BYTES];
        while offset < o.size {
            let want = ((o.size - offset) as usize).min(SEND_CHUNK_BYTES);
            let n = read_full(&mut f, &mut buf[..want])?;
            if n == 0 {
                // The file got shorter since it was hashed.
                return Err(CoreError::SourceMissing);
            }
            send_msg(
                &mut tx,
                &Msg::Chunk {
                    i: i as u32,
                    offset,
                    data: buf[..n].to_vec(),
                },
            )
            .await?;
            offset += n as u64;
            done += n as u64;
            if let Some(p) = progress {
                p.progress(done, total);
            }
        }
        send_msg(&mut tx, &Msg::End { i: i as u32 }).await?;
        match recv_msg(&mut rx).await? {
            Some(Msg::Got { i: gi, ok }) if gi == i as u32 => {
                if !ok {
                    failed += 1;
                }
            }
            Some(_) => return Err(CoreError::Protocol("unexpected reply".into())),
            None => return Err(CoreError::Closed),
        }
    }
    match recv_msg(&mut rx).await? {
        Some(Msg::Done { stored }) => Ok(SendOutcome::Sent { stored, failed }),
        Some(_) => Err(CoreError::Protocol("unexpected reply".into())),
        None => Err(CoreError::Closed),
    }
}

fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(CoreError::Io(e.to_string())),
        }
    }
    Ok(n)
}

/// Sends `items` to `target` with a kit from [`Node::send_kit`], without a running node (the
/// iPhone Share Extension). `extra_endpoints`: addresses found by browsing Bonjour just now,
/// the target's own first; they are tried before the kit's last-known addresses (see
/// [`kit_candidates`]).
pub async fn send_with_kit(
    kit: &SendKit,
    target: &DeviceId,
    extra_endpoints: &[String],
    items: Vec<SendItem>,
    progress: Option<Arc<dyn SendProgress>>,
    connect_timeout: Duration,
) -> Result<SendOutcome> {
    let t = kit
        .targets
        .iter()
        .find(|t| t.device == *target)
        .ok_or_else(|| CoreError::NotFound("that device".into()))?;
    let identity = kit.identity();
    let cands = kit_candidates(&t.endpoints, extra_endpoints);
    let (outcome, _) = deliver(
        &identity,
        &kit.group_id(),
        t.dh_pub,
        cands,
        items,
        progress,
        connect_timeout,
    )
    .await?;
    Ok(outcome)
}

// ------------------------------------------------------------------ node: sender side

impl Node {
    /// My other devices (same person, current members of My devices), computers first.
    pub fn send_targets(&self) -> Result<Vec<SendTarget>> {
        let i = &self.inner;
        if i.group.config()?.is_none() || lock(&i.state).removed {
            return Ok(Vec::new());
        }
        let log = i.store.membership_log()?;
        let st = membership::derive(&log);
        let people = st.people();
        let me = people.person_of(&i.device);
        let routes = i.store.sent_routes()?;
        let online: Vec<DeviceId> = lock(&i.state).sessions.keys().copied().collect();
        let mut out: Vec<SendTarget> = st
            .members
            .iter()
            .filter(|m| !m.removed && m.device != i.device && people.person_of(&m.device) == me)
            .map(|m| SendTarget {
                device: m.device,
                name: m.name.clone(),
                kind: m.kind,
                online: online.contains(&m.device),
                last_seen_ms: routes.get(&m.device).map(|r| r.seen_ms).unwrap_or(0),
            })
            .collect();
        out.sort_by_key(SendTarget::order_key);
        Ok(out)
    }

    /// Sends `items` to `target`, one of [`Node::send_targets`]. Works while the network is
    /// allowed, also from the background on a phone (the share sheet).
    pub async fn send_items(
        &self,
        target: &DeviceId,
        items: Vec<SendItem>,
        progress: Option<Arc<dyn SendProgress>>,
    ) -> Result<SendOutcome> {
        let i = self.inner.clone();
        {
            let st = lock(&i.state);
            if st.shut {
                return Err(CoreError::Closed);
            }
            if !st.network_allowed || st.paused {
                return Err(CoreError::NetworkNotAllowed);
            }
            if st.removed {
                return Err(CoreError::NotMember);
            }
        }
        let cfg = i.group.config()?.ok_or(CoreError::NoGroup)?;
        let log = i.store.membership_log()?;
        let st = membership::derive(&log);
        let people = st.people();
        let member = st
            .member(target)
            .filter(|m| {
                !m.removed
                    && m.device != i.device
                    && people.person_of(&m.device) == people.person_of(&i.device)
            })
            .ok_or_else(|| CoreError::NotFound("that device".into()))?
            .clone();
        let route = i.store.sent_routes()?.remove(target).unwrap_or_default();
        let (known, other) = i.send_addresses(&route);
        let cands = candidates(&known, &other);
        let (outcome, ep) = deliver(
            &i.identity,
            &cfg.group_id,
            member.dh_pub,
            cands,
            items,
            progress,
            i.tuning.connect_timeout,
        )
        .await?;
        if let (SendOutcome::Sent { .. }, Some(ep)) = (outcome, ep) {
            let store = i.store.clone();
            let dev = *target;
            let inst = route.instance.clone();
            let _ = tokio::task::spawn_blocking(move || {
                store.note_sent_route(&dev, inst.as_deref(), &ep.to_string())
            })
            .await;
        }
        Ok(outcome)
    }

    /// A [`SendKit`] for a helper process (the iPhone Share Extension), or `None` without a
    /// group. It holds this device's Noise key: store it like a password (Keychain).
    pub fn send_kit(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let i = &self.inner;
        let Some(cfg) = i.group.config()? else {
            return Ok(None);
        };
        if lock(&i.state).removed {
            return Ok(None);
        }
        let log = i.store.membership_log()?;
        let st = membership::derive(&log);
        let routes = i.store.sent_routes()?;
        let targets = self
            .send_targets()?
            .into_iter()
            .filter_map(|t| {
                let m = st.member(&t.device)?;
                let r = routes.get(&t.device).cloned().unwrap_or_default();
                Some(KitTarget {
                    device: t.device,
                    name: t.name,
                    kind: t.kind,
                    dh_pub: m.dh_pub,
                    instance: r.instance,
                    endpoints: r.endpoints,
                    last_seen_ms: r.seen_ms,
                })
            })
            .collect();
        let kit = SendKit {
            v: KIT_VERSION,
            device: i.device,
            key: i.identity.export_noise_key().to_vec(),
            group_id: cfg.group_id.to_vec(),
            name: i.store.device_name(),
            targets,
        };
        kit.encode().map(Some)
    }
}

impl Inner {
    /// Addresses to try for a target: its last known ones and those of the Bonjour result with
    /// its instance name (known), then every other Bonjour result in My devices and the
    /// manual addresses (the handshake tells which device answered).
    fn send_addresses(&self, route: &lp_store::SentRoute) -> (Vec<String>, Vec<String>) {
        use lp_crypto::day_number;
        let mut known = route.endpoints.clone();
        let mut other = Vec::new();
        let today = day_number(lp_model::wall_ms());
        let peers = lock(&self.invites).peers.clone();
        for p in peers {
            if p.instance_name.as_deref() == Some(self.instance.as_str()) {
                continue;
            }
            let mine = p
                .group_tag
                .as_deref()
                .is_some_and(|t| matches!(self.group.tag_matches(t, today), Ok(true)));
            if !mine {
                continue;
            }
            let ep = format_endpoint(p.host.trim_end_matches('.'), p.port);
            if route.instance.is_some() && p.instance_name == route.instance {
                known.push(ep);
            } else {
                other.push(ep);
            }
        }
        if let Ok(s) = self.static_peers() {
            other.extend(s);
        }
        (known, other)
    }

    // ------------------------------------------------------------------ receiver side

    /// A send arrived (`Preamble::Send`).
    pub(crate) async fn inbound_send<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        rx: R,
    ) {
        if let Err(e) = self.receive(tx, rx).await {
            tracing::debug!(error = %e, "send to this device ended");
        }
    }

    async fn receive<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        tx: S,
        rx: R,
    ) -> Result<()> {
        let Some(cfg) = self.group.config()? else {
            return Ok(());
        };
        if lock(&self.state).removed {
            return Ok(());
        }
        let hs = tokio::time::timeout(
            self.tuning.handshake_timeout,
            secure_respond(tx, rx, &self.identity, &send_prologue(&cfg.group_id)),
        )
        .await
        .map_err(|_| CoreError::Timeout)?;
        let (mut tx, mut rx, key) = hs?;
        let log = self.store.membership_log()?;
        let st = membership::derive(&log);
        let people = st.people();
        let sender = st
            .members
            .iter()
            .find(|m| m.dh_pub == key)
            .filter(|m| {
                !m.removed
                    && m.device != self.device
                    && people.person_of(&m.device) == people.person_of(&self.device)
            })
            .map(|m| m.device);
        let offer = match recv_msg(&mut rx).await? {
            Some(Msg::Offer { items }) => items,
            Some(_) => return Err(CoreError::Protocol("expected an offer".into())),
            None => return Ok(()),
        };
        let refuse = |r: SendRefusal| Msg::Answer {
            ok: false,
            refusal: Some(refusal_code(r).to_string()),
            needed: match r {
                SendRefusal::NoSpace { needed } => needed,
                _ => 0,
            },
            start: Vec::new(),
        };
        let Some(from) = sender else {
            send_msg(&mut tx, &refuse(SendRefusal::NotYourDevice)).await?;
            return Ok(());
        };
        let items = validate(&offer)?;
        let store = self.store.clone();
        if !store.settings()?.history_enabled {
            send_msg(&mut tx, &refuse(SendRefusal::HistoryOff)).await?;
            return Ok(());
        }
        // How much of each file is here, and the space the rest needs (plus 10 %, like sync).
        let mut start = Vec::with_capacity(items.len());
        let mut needed = 0u64;
        // The same file twice in one send: sent once, the later items added after it arrived.
        let mut later = vec![false; items.len()];
        let mut seen: Vec<AssetHash> = Vec::new();
        for (n, it) in items.iter().enumerate() {
            if let Some(h) = it.hash {
                if seen.contains(&h) {
                    later[n] = true;
                    start.push(SKIP);
                    continue;
                }
                seen.push(h);
            }
            let s = match it.hash {
                None => SKIP,
                Some(h) => match store.presence(&h)? {
                    AssetPresence::Full { .. } => SKIP,
                    AssetPresence::Partial { have } if have <= it.size => have,
                    AssetPresence::Partial { .. } => {
                        store.discard_partial(&h)?;
                        0
                    }
                    AssetPresence::Missing => 0,
                },
            };
            if s != SKIP {
                let rest = it.size - s;
                needed = needed.saturating_add(rest + rest / 10);
            }
            start.push(s);
        }
        if needed > 0 && store.free_space()? < needed {
            send_msg(&mut tx, &refuse(SendRefusal::NoSpace { needed })).await?;
            return Ok(());
        }
        // A sync download of the same file must not write the same partial file meanwhile.
        let mut claims = Vec::new();
        let mut claimed: Vec<AssetHash> = Vec::new();
        for (it, s) in items.iter().zip(&start) {
            if let (Some(h), true) = (it.hash, *s != SKIP) {
                if claimed.contains(&h) {
                    continue;
                }
                match self.claims.try_claim(h) {
                    Some(c) => {
                        claims.push(c);
                        claimed.push(h);
                    }
                    None => {
                        send_msg(&mut tx, &refuse(SendRefusal::Busy)).await?;
                        return Ok(());
                    }
                }
            }
        }
        // Text and files already here go into History at once.
        let mut stored: Vec<Option<RecordId>> = vec![None; items.len()];
        for (n, (it, s)) in items.iter().zip(&start).enumerate() {
            if *s == SKIP && !later[n] {
                stored[n] = add_item(&store, &from, it)?;
            }
        }
        send_msg(
            &mut tx,
            &Msg::Answer {
                ok: true,
                refusal: None,
                needed: 0,
                start: start.clone(),
            },
        )
        .await?;
        // Then the files, in order.
        let mut pending: Vec<usize> = (0..items.len()).filter(|n| start[*n] != SKIP).collect();
        let mut held: Vec<u64> = start.clone();
        let mut broken = vec![false; items.len()];
        while !pending.is_empty() {
            let m = match recv_msg(&mut rx).await? {
                Some(m) => m,
                None => return self.finish_receive(from, &stored),
            };
            match m {
                Msg::Chunk { i, offset, data } => {
                    let n = i as usize;
                    if pending.first() != Some(&n) {
                        return Err(CoreError::Protocol("chunk for the wrong item".into()));
                    }
                    if broken[n] {
                        continue;
                    }
                    let it = &items[n];
                    let h = it.hash.expect("file item");
                    if offset != held[n] || offset + data.len() as u64 > it.size {
                        return Err(CoreError::Protocol("chunk at the wrong offset".into()));
                    }
                    let st2 = store.clone();
                    let len = data.len() as u64;
                    let w = tokio::task::spawn_blocking(move || st2.write_chunk(&h, offset, &data))
                        .await
                        .map_err(|_| CoreError::Io("write stopped".into()))?;
                    match w {
                        Ok(()) => held[n] += len,
                        Err(e) => {
                            tracing::debug!(error = %e, "cannot write a sent file");
                            broken[n] = true;
                            let _ = store.discard_partial(&h);
                        }
                    }
                }
                Msg::End { i } => {
                    let n = i as usize;
                    if pending.first() != Some(&n) {
                        return Err(CoreError::Protocol("end of the wrong item".into()));
                    }
                    pending.remove(0);
                    let it = items[n].clone();
                    let h = it.hash.expect("file item");
                    let mut ok = false;
                    if !broken[n] && held[n] == it.size {
                        let st2 = store.clone();
                        let size = it.size;
                        let verified = tokio::task::spawn_blocking(move || st2.finish(&h, size))
                            .await
                            .map_err(|_| CoreError::Io("check stopped".into()))?;
                        if let Ok(true) = verified {
                            stored[n] = add_item(&store, &from, &it)?;
                            ok = stored[n].is_some();
                        }
                    } else if !broken[n] {
                        let _ = store.discard_partial(&h);
                    }
                    send_msg(&mut tx, &Msg::Got { i, ok }).await?;
                }
                _ => return Err(CoreError::Protocol("unexpected message".into())),
            }
        }
        drop(claims);
        for (n, it) in items.iter().enumerate() {
            if let (true, Some(h)) = (later[n], it.hash) {
                if matches!(store.presence(&h)?, AssetPresence::Full { .. }) {
                    stored[n] = add_item(&store, &from, it)?;
                }
            }
        }
        let n = stored.iter().filter(|s| s.is_some()).count() as u32;
        send_msg(&mut tx, &Msg::Done { stored: n }).await?;
        self.finish_receive(from, &stored)
    }

    fn finish_receive(&self, from: DeviceId, stored: &[Option<RecordId>]) -> Result<()> {
        let clips: Vec<RecordId> = stored.iter().flatten().copied().collect();
        if !clips.is_empty() {
            self.hub.emit(CoreEvent::SentItemsArrived { from, clips });
        }
        Ok(())
    }
}

/// An offered item as the receiver keeps it.
#[derive(Clone, Debug)]
struct Incoming {
    kind: FavoriteKind,
    name: String,
    mime: Option<String>,
    text: Option<String>,
    size: u64,
    hash: Option<AssetHash>,
    thumb: Option<Vec<u8>>,
}

fn validate(offer: &[OfferItem]) -> Result<Vec<Incoming>> {
    if offer.is_empty() || offer.len() > MAX_SEND_ITEMS {
        return Err(CoreError::Protocol("bad number of items".into()));
    }
    let mut out = Vec::with_capacity(offer.len());
    for o in offer {
        let kind = FavoriteKind::parse(&o.kind).unwrap_or(FavoriteKind::File);
        let thumb = o
            .thumb
            .clone()
            .filter(|t| !t.is_empty() && t.len() <= CLIP_THUMB_MAX_BYTES);
        if kind.is_textual() {
            let text = o
                .text
                .clone()
                .filter(|t| !t.is_empty() && t.len() <= CLIP_MAX_TEXT_BYTES)
                .ok_or_else(|| CoreError::Protocol("bad text item".into()))?;
            out.push(Incoming {
                kind,
                name: String::new(),
                mime: None,
                size: text.len() as u64,
                text: Some(text),
                hash: None,
                thumb: None,
            });
        } else {
            let hash = o
                .hash
                .ok_or_else(|| CoreError::Protocol("file item without a hash".into()))?;
            out.push(Incoming {
                kind,
                name: o.name.as_deref().and_then(clean_name).unwrap_or_default(),
                mime: o.mime.clone().filter(|m| !m.is_empty() && m.len() <= 255),
                text: None,
                size: o.size,
                hash: Some(hash),
                thumb,
            });
        }
    }
    Ok(out)
}

fn add_item(store: &lp_store::Store, from: &DeviceId, it: &Incoming) -> Result<Option<RecordId>> {
    match (&it.text, it.hash) {
        (Some(t), _) => store.add_sent_text(from, it.kind, t),
        (None, Some(h)) => store.add_sent_file(
            from,
            it.kind,
            &it.name,
            it.mime.as_deref(),
            it.size,
            &h,
            it.thumb.as_deref(),
        ),
        _ => Ok(None),
    }
}

/// `<name>.local:port` for a Bonjour host name; `None` for an address.
pub(crate) fn local_name_endpoint(host: &str, port: u16) -> Option<String> {
    let host = host.trim_end_matches('.');
    host.to_ascii_lowercase()
        .ends_with(".local")
        .then(|| format_endpoint(host, port))
}

/// `host:port`, with brackets for an IPv6 literal.
pub(crate) fn format_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: a Bonjour host with and without its final dot and in capitals; an IPv4 address, an
    // IPv6 address, a name that isn't a .local one, nothing.
    // Expected: name:port for the .local names, None for the rest.
    #[test]
    fn local_names_are_endpoints_and_addresses_are_not() {
        let e = |h: &str| local_name_endpoint(h, 49154);
        assert_eq!(e("Mac-191.local.").as_deref(), Some("Mac-191.local:49154"));
        assert_eq!(e("Mac-191.local").as_deref(), Some("Mac-191.local:49154"));
        assert_eq!(e("MAC.LOCAL").as_deref(), Some("MAC.LOCAL:49154"));
        for h in ["192.168.3.224", "fe80::1", "mac.example.com", ""] {
            assert_eq!(e(h), None, "{h}");
        }
    }

    // Case: every message kind encoded and decoded.
    // Expected: the same value comes back; an Answer without the optional fields decodes with
    // their defaults.
    #[test]
    fn messages_round_trip() {
        let h = AssetHash([7; 32]);
        let msgs = vec![
            Msg::Offer {
                items: vec![
                    OfferItem {
                        kind: "image".into(),
                        name: Some("IMG_0001.HEIC".into()),
                        mime: Some("image/heic".into()),
                        text: None,
                        size: 12,
                        hash: Some(h),
                        thumb: Some(vec![1, 2, 3]),
                    },
                    OfferItem {
                        kind: "text".into(),
                        name: None,
                        mime: None,
                        text: Some("你好".into()),
                        size: 6,
                        hash: None,
                        thumb: None,
                    },
                ],
            },
            Msg::Answer {
                ok: true,
                refusal: None,
                needed: 0,
                start: vec![0, SKIP],
            },
            Msg::Answer {
                ok: false,
                refusal: Some("no_space".into()),
                needed: 99,
                start: vec![],
            },
            Msg::Chunk {
                i: 0,
                offset: 5,
                data: vec![9; 10],
            },
            Msg::End { i: 0 },
            Msg::Got { i: 0, ok: true },
            Msg::Done { stored: 2 },
        ];
        for m in msgs {
            let b = to_cbor(&m).unwrap();
            assert_eq!(from_cbor::<Msg>(&b).unwrap(), m);
        }
        #[derive(Serialize)]
        struct Bare {
            t: &'static str,
            ok: bool,
        }
        let b = to_cbor(&Bare {
            t: "answer",
            ok: true,
        })
        .unwrap();
        assert_eq!(
            from_cbor::<Msg>(&b).unwrap(),
            Msg::Answer {
                ok: true,
                refusal: None,
                needed: 0,
                start: vec![]
            }
        );
    }

    // Case: each refusal turned into its code and back; an unknown code; no code.
    // Expected: the same refusal (NoSpace keeps `needed`); unknown and missing codes read as
    // NeedsUpdate (the receiver is newer than this build).
    #[test]
    fn refusal_codes_round_trip() {
        for r in [
            SendRefusal::HistoryOff,
            SendRefusal::NoSpace { needed: 42 },
            SendRefusal::NotYourDevice,
            SendRefusal::Busy,
            SendRefusal::NeedsUpdate,
        ] {
            let needed = match r {
                SendRefusal::NoSpace { needed } => needed,
                _ => 0,
            };
            assert_eq!(refusal_from(Some(refusal_code(r)), needed), r);
        }
        assert_eq!(refusal_from(Some("later"), 0), SendRefusal::NeedsUpdate);
        assert_eq!(refusal_from(None, 0), SendRefusal::NeedsUpdate);
    }

    // Case: names with separators, control characters, only spaces, and 300 characters.
    // Expected: separators become "-", control characters spaces, trimmed; blank → None;
    // cut to 255 characters.
    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("a/b\\c.png").as_deref(), Some("a-b-c.png"));
        assert_eq!(clean_name(" x\ny ").as_deref(), Some("x y"));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"长".repeat(300)).unwrap().chars().count(), 255);
    }

    // Case: known and other addresses with a repeat, a bad entry and an IPv6 literal.
    // Expected: known ones first and marked known, the repeat and the bad entry dropped.
    #[test]
    fn candidates_keep_known_first_without_repeats() {
        let c = candidates(
            &["10.0.0.2:7000".into(), "nonsense".into()],
            &["10.0.0.2:7000".into(), "[fe80::1]:7001".into()],
        );
        assert_eq!(c.len(), 2);
        assert!(c[0].known);
        assert_eq!(c[0].endpoint.to_string(), "10.0.0.2:7000");
        assert!(!c[1].known);
        assert_eq!(format_endpoint("fe80::1", 7001), "[fe80::1]:7001");
        assert_eq!(format_endpoint("Mac.local", 7001), "Mac.local:7001");
    }

    // Case: the Share Extension's kit remembers two old addresses of the Mac; a browse just now
    // found the Mac's current address (also in the kit) and another device's.
    // Expected: the browse's addresses first in their order, then the kit's other one; the
    // address in both lists is `known`, the other device's isn't, the kit-only one is.
    #[test]
    fn kit_candidates_try_the_fresh_browse_first() {
        let c = kit_candidates(
            &["Mac.local:59176".into(), "192.168.3.224:59228".into()],
            &["192.168.3.224:59228".into(), "192.168.3.9:6000".into()],
        );
        let eps: Vec<String> = c.iter().map(|c| c.endpoint.to_string()).collect();
        assert_eq!(
            eps,
            ["192.168.3.224:59228", "192.168.3.9:6000", "Mac.local:59176"]
        );
        assert_eq!(
            c.iter().map(|c| c.known).collect::<Vec<_>>(),
            [true, false, true]
        );
        // No browse result: the kit's own addresses, as before.
        let only_kit = kit_candidates(&["Mac.local:59176".into()], &[]);
        assert_eq!(only_kit.len(), 1);
        assert!(only_kit[0].known);
    }

    async fn node(dir: &std::path::Path, name: &str) -> Node {
        let mut cfg = crate::NodeConfig::new(
            dir,
            name,
            Arc::new(lp_crypto::MemorySecretStore::new()),
            Arc::new(lp_model::NullSink),
        );
        cfg.listen_addr = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        cfg.tuning.kdf = lp_crypto::KdfParams::INSECURE_TEST;
        cfg.tuning.maintenance_interval = None;
        let n = Node::start(cfg).await.unwrap();
        n.wait_listening(Duration::from_secs(5)).await.unwrap();
        n
    }

    // Case: a sender announces a file's hash, then sends other bytes of the same length (the
    // file changed after it was hashed, or the bytes were damaged on the way).
    // Expected: the receiver answers Got { ok: false }; the outcome is Sent { stored: 0,
    // failed: 1 }; nothing is in the receiver's History and no partial file is left.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn damaged_bytes_are_not_kept() {
        let d = tempfile::tempdir().unwrap();
        let mac = node(&d.path().join("mac"), "Mac").await;
        mac.create_group("correct horse battery").await.unwrap();
        let phone = node(&d.path().join("phone"), "Phone").await;
        let code = mac.new_device_code().unwrap();
        let addr = format!("127.0.0.1:{}", mac.listen_port().unwrap());
        phone
            .join_as(
                &addr,
                "correct horse battery",
                crate::JoinChoice::MyDevice { code },
            )
            .await
            .unwrap();
        let kit = SendKit::decode(&phone.send_kit().unwrap().unwrap()).unwrap();
        let target = kit.targets[0].clone();
        let real = vec![1u8; 4000];
        let path = d.path().join("f.bin");
        std::fs::write(&path, vec![2u8; 4000]).unwrap();
        let item = SendItem {
            kind: FavoriteKind::File,
            name: Some("f.bin".into()),
            mime: None,
            text: None,
            path: Some(path.clone()),
            thumb: None,
        };
        let offer = vec![OfferItem {
            kind: "file".into(),
            name: Some("f.bin".into()),
            mime: None,
            text: None,
            size: 4000,
            hash: Some(AssetHash(Sha256::digest(&real).into())),
            thumb: None,
        }];
        let ep: Endpoint = addr.parse().unwrap();
        let conn = dial_endpoint(&ep, Duration::from_secs(5), &SocketOptions::default())
            .await
            .unwrap();
        let (mut tx, rx, _) = conn.into_parts();
        tx.send(Preamble::Send.encode()).await.unwrap();
        let (stx, srx, key) =
            secure_initiate(tx, rx, &kit.identity(), &send_prologue(&kit.group_id()))
                .await
                .unwrap();
        assert_eq!(key, target.dh_pub);
        let out = run_sender(stx, srx, &[item], &offer, None).await.unwrap();
        assert_eq!(
            out,
            SendOutcome::Sent {
                stored: 0,
                failed: 1
            }
        );
        assert!(mac.store().history().list("", 0, 10).unwrap().is_empty());
        assert_eq!(
            mac.store().presence(&offer[0].hash.unwrap()).unwrap(),
            AssetPresence::Missing
        );
    }

    // Case: an older FaveShare that closes a connection kind it doesn't know, at an address
    // the target was known to answer on, and at an address nobody vouched for.
    // Expected: Refused(NeedsUpdate) for the known address; an error for the other one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_older_receiver_needs_an_update() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                use tokio::io::AsyncReadExt;
                let mut b = [0u8; 20];
                let _ = s.read_exact(&mut b).await;
                drop(s);
            }
        });
        let id = DeviceIdentity::generate(DeviceId::random());
        let text = || {
            vec![SendItem {
                kind: FavoriteKind::Text,
                name: None,
                mime: None,
                text: Some("hi".into()),
                path: None,
                thumb: None,
            }]
        };
        let known = candidates(&[addr.to_string()], &[]);
        let (out, ep) = deliver(
            &id,
            &[0; 16],
            Key32([9; 32]),
            known,
            text(),
            None,
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        assert_eq!(out, SendOutcome::Refused(SendRefusal::NeedsUpdate));
        assert_eq!(ep, None);
        let unknown = candidates(&[], &[addr.to_string()]);
        let r = deliver(
            &id,
            &[0; 16],
            Key32([9; 32]),
            unknown,
            text(),
            None,
            Duration::from_secs(3),
        )
        .await;
        assert!(r.is_err());
    }

    // Case: offers with 0 and 101 items, text over 256 KiB, empty text, a file without a
    // hash, an unknown kind.
    // Expected: the first five are protocol errors; the unknown kind is kept as a file.
    #[test]
    fn offers_are_validated() {
        let file = |hash: Option<AssetHash>, kind: &str| OfferItem {
            kind: kind.into(),
            name: Some("a.bin".into()),
            mime: None,
            text: None,
            size: 3,
            hash,
            thumb: None,
        };
        let text = |t: &str| OfferItem {
            kind: "text".into(),
            name: None,
            mime: None,
            text: Some(t.into()),
            size: t.len() as u64,
            hash: None,
            thumb: None,
        };
        assert!(validate(&[]).is_err());
        let many: Vec<_> = (0..101).map(|_| text("x")).collect();
        assert!(validate(&many).is_err());
        assert!(validate(&[text(&"a".repeat(CLIP_MAX_TEXT_BYTES + 1))]).is_err());
        assert!(validate(&[text("")]).is_err());
        assert!(validate(&[file(None, "file")]).is_err());
        let v = validate(&[file(Some(AssetHash([1; 32])), "hologram")]).unwrap();
        assert_eq!(v[0].kind, FavoriteKind::File);
        assert_eq!(v[0].name, "a.bin");
    }
}
