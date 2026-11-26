//! Protocol tests: join, attempt limits, MITM, Noise sessions, membership after removal.

use crate::channel::{secure_initiate, secure_respond, session_prologue, MAX_FRAGMENT};
use crate::group::{GroupConfig, GroupManager};
use crate::identity::DeviceIdentity;
use crate::join::{self, admit, join, AdmitContext, AdmitterMsg, JoinerMsg, Transcript};
use crate::kdf::{derive_verifier, KdfParams};
use crate::membership::{self, authenticate_member, sign_entry};
use crate::ratelimit::{ManualClock, RateLimitConfig, RateLimiter};
use crate::secret_store::{MemorySecretStore, SecretStore};
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::{
    CoreError, DeviceId, DeviceKind, FrameReceiver, FrameSender, Hlc, MemberEntry, MemberOp,
    Result, MAX_FRAME_BYTES,
};
use rand::rngs::OsRng;
use spake2::{Ed25519Group, Password, Spake2};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

const PW: &str = "correct horse battery";
const WRONG: &str = "incorrect horse battery";

// ------------------------------------------------------------------ test channels

struct TSender(
    mpsc::UnboundedSender<Vec<u8>>,
    Option<Arc<Mutex<Vec<Vec<u8>>>>>,
);
struct TReceiver(mpsc::UnboundedReceiver<Vec<u8>>);

impl FrameSender for TSender {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        if let Some(tap) = &self.1 {
            tap.lock().unwrap().push(frame.clone());
        }
        self.0.send(frame).map_err(|_| CoreError::Closed)
    }
}

impl FrameReceiver for TReceiver {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.recv().await)
    }
}

/// Two connected endpoints; every frame sent by either side is also recorded in `tap`.
fn tapped_pair(
    tap: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
) -> ((TSender, TReceiver), (TSender, TReceiver)) {
    let (atx, brx) = mpsc::unbounded_channel();
    let (btx, arx) = mpsc::unbounded_channel();
    (
        (TSender(atx, tap.clone()), TReceiver(arx)),
        (TSender(btx, tap), TReceiver(brx)),
    )
}

fn pair() -> ((TSender, TReceiver), (TSender, TReceiver)) {
    tapped_pair(None)
}

// ------------------------------------------------------------------ fixtures

struct Founder {
    mgr: GroupManager,
    config: GroupConfig,
    log: Vec<MemberEntry>,
}

fn new_manager(n: u8) -> GroupManager {
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let id = Arc::new(DeviceIdentity::load_or_create(store.as_ref(), DeviceId([n; 16])).unwrap());
    GroupManager::new(store, id)
}

fn founder() -> Founder {
    let mgr = new_manager(1);
    let (config, entry) = mgr
        .create_group_with_params(
            PW,
            "Studio Mac",
            DeviceKind::Mac,
            Hlc::new(1_000, 0),
            KdfParams::INSECURE_TEST,
        )
        .unwrap();
    Founder {
        mgr,
        config,
        log: vec![entry],
    }
}

fn limiter() -> (Arc<ManualClock>, RateLimiter) {
    let clock = Arc::new(ManualClock::new());
    (
        clock.clone(),
        RateLimiter::new(RateLimitConfig::default(), clock),
    )
}

fn addr() -> IpAddr {
    IpAddr::from([192, 168, 1, 20])
}

/// Run one join attempt. Returns (joiner result, admitter result, persisted entries).
async fn attempt(
    f: &Founder,
    joiner: &DeviceIdentity,
    password: &str,
    rl: &RateLimiter,
    tap: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
) -> (
    Result<join::JoinOutcome>,
    Result<join::AdmitOutcome>,
    Vec<MemberEntry>,
) {
    attempt_as(f, joiner, password, rl, tap, join::JoinAs::NewPerson, None).await
}

/// [`attempt`] with a join choice and the admitter's device-code check.
async fn attempt_as(
    f: &Founder,
    joiner: &DeviceIdentity,
    password: &str,
    rl: &RateLimiter,
    tap: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
    join_as: join::JoinAs,
    device_code: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
) -> (
    Result<join::JoinOutcome>,
    Result<join::AdmitOutcome>,
    Vec<MemberEntry>,
) {
    let ((mut jtx, mut jrx), (mut atx, mut arx)) = tapped_pair(tap);
    let persisted = Mutex::new(Vec::new());
    let persist = |e: &MemberEntry| -> Result<()> {
        persisted.lock().unwrap().push(e.clone());
        Ok(())
    };
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: Some(&persist),
        device_code,
        invite: None,
        on_invite: None,
    };
    let (j, a) = tokio::join!(
        async {
            let r = join(
                &mut jtx,
                &mut jrx,
                join::JoinSecret::Password(password),
                joiner,
                "Wen's iPhone",
                DeviceKind::Iphone,
                join_as,
            )
            .await;
            drop(jtx);
            r
        },
        async {
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop(atx);
            r
        }
    );
    let p = persisted.lock().unwrap().clone();
    (j, a, p)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ------------------------------------------------------------------ join

#[tokio::test]
async fn join_as_new_person_or_my_device() {
    let f = founder();
    let founder_dev = f.mgr.identity().device();

    // New person: its own person.
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let (j, a, _) = attempt(&f, &phone, PW, &rl, None).await;
    let out = j.unwrap();
    assert_eq!(a.unwrap().member.person, phone.device());
    let st = membership::derive(&out.log);
    assert_eq!(st.person_of(&phone.device()), Some(phone.device()));

    // My device with the code the admitter issued: the admitter's person; the code is used up.
    let issued = Mutex::new(Some("K7Q2-M9XD".to_string()));
    let check = |c: &str| -> bool {
        let mut g = issued.lock().unwrap();
        if g.as_deref() == Some(c) {
            *g = None;
            true
        } else {
            false
        }
    };
    let (_, rl) = limiter();
    let mine = DeviceIdentity::generate(DeviceId([3; 16]));
    let (j, a, _) = attempt_as(
        &f,
        &mine,
        PW,
        &rl,
        None,
        join::JoinAs::MyDevice {
            code: " K7Q2-M9XD ".into(),
        },
        Some(&check),
    )
    .await;
    j.unwrap();
    assert_eq!(a.unwrap().member.person, founder_dev);

    // The same code again (used up), or no code checker at all: refused, nobody is added.
    let (_, rl) = limiter();
    let other = DeviceIdentity::generate(DeviceId([4; 16]));
    let (j, a, p) = attempt_as(
        &f,
        &other,
        PW,
        &rl,
        None,
        join::JoinAs::MyDevice {
            code: "K7Q2-M9XD".into(),
        },
        Some(&check),
    )
    .await;
    assert_eq!(j.unwrap_err(), CoreError::WrongDeviceCode);
    assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode);
    assert!(p.is_empty());
    let (_, rl) = limiter();
    let (j, _, _) = attempt_as(
        &f,
        &other,
        PW,
        &rl,
        None,
        join::JoinAs::MyDevice { code: "x".into() },
        None,
    )
    .await;
    assert_eq!(j.unwrap_err(), CoreError::WrongDeviceCode);
}

#[tokio::test]
async fn successful_join() {
    let f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let (j, a, persisted) = attempt(&f, &phone, PW, &rl, None).await;
    let out = j.unwrap();
    let adm = a.unwrap();
    assert_eq!(out.config, f.config);
    assert_eq!(out.admitter_name, "Studio Mac");
    assert_eq!(persisted, vec![adm.new_entry.clone()]);
    assert_eq!(adm.member.device, phone.device());
    assert_eq!(adm.member.name, "Wen's iPhone");
    assert_eq!(adm.member.kind, DeviceKind::Iphone);
    // Both sides now agree on membership.
    let admitter_log = [f.log.clone(), vec![adm.new_entry.clone()]].concat();
    assert_eq!(
        membership::members(&admitter_log),
        membership::members(&out.log)
    );
    assert_eq!(
        authenticate_member(&out.log, &phone.dh_pub()),
        Ok(phone.device())
    );

    // The joiner stores the configuration; discovery tags now match.
    let jm = GroupManager::new(
        Arc::new(MemorySecretStore::new()),
        Arc::new(DeviceIdentity::generate(DeviceId([2; 16]))),
    );
    jm.store_joined(&out.config, PW).unwrap();
    assert_eq!(
        jm.discovery_tag(20_000).unwrap(),
        f.mgr.discovery_tag(20_000).unwrap()
    );

    // A retried join (welcome lost) returns the same entry instead of a second one.
    let f2 = Founder {
        mgr: f.mgr,
        config: f.config.clone(),
        log: admitter_log.clone(),
    };
    let (j2, a2, _) = attempt(&f2, &phone, PW, &rl, None).await;
    assert_eq!(a2.unwrap().new_entry, adm.new_entry);
    assert_eq!(j2.unwrap().log.len(), admitter_log.len());
}

// TC31 / TC32: a wrong password fails on both sides and nobody is admitted.
#[tokio::test]
async fn wrong_password_fails_both_sides() {
    let f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let (j, a, persisted) = attempt(&f, &phone, WRONG, &rl, None).await;
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(a.unwrap_err(), CoreError::WrongPassword);
    assert!(persisted.is_empty());
}

// TC31: 5 failures lock the address out for 5 minutes; the joiner is told when to retry.
#[tokio::test]
async fn rate_limit_after_five_failures_and_expiry() {
    let f = founder();
    let (clock, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    for _ in 0..5 {
        let (j, _, _) = attempt(&f, &phone, WRONG, &rl, None).await;
        assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    }
    // Even the right password is refused during the lockout.
    let (j, a, p) = attempt(&f, &phone, PW, &rl, None).await;
    assert_eq!(
        j.unwrap_err(),
        CoreError::TooManyAttempts {
            retry_after_secs: 300
        }
    );
    assert_eq!(
        a.unwrap_err(),
        CoreError::TooManyAttempts {
            retry_after_secs: 300
        }
    );
    assert!(p.is_empty());
    clock.advance(Duration::from_secs(120));
    let (j, _, _) = attempt(&f, &phone, PW, &rl, None).await;
    assert_eq!(
        j.unwrap_err(),
        CoreError::TooManyAttempts {
            retry_after_secs: 180
        }
    );
    clock.advance(Duration::from_secs(180));
    let (j, a, _) = attempt(&f, &phone, PW, &rl, None).await;
    j.unwrap();
    a.unwrap();
}

// TC32: nothing in the recorded join traffic reveals the password, the verifier or the
// group secret.
#[tokio::test]
async fn transcript_does_not_contain_secrets() {
    let f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    for pw in [PW, WRONG] {
        let tap = Arc::new(Mutex::new(Vec::new()));
        let _ = attempt(&f, &phone, pw, &rl, Some(tap.clone())).await;
        let frames = tap.lock().unwrap().clone();
        assert!(frames.len() >= 4);
        let all: Vec<u8> = frames.concat();
        assert!(!contains(&all, PW.as_bytes()));
        assert!(!contains(&all, WRONG.as_bytes()));
        assert!(!contains(&all, &f.config.password_verifier));
        assert!(!contains(&all, &f.config.password_verifier[..8]));
        assert!(!contains(&all, &f.config.group_secret[..8]));
        let wrong_verifier = derive_verifier(WRONG, &f.config.salt, f.config.kdf).unwrap();
        assert!(!contains(&all, &wrong_verifier[..8]));
    }
}

/// A man in the middle relays the plain messages but substitutes its own SPAKE2 messages
/// (with its best password guess) towards both sides. Key confirmation fails on both.
#[tokio::test]
async fn mitm_with_own_spake_fails_confirmation() {
    let f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let ((mut jtx, mut jrx), (mut m_jtx, mut m_jrx)) = pair(); // joiner <-> mitm
    let ((mut m_atx, mut m_arx), (mut atx, mut arx)) = pair(); // mitm <-> admitter
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: None,
        device_code: None,
        invite: None,
        on_invite: None,
    };

    let mitm = async {
        let mut th_j = Transcript::new(); // transcript as the joiner sees it
        let mut th_a = Transcript::new(); // as the admitter sees it
        let hello = m_jrx.recv().await.unwrap().unwrap();
        th_j.add(&hello);
        th_a.add(&hello);
        m_atx.send(hello).await.unwrap();
        let challenge = m_arx.recv().await.unwrap().unwrap();
        th_j.add(&challenge);
        th_a.add(&challenge);
        let AdmitterMsg::Challenge {
            group_id,
            epoch,
            salt,
            kdf,
            ..
        } = from_cbor(&challenge).unwrap()
        else {
            panic!()
        };
        m_jtx.send(challenge).await.unwrap();

        let guess = derive_verifier("my best guess here", &salt, kdf).unwrap();
        let (id_j, id_a) = join::spake_ids(&group_id, epoch);
        let JoinerMsg::Pake { msg: pake_j } =
            from_cbor(&m_jrx.recv().await.unwrap().unwrap()).unwrap()
        else {
            panic!()
        };
        // Towards the joiner we play the admitter; towards the admitter we play the joiner.
        let (as_b, msg_b) = Spake2::<Ed25519Group>::start_b_with_rng(
            &Password::new(guess.as_slice()),
            &id_j,
            &id_a,
            OsRng,
        );
        let (as_a, msg_a) = Spake2::<Ed25519Group>::start_a_with_rng(
            &Password::new(guess.as_slice()),
            &id_j,
            &id_a,
            OsRng,
        );
        m_atx
            .send(to_cbor(&JoinerMsg::Pake { msg: msg_a.clone() }).unwrap())
            .await
            .unwrap();
        th_a.add(&msg_a);

        let AdmitterMsg::Pake { msg: pake_adm, .. } =
            from_cbor(&m_arx.recv().await.unwrap().unwrap()).unwrap()
        else {
            panic!()
        };
        th_a.add(&pake_adm);
        let k_a = as_a.finish(&pake_adm).unwrap();
        let keys_a = join::derive_keys(&k_a, &th_a.hash()).unwrap();

        th_j.add(&pake_j);
        th_j.add(&msg_b);
        let k_b = as_b.finish(&pake_j).unwrap();
        let th_jh = th_j.hash();
        let keys_b = join::derive_keys(&k_b, &th_jh).unwrap();
        let mac = join::confirm_mac(&keys_b.confirm_admitter, &th_jh);
        m_jtx
            .send(to_cbor(&AdmitterMsg::Pake { msg: msg_b, mac }).unwrap())
            .await
            .unwrap();

        // Best effort towards the admitter: a confirmation from the MITM's own key.
        let th_ah = th_a.hash();
        let mac = join::confirm_mac(&keys_a.confirm_joiner, &th_ah);
        m_atx
            .send(
                to_cbor(&JoinerMsg::Confirm {
                    mac,
                    sealed: vec![0; 64],
                })
                .unwrap(),
            )
            .await
            .unwrap();
        // Joiner's reaction.
        let from_joiner: JoinerMsg = from_cbor(&m_jrx.recv().await.unwrap().unwrap()).unwrap();
        assert!(matches!(from_joiner, JoinerMsg::Abort));
    };

    let (j, a, ()) = tokio::join!(
        join(
            &mut jtx,
            &mut jrx,
            join::JoinSecret::Password(PW),
            &phone,
            "Phone",
            DeviceKind::Iphone,
            join::JoinAs::NewPerson,
        ),
        admit(&mut atx, &mut arx, &ctx),
        mitm
    );
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(a.unwrap_err(), CoreError::WrongPassword);
}

// TC33: after removal and a password change, the removed device (knowing only the old
// password) cannot join again; a device with the new password can.
#[tokio::test]
async fn removed_device_cannot_rejoin_after_password_change() {
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let (j, a, _) = attempt(&f, &phone, PW, &rl, None).await;
    let joined = j.unwrap();
    f.log.push(a.unwrap().new_entry);

    // Remove the phone, then change the password.
    f.log.push(sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: phone.device(),
        },
        Hlc::new(3_000, 0),
    ));
    let (cfg2, pw_entry) = f
        .mgr
        .change_password("a brand new password", Hlc::new(3_001, 0))
        .unwrap();
    f.log.push(pw_entry);
    f.config = cfg2;
    assert!(!membership::is_member(&f.log, &phone.device()));
    assert_eq!(membership::derive(&f.log).epoch, 2);

    // The removed phone tries the old password (and even its old copy of the config's
    // verifier would not help: the salt changed).
    let (j, a, p) = attempt(&f, &phone, PW, &rl, None).await;
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(a.unwrap_err(), CoreError::WrongPassword);
    assert!(p.is_empty());
    assert_ne!(joined.config.group_secret, f.config.group_secret);
    // Its old discovery tag no longer matches.
    assert!(!f
        .config
        .tag_matches(&joined.config.discovery_tag(20_000), 20_000));

    let laptop = DeviceIdentity::generate(DeviceId([3; 16]));
    let (j, a, _) = attempt(&f, &laptop, "a brand new password", &rl, None).await;
    assert_eq!(j.unwrap().config.epoch, 2);
    a.unwrap();
}

#[tokio::test]
async fn admitter_that_is_not_a_member_refuses() {
    let mut f = founder();
    let (_, rl) = limiter();
    // Replace the log with one where the admitter is someone else's founder entry.
    let other = DeviceIdentity::generate(DeviceId([7; 16]));
    let g = sign_entry(
        &other,
        MemberOp::Add {
            device: other.device(),
            name: "X".into(),
            kind: DeviceKind::Mac,
            sign_pub: other.sign_pub(),
            dh_pub: other.dh_pub(),
            person: None,
        },
        Hlc::new(1, 0),
    );
    f.log = vec![g];
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let (j, a, p) = attempt(&f, &phone, PW, &rl, None).await;
    assert!(j.is_err());
    assert_eq!(a.unwrap_err(), CoreError::NotMember);
    assert!(p.is_empty());
}

// ------------------------------------------------------------------ Noise sessions

async fn handshake(
    a: &DeviceIdentity,
    b: &DeviceIdentity,
    pa: &[u8],
    pb: &[u8],
) -> (
    Result<(
        crate::SecureSender<TSender>,
        crate::SecureReceiver<TReceiver>,
        lp_model::ids::Key32,
    )>,
    Result<(
        crate::SecureSender<TSender>,
        crate::SecureReceiver<TReceiver>,
        lp_model::ids::Key32,
    )>,
) {
    let ((atx, arx), (btx, brx)) = pair();
    tokio::join!(
        secure_initiate(atx, arx, a, pa),
        secure_respond(btx, brx, b, pb)
    )
}

#[tokio::test]
async fn noise_round_trip_fragmented_and_concurrent() {
    let a = DeviceIdentity::generate(DeviceId([1; 16]));
    let b = DeviceIdentity::generate(DeviceId([2; 16]));
    let p = session_prologue(&[9; 16]);
    let (ra, rb) = handshake(&a, &b, &p, &p).await;
    let (mut a_tx, mut a_rx, a_peer) = ra.unwrap();
    let (mut b_tx, mut b_rx, b_peer) = rb.unwrap();
    assert_eq!(a_peer, b.dh_pub());
    assert_eq!(b_peer, a.dh_pub());

    let big: Vec<u8> = (0..MAX_FRAME_BYTES).map(|i| (i % 251) as u8).collect();
    let frames = vec![
        big.clone(),
        Vec::new(),
        vec![7u8; MAX_FRAGMENT],
        vec![8u8; MAX_FRAGMENT + 1],
        b"hello".to_vec(),
    ];

    // Each side sends and receives at the same time from separate tasks.
    let fa = frames.clone();
    let send_a = tokio::spawn(async move {
        for f in fa {
            a_tx.send(f).await.unwrap();
        }
        a_tx
    });
    let fb = frames.clone();
    let send_b = tokio::spawn(async move {
        for f in fb {
            b_tx.send(f).await.unwrap();
        }
        b_tx
    });
    let n = frames.len();
    let recv_a = tokio::spawn(async move {
        let mut got = Vec::new();
        for _ in 0..n {
            got.push(a_rx.recv().await.unwrap().unwrap());
        }
        (got, a_rx)
    });
    let recv_b = tokio::spawn(async move {
        let mut got = Vec::new();
        for _ in 0..n {
            got.push(b_rx.recv().await.unwrap().unwrap());
        }
        (got, b_rx)
    });
    let mut a_tx = send_a.await.unwrap();
    let _b_tx = send_b.await.unwrap();
    let (got_a, _a_rx) = recv_a.await.unwrap();
    let (got_b, mut b_rx) = recv_b.await.unwrap();
    assert_eq!(got_a, frames);
    assert_eq!(got_b, frames);

    // Oversize frames are refused by the sender.
    let too_big = vec![0u8; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        a_tx.send(too_big).await,
        Err(CoreError::Invalid(_))
    ));
    // Clean close.
    drop(a_tx);
    assert_eq!(b_rx.recv().await.unwrap(), None);
}

#[tokio::test]
async fn noise_ciphertext_hides_plaintext_and_rejects_tampering() {
    let a = DeviceIdentity::generate(DeviceId([1; 16]));
    let b = DeviceIdentity::generate(DeviceId([2; 16]));
    let p = session_prologue(&[9; 16]);
    let tap = Arc::new(Mutex::new(Vec::new()));
    let ((atx, arx), (btx, mut brx_raw)) = tapped_pair(Some(tap.clone()));
    // B's raw receiver is intercepted: we feed it a tampered message ourselves.
    let (inj_tx, inj_rx) = mpsc::unbounded_channel();
    let fwd = tokio::spawn(async move {
        let mut first = true;
        let mut count = 0;
        while let Some(mut m) = brx_raw.0.recv().await {
            count += 1;
            // Messages 1 and 2 of the A->B stream are handshake msg 1 and 3; tamper with the
            // first transport message after them.
            if count == 3 && first {
                first = false;
                let last = m.len() - 1;
                m[last] ^= 1;
            }
            if inj_tx.send(m).is_err() {
                break;
            }
        }
    });
    let (ra, rb) = tokio::join!(
        secure_initiate(atx, arx, &a, &p),
        secure_respond(btx, TReceiver(inj_rx), &b, &p)
    );
    let (mut a_tx, _a_rx, _) = ra.unwrap();
    let (_b_tx, mut b_rx, _) = rb.unwrap();
    a_tx.send(b"secret clipboard text".to_vec()).await.unwrap();
    assert!(matches!(b_rx.recv().await, Err(CoreError::Crypto(_))));
    // The receiver stays failed afterwards.
    a_tx.send(b"more".to_vec()).await.unwrap();
    assert!(b_rx.recv().await.is_err());
    let all = tap.lock().unwrap().concat();
    assert!(!contains(&all, b"secret clipboard"));
    drop(a_tx);
    fwd.abort();
}

#[tokio::test]
async fn handshake_fails_across_groups() {
    let a = DeviceIdentity::generate(DeviceId([1; 16]));
    let b = DeviceIdentity::generate(DeviceId([2; 16]));
    let (ra, rb) = handshake(
        &a,
        &b,
        &session_prologue(&[1; 16]),
        &session_prologue(&[2; 16]),
    )
    .await;
    assert!(matches!(ra, Err(CoreError::Crypto(_))));
    assert!(rb.is_err());
}

// TC17: a device whose static key is not a current member is refused after the handshake.
#[tokio::test]
async fn non_member_static_key_is_refused() {
    let f = founder();
    let stranger = DeviceIdentity::generate(DeviceId([66; 16]));
    let p = session_prologue(&f.config.group_id);
    let (ra, rb) = handshake(&stranger, f.mgr.identity(), &p, &p).await;
    let (_, _, peer_of_founder) = ra.unwrap();
    let (_, _, peer_of_stranger) = rb.unwrap();
    assert_eq!(
        authenticate_member(&f.log, &peer_of_stranger),
        Err(CoreError::NotMember)
    );
    assert_eq!(
        authenticate_member(&f.log, &peer_of_founder),
        Ok(f.mgr.device())
    );
}

// TC18 / TC26 end-to-end: a removal reaches a member that syncs with the remover, after
// which the removed device's key no longer authenticates there either.
#[tokio::test]
async fn removal_propagates_through_accept_members() {
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = DeviceIdentity::generate(DeviceId([2; 16]));
    let laptop = DeviceIdentity::generate(DeviceId([3; 16]));
    let (j, a, _) = attempt(&f, &phone, PW, &rl, None).await;
    j.unwrap();
    f.log.push(a.unwrap().new_entry);
    let (j, a, _) = attempt(&f, &laptop, PW, &rl, None).await;
    let mut laptop_log = j.unwrap().log;
    f.log.push(a.unwrap().new_entry);

    let rm = sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: phone.device(),
        },
        Hlc::new(5_000, 0),
    );
    f.log.push(rm.clone());
    // The laptop receives the founder's whole log during its next session.
    let new = f.mgr_accept(&laptop_log, &f.log);
    assert_eq!(new, vec![rm]);
    laptop_log.extend(new);
    assert_eq!(
        authenticate_member(&laptop_log, &phone.dh_pub()),
        Err(CoreError::NotMember)
    );
    assert_eq!(
        authenticate_member(&laptop_log, &laptop.dh_pub()),
        Ok(laptop.device())
    );

    // The removed phone's later entry is rejected by the laptop.
    let late = sign_entry(
        &phone,
        MemberOp::Rename {
            device: phone.device(),
            name: "x".into(),
        },
        Hlc::new(6_000, 0),
    );
    assert!(f.mgr_accept(&laptop_log, &[late]).is_empty());
}

impl Founder {
    fn mgr_accept(&self, local: &[MemberEntry], incoming: &[MemberEntry]) -> Vec<MemberEntry> {
        use lp_model::GroupAuthority;
        self.mgr.accept_members(local, incoming)
    }
}
