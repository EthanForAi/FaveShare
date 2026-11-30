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
        shared: None,
        persist_shared: None,
        legacy_people: true,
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
                None,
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

// Case: a phone joins as a new person; a device joins as MyDevice with the issued code " K7Q2-M9XD
// "; another reuses the used-up code; another uses a code with no checker.
// Expected: new person's person == its own device id; MyDevice joiner's person == the founder's
// device; reused code and no checker both give WrongDeviceCode (joiner and admitter), with nothing
// persisted.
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

// Case: a phone joins the founder's group with the right password, then retries the join after the
// welcome is lost.
// Expected: joiner gets the founder's config and admitter name "Studio Mac"; exactly the new entry
// is persisted with the phone's device, name "Wen's iPhone" and kind Iphone; both members lists
// match, the phone authenticates, discovery tags match after store_joined.
// Expected: the retry returns the same entry and the log does not grow.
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
// Case: a phone tries to join with the wrong password.
// Expected: joiner and admitter both return CoreError::WrongPassword; nothing is persisted.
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
// Case: five wrong-password attempts, then the right password at 0s, +120s and +300s.
// Expected: each wrong try is WrongPassword; then TooManyAttempts{retry_after_secs: 300} on both
// sides with nothing persisted, then 180 after 120s; after 300s in total the join succeeds on both
// sides.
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
// Case: the join traffic is recorded for a right and a wrong password.
// Expected: at least 4 frames each time; the bytes contain neither password, the verifier (or its
// first 8 bytes), the first 8 bytes of the group secret, nor the wrong password's verifier prefix.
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
// Case: a man in the middle relays the plain messages but runs its own SPAKE2 with a guessed
// password towards each side.
// Expected: the joiner sends Abort; both joiner and admitter return CoreError::WrongPassword.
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
        shared: None,
        persist_shared: None,
        legacy_people: true,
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
            None,
        ),
        admit(&mut atx, &mut arx, &ctx),
        mitm
    );
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(a.unwrap_err(), CoreError::WrongPassword);
}

// TC33: after removal and a password change, the removed device (knowing only the old
// password) cannot join again; a device with the new password can.
// Case: a joined phone is removed and the password is changed; the phone retries with the old
// password, then a laptop joins with the new one.
// Expected: phone is no longer a member and epoch is 2; its retry is WrongPassword on both sides,
// nothing persisted; group secret differs and the old discovery tag no longer matches; the laptop
// joins with config epoch 2.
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

// Case: the admitter's log is another device's group, so the admitter is not a member.
// Expected: the joiner gets CoreError::Protocol("join refused") (the admitter's Refused{Invalid});
// the admitter returns CoreError::NotMember; nothing persisted.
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
    assert_eq!(j.unwrap_err(), CoreError::Protocol("join refused".into()));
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

// Case: two devices handshake, then both send frames (max size, empty, MAX_FRAGMENT,
// MAX_FRAGMENT+1, "hello") while receiving concurrently.
// Expected: each side sees the other's DH key and receives exactly the same frames in order; a
// MAX_FRAME_BYTES+1 frame is refused with CoreError::Invalid; after the sender drops, recv returns
// None.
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

// Case: the first transport message after the handshake has its last byte flipped on the way.
// Expected: the receiver returns CoreError::Crypto and stays failed for the next message; the
// recorded bytes never contain "secret clipboard".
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

// Case: two devices handshake with prologues for different group ids.
// Expected: the initiator gets CoreError::Crypto (message 2 does not decrypt); the responder then
// gets CoreError::Closed (the initiator hung up before message 3).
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
    assert_eq!(rb.err(), Some(CoreError::Closed));
}

// TC17: a device whose static key is not a current member is refused after the handshake.
// Case: a stranger handshakes with the founder, then each side's peer key is checked against the
// founder's log.
// Expected: the handshake completes; authenticate_member gives NotMember for the stranger's key and
// Ok(founder device) for the founder's.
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
// Case: phone and laptop join; the founder removes the phone; the laptop accepts the founder's log,
// then a later rename signed by the phone.
// Expected: accept_members returns exactly the remove entry; the phone's key then gives NotMember
// on the laptop and the laptop's own key authenticates; the phone's later entry is rejected (empty
// result).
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

// More join-protocol cases (every error path, modified and replayed messages, scripted peers).
mod join_edge;

// Nearby invites: wire form, every answer, tampering, timeouts, welcome checks, invite_entry.
mod invite_edge;

// ------------------------------------------------------------------ nearby invites

mod invites {
    use super::*;
    use crate::invite::{invite_entry, InviteAnswer, InviteChannel, InviteOffer};

    fn offer() -> InviteOffer {
        InviteOffer {
            name: "Wen's Mac".into(),
            kind: DeviceKind::Mac,
            person_name: Some("Wen".into()),
            people: vec!["Wen".into(), "Anna".into()],
            tag: None,
            port: 4242,
            mine: false,
        }
    }

    /// A invites B; B accepts; A adds B as a new person; B checks the welcome.
    // Case: A invites B nearby; B reads the offer and accepts; A adds B and sends the welcome.
    // Expected: B reads the exact offer; both show the same number (< 100); B gets the founder's
    // group id and the same full log; B is a member and its own person.
    #[tokio::test]
    async fn accepted_invite_makes_a_new_person() {
        let f = founder();
        let joiner = new_manager(2);
        let ((atx, arx), (btx, brx)) = pair();
        let a_id = f.mgr.identity().clone();
        let b_id = joiner.identity().clone();
        let (config, log) = (f.config.clone(), f.log.clone());
        let inviter = tokio::spawn(async move {
            let mut ch = InviteChannel::initiate(atx, arx, &a_id).await.unwrap();
            ch.offer(&offer()).await.unwrap();
            let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!("not accepted")
            };
            let entry = invite_entry(&log, &a_id, &j, Hlc::new(2_000, 0), false).unwrap();
            let mut full = log.clone();
            full.push(entry);
            ch.welcome(&config, full.clone()).await.unwrap();
            (ch.number, full)
        });
        let mut ch = InviteChannel::respond(btx, brx, &b_id).await.unwrap();
        let got = ch.read_offer().await.unwrap();
        assert_eq!(got, offer());
        let (cfg, log) = ch.accept(&b_id, "Anna's iPhone", DeviceKind::Iphone, false, None).await.unwrap();
        let (a_number, full) = inviter.await.unwrap();
        assert_eq!(a_number, ch.number, "both screens show the same number");
        assert!(ch.number < 100);
        assert_eq!(cfg.group_id, f.config.group_id);
        assert_eq!(log, full);
        let st = membership::derive(&log);
        assert!(st.is_member(&b_id.device()));
        assert_eq!(st.person_of(&b_id.device()), Some(b_id.device()), "a new person");
    }

    /// "Add my device": B becomes another device of A's person, and B refuses a welcome that
    /// makes it something else than what it accepted.
    // Case: "Add my device" with (sent mine, accepted mine) = (true,true), (false,true),
    // (true,false).
    // Expected: B reads offer.mine as offered; when they agree B's person equals A's person; when
    // they differ B's accept fails with CoreError::Protocol.
    #[tokio::test]
    async fn my_device_invite_joins_the_inviters_person() {
        for (sent_mine, accepted_mine) in [(true, true), (false, true), (true, false)] {
            let f = founder();
            let b = new_manager(2);
            let ((atx, arx), (btx, brx)) = pair();
            let a_id = f.mgr.identity().clone();
            let b_id = b.identity().clone();
            let (config, log) = (f.config.clone(), f.log.clone());
            tokio::spawn(async move {
                let mut ch = InviteChannel::initiate(atx, arx, &a_id).await.unwrap();
                ch.offer(&InviteOffer { mine: accepted_mine, ..offer() }).await.unwrap();
                let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else { panic!() };
                let e = invite_entry(&log, &a_id, &j, Hlc::new(2_000, 0), sent_mine).unwrap();
                let mut full = log.clone();
                full.push(e);
                ch.welcome(&config, full).await.unwrap();
            });
            let mut ch = InviteChannel::respond(btx, brx, &b_id).await.unwrap();
            let got = ch.read_offer().await.unwrap();
            assert_eq!(got.mine, accepted_mine);
            let r = ch.accept(&b_id, "My iPhone", DeviceKind::Iphone, got.mine, None).await;
            if sent_mine == accepted_mine {
                let (_, log) = r.unwrap();
                let st = membership::derive(&log);
                assert_eq!(st.person_of(&b_id.device()), st.person_of(&f.mgr.identity().device()));
            } else {
                assert!(matches!(r, Err(CoreError::Protocol(_))), "{sent_mine} {accepted_mine}");
            }
        }
    }

    // Case: B declines the offer, once not busy and once busy.
    // Expected: the inviter's answer is InviteAnswer::Declined and InviteAnswer::Busy respectively.
    #[tokio::test]
    async fn declined_and_busy_reach_the_inviter() {
        for busy in [false, true] {
            let a = new_manager(1);
            let b = new_manager(2);
            let ((atx, arx), (btx, brx)) = pair();
            let a_id = a.identity().clone();
            let inviter = tokio::spawn(async move {
                let mut ch = InviteChannel::initiate(atx, arx, &a_id).await.unwrap();
                ch.offer(&offer()).await.unwrap();
                ch.answer(Duration::from_secs(5)).await.unwrap()
            });
            let mut ch = InviteChannel::respond(btx, brx, b.identity()).await.unwrap();
            ch.read_offer().await.unwrap();
            ch.decline(busy).await;
            match (busy, inviter.await.unwrap()) {
                (false, InviteAnswer::Declined) | (true, InviteAnswer::Busy) => {}
                _ => panic!("wrong answer"),
            }
        }
    }

    /// Nobody answers: the inviter gives up with a timeout.
    // Case: B reads the offer and never answers; the inviter waits 120 s (paused clock).
    // Expected: the inviter's answer fails with CoreError::Timeout.
    #[tokio::test(start_paused = true)]
    async fn no_answer_times_out() {
        let a = new_manager(1);
        let b = new_manager(2);
        let ((atx, arx), (btx, brx)) = pair();
        let a_id = a.identity().clone();
        let inviter = tokio::spawn(async move {
            let mut ch = InviteChannel::initiate(atx, arx, &a_id).await.unwrap();
            ch.offer(&offer()).await.unwrap();
            ch.answer(Duration::from_secs(120)).await.err()
        });
        let mut ch = InviteChannel::respond(btx, brx, b.identity()).await.unwrap();
        ch.read_offer().await.unwrap();
        assert!(matches!(inviter.await.unwrap(), Some(CoreError::Timeout)));
        drop(ch);
    }

    /// A device in the middle runs one handshake with each side: the numbers differ (and the
    /// welcome, if any, could not name the real inviter's key).
    // Case: a middle device runs one handshake with A and another with B.
    // Expected: each leg's two hashes match, A's and B's hashes differ, and A's number equals the
    // middle's number on A's leg.
    #[tokio::test]
    async fn device_in_the_middle_sees_different_numbers() {
        let a = new_manager(1);
        let b = new_manager(2);
        let m = new_manager(3);
        let ((atx, arx), (m1tx, m1rx)) = pair();
        let ((m2tx, m2rx), (btx, brx)) = pair();
        let (a_id, m_id) = (a.identity().clone(), m.identity().clone());
        let m_id2 = m_id.clone();
        let with_a = tokio::spawn(async move {
            InviteChannel::respond(m1tx, m1rx, &m_id).await.unwrap().hash
        });
        let a_side = tokio::spawn(async move {
            InviteChannel::initiate(atx, arx, &a_id).await.unwrap().hash
        });
        let with_b = tokio::spawn(async move {
            InviteChannel::initiate(m2tx, m2rx, &m_id2).await.unwrap().hash
        });
        let b_side = InviteChannel::respond(btx, brx, b.identity()).await.unwrap().hash;
        let (h_am, h_a, h_mb) = (with_a.await.unwrap(), a_side.await.unwrap(), with_b.await.unwrap());
        assert_eq!(h_am, h_a, "each leg agrees with itself");
        assert_eq!(h_mb, b_side);
        assert_ne!(h_a, b_side, "A and B are not in one handshake");
        // The numbers come from those hashes: they match only by a 1-in-100 accident.
        assert_eq!(crate::invite::invite_number(&h_a), crate::invite::invite_number(&h_am));
    }

    /// The invited device must use the key it used in the handshake.
    // Case: B accepts the invite using another device's keys.
    // Expected: the inviter's answer fails with CoreError::Invalid.
    #[tokio::test]
    async fn accept_with_another_key_is_refused() {
        let a = new_manager(1);
        let b = new_manager(2);
        let other = new_manager(4);
        let ((atx, arx), (btx, brx)) = pair();
        let a_id = a.identity().clone();
        let inviter = tokio::spawn(async move {
            let mut ch = InviteChannel::initiate(atx, arx, &a_id).await.unwrap();
            ch.offer(&offer()).await.unwrap();
            ch.answer(Duration::from_secs(5)).await.err()
        });
        let mut ch = InviteChannel::respond(btx, brx, b.identity()).await.unwrap();
        ch.read_offer().await.unwrap();
        // Accept with someone else's keys (and so a proof over the right transcript, wrong key).
        let _ = tokio::time::timeout(
            Duration::from_millis(300),
            ch.accept(other.identity(), "x", DeviceKind::Iphone, false, None),
        )
        .await;
        assert!(matches!(inviter.await.unwrap(), Some(CoreError::Invalid(_))));
    }

    /// A welcome whose log does not name the device at the other end as a member is refused.
    // Case: a stranger invites B and sends a welcome with a log signed by a group the stranger is
    // not in.
    // Expected: B's accept fails with CoreError::Protocol.
    #[tokio::test]
    async fn welcome_from_a_non_member_is_refused() {
        let f = founder(); // device 1's group
        let stranger = new_manager(5);
        let b = new_manager(2);
        let ((atx, arx), (btx, brx)) = pair();
        let s_id = stranger.identity().clone();
        let f_id = f.mgr.identity().clone();
        let (config, log) = (f.config.clone(), f.log.clone());
        tokio::spawn(async move {
            // The stranger relays a log of a group it is not in (signed by the founder).
            let mut ch = InviteChannel::initiate(atx, arx, &s_id).await.unwrap();
            ch.offer(&offer()).await.unwrap();
            let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!()
            };
            let e = invite_entry(&log, &f_id, &j, Hlc::new(2_000, 0), false).unwrap();
            let mut full = log.clone();
            full.push(e);
            ch.welcome(&config, full).await.unwrap();
        });
        let mut ch = InviteChannel::respond(btx, brx, b.identity()).await.unwrap();
        ch.read_offer().await.unwrap();
        let r = ch.accept(b.identity(), "B", DeviceKind::Iphone, false, None).await;
        assert!(matches!(r, Err(CoreError::Protocol(_))));
    }

    /// Same epoch, different secrets (two automatic changes at once): every device settles
    /// on the same configuration.
    // Case: two devices with the same config both make an automatic password change at the same
    // epoch, then apply each other's config.
    // Expected: both changes have the same epoch; exactly one side switches; both end with the same
    // group secret and auto == true.
    #[test]
    fn concurrent_password_changes_converge() {
        use lp_model::GroupAuthority;
        let f = founder();
        let x = new_manager(1);
        let y = new_manager(1);
        for m in [&x, &y] {
            m.store_config_only(&f.config).unwrap();
        }
        let (cx, _) = x.change_password_full("random-one-aaaa", Hlc::new(5, 0), true).unwrap();
        let (cy, _) = y.change_password_full("random-two-bbbb", Hlc::new(5, 0), true).unwrap();
        assert_eq!(cx.epoch, cy.epoch);
        let bx = cx.to_bytes().unwrap();
        let by = cy.to_bytes().unwrap();
        let ax = x.apply_group_config(&by).unwrap();
        let ay = y.apply_group_config(&bx).unwrap();
        assert!(ax != ay, "exactly one side switches");
        assert_eq!(
            x.config().unwrap().unwrap().group_secret,
            y.config().unwrap().unwrap().group_secret
        );
        assert!(x.config().unwrap().unwrap().auto);
    }

    /// `auto` is omitted from the CBOR when false (older configurations stay identical).
    // Case: a config with auto false and one with auto true are encoded and decoded.
    // Expected: the false one's CBOR has no "auto" bytes and decodes with auto false; the true one
    // decodes with auto true.
    #[test]
    fn auto_flag_is_optional_in_cbor() {
        let f = founder();
        let plain = f.config.to_bytes().unwrap();
        assert!(!plain.windows(4).any(|w| w == b"auto"));
        let mut c = f.config.clone();
        c.auto = true;
        let b = c.to_bytes().unwrap();
        assert!(GroupConfig::from_bytes(&b).unwrap().auto);
        assert!(!GroupConfig::from_bytes(&plain).unwrap().auto);
    }
}

// ------------------------------------------------------------------ shared groups (1.1)

mod shared_groups {
    use super::*;

    fn add(by: &DeviceIdentity, d: &DeviceIdentity, person: Option<DeviceId>, t: u64) -> MemberEntry {
        sign_entry(
            by,
            MemberOp::Add {
                device: d.device(),
                name: "d".into(),
                kind: DeviceKind::Mac,
                sign_pub: d.sign_pub(),
                dh_pub: d.dh_pub(),
                person,
            },
            Hlc::new(t, 0),
        )
    }

    /// P and S live side by side in one secret store under different names.
    #[test]
    fn personal_and_shared_configs_coexist() {
        // Case: one secret store; the personal manager P creates a group, then the shared manager S
        // creates one; then S's group is cleared.
        // Expected: S has no config before it creates one; the two group ids differ; P's config
        // holds P's group id and S's holds S's; after clearing S, P's config is still there.
        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let id = Arc::new(DeviceIdentity::load_or_create(store.as_ref(), DeviceId([1; 16])).unwrap());
        let p = GroupManager::new(store.clone(), id.clone());
        let s = GroupManager::shared(store, id);
        let (pc, _) = p.create_group_with_params(PW, "Mac", DeviceKind::Mac, Hlc::new(1, 0), KdfParams::INSECURE_TEST).unwrap();
        assert!(s.config().unwrap().is_none(), "no shared group yet");
        let (sc, _) = s.create_group_as(PW, "Mac", DeviceKind::Mac, Hlc::new(2, 0), KdfParams::INSECURE_TEST, true, None).unwrap();
        assert_ne!(pc.group_id, sc.group_id);
        assert_eq!(p.config().unwrap().unwrap().group_id, pc.group_id);
        assert_eq!(s.config().unwrap().unwrap().group_id, sc.group_id);
        s.clear_group().unwrap();
        assert!(p.config().unwrap().is_some(), "leaving S keeps P");
    }

    /// The founder of a shared group names its My devices person; a new person joins with its
    /// own person id; nobody can join an existing person they don't belong to.
    #[test]
    fn people_in_a_shared_group() {
        // Case: A founds a shared group as person X; A adds its own device B as X and C as a new
        // person Y; C tries to add stranger M to X. Then C removes A and B and adds A back as X.
        // Expected: A and B are person X, C is person Y, M is not a member. After the removals A is
        // a member again as person X, and C is still person Y.
        let a = new_manager(1); // founder of S, My devices person = X (device 9)
        let b = new_manager(2); // A's own other device
        let c = new_manager(3); // another person, My devices id = Y (device 8)
        let m = new_manager(4); // a stranger's device
        let x = DeviceId([9; 16]);
        let y = DeviceId([8; 16]);
        let (_, founder) = a.create_group_as(PW, "A", DeviceKind::Mac, Hlc::new(1, 0), KdfParams::INSECURE_TEST, true, Some(x)).unwrap();
        let (ai, bi, ci, mi) = (a.identity(), b.identity(), c.identity(), m.identity());
        let log = vec![
            founder,
            add(ai, bi, Some(x), 2),   // my own device: author's person
            add(ai, ci, Some(y), 3),   // a new person Y
            add(ci, mi, Some(x), 4),   // C tries to add a device to X: refused
        ];
        let st = membership::derive(&log);
        assert_eq!(st.person_of(&ai.device()), Some(x), "founder named its person");
        assert_eq!(st.person_of(&bi.device()), Some(x));
        assert_eq!(st.person_of(&ci.device()), Some(y));
        assert!(!st.is_member(&mi.device()), "nobody joins someone else's person");
        // X's devices all leave; X is unused again, so A can be admitted back as X.
        let mut log2 = log.clone();
        log2.push(sign_entry(ci, MemberOp::Remove { device: ai.device() }, Hlc::new(5, 0)));
        log2.push(sign_entry(ci, MemberOp::Remove { device: bi.device() }, Hlc::new(6, 0)));
        log2.push(add(ci, ai, Some(x), 7));
        let st2 = membership::derive(&log2);
        assert!(st2.is_member(&ai.device()));
        assert_eq!(st2.person_of(&ai.device()), Some(x));
        let people = st2.people();
        assert_eq!(people.person_of(&ci.device()), y);
    }
}

mod people_both_view {
    use super::*;

    /// A device in the shared group that claims my person but is not in my own My devices is
    /// not mine: it never gets my Only me favorites.
    #[test]
    fn shared_group_cannot_make_a_device_mine() {
        // Case: My devices holds me and mine2. In a shared group founded by me as person X, my own
        // entries add mine2 and a stranger (device 7) to X.
        // Expected: the combined view gives mine2 person X and the stranger a person other than X;
        // with no shared group, mine2 is still person X.
        let me = new_manager(1);
        let mine2 = new_manager(2);
        let stranger = new_manager(7);
        let x = me.identity().device();
        let add = |by: &DeviceIdentity, d: &DeviceIdentity, p: Option<DeviceId>, t: u64| {
            sign_entry(by, MemberOp::Add {
                device: d.device(), name: "d".into(), kind: DeviceKind::Mac,
                sign_pub: d.sign_pub(), dh_pub: d.dh_pub(), person: p,
            }, Hlc::new(t, 0))
        };
        // My devices: me + mine2.
        let (_, pf) = me.create_group_with_params(PW, "Me", DeviceKind::Mac, Hlc::new(1, 0), KdfParams::INSECURE_TEST).unwrap();
        let personal = vec![pf, add(me.identity(), mine2.identity(), Some(x), 2)];
        // Shared group (founded by me as X) where my own entry adds the stranger to X: a bug
        // or an old compromised key of mine. The view must not treat it as mine.
        let shared_mgr = GroupManager::shared(Arc::new(MemorySecretStore::new()), me.identity().clone());
        let (_, sf) = shared_mgr.create_group_as(PW, "Me", DeviceKind::Mac, Hlc::new(3, 0), KdfParams::INSECURE_TEST, true, Some(x)).unwrap();
        let shared = vec![
            sf,
            add(me.identity(), mine2.identity(), Some(x), 4),
            add(me.identity(), stranger.identity(), Some(x), 5),
        ];
        let view = membership::people_both(&personal, &shared, x);
        assert_eq!(view.person_of(&mine2.identity().device()), x, "my real device is mine");
        assert_ne!(view.person_of(&stranger.identity().device()), x, "not in My devices: not mine");
        // Without a shared group the view is My devices'.
        let only = membership::people_both(&personal, &[], x);
        assert_eq!(only.person_of(&mine2.identity().device()), x);
    }
}

/// Who a joiner may claim to be when it joins a shared group as a new person (security fix
/// after the 1.1 merge review): the admitter checks `JoinerInfo::person` instead of signing it
/// as given.
mod person_claims {
    use super::*;
    use crate::invite::{invite_entry_in, InviteJoiner};

    fn id(n: u8) -> DeviceIdentity {
        DeviceIdentity::generate(DeviceId([n; 16]))
    }

    fn add(by: &DeviceIdentity, d: &DeviceIdentity, person: Option<DeviceId>, t: u64) -> MemberEntry {
        sign_entry(
            by,
            MemberOp::Add {
                device: d.device(),
                name: "d".into(),
                kind: DeviceKind::Mac,
                sign_pub: d.sign_pub(),
                dh_pub: d.dh_pub(),
                person,
            },
            Hlc::new(t, 0),
        )
    }

    fn joiner(d: &DeviceIdentity, person: Option<DeviceId>) -> InviteJoiner {
        InviteJoiner {
            device: d.device(),
            name: "J".into(),
            kind: DeviceKind::Iphone,
            sign_pub: d.sign_pub(),
            dh_pub: d.dh_pub(),
            person,
        }
    }

    fn person_in(log: &[MemberEntry], e: &MemberEntry) -> Option<DeviceId> {
        let mut l = log.to_vec();
        l.push(e.clone());
        match &e.op {
            MemberOp::Add { device, .. } => membership::derive(&l).person_of(device),
            _ => None,
        }
    }

    /// A (device 1) has My devices with B (device 2); A founded a shared group as its person A.
    fn setup() -> (DeviceIdentity, DeviceIdentity, Vec<MemberEntry>, Vec<MemberEntry>) {
        let (a, b) = (id(1), id(2));
        let plog = vec![add(&a, &a, None, 1), add(&a, &b, None, 2)];
        let slog = vec![add(&a, &a, Some(a.device()), 1)];
        (a, b, plog, slog)
    }

    #[allow(non_snake_case)]
    fn NOW_() -> Hlc {
        Hlc::new(10, 0)
    }

    fn refused_mine() -> CoreError {
        CoreError::Invalid("joiner claims to be one of this person's devices".into())
    }

    fn refused_taken() -> CoreError {
        CoreError::Invalid("joiner claims a person that is already in the group".into())
    }

    #[test]
    fn my_own_device_may_join_as_my_person() {
        // Case: B, a current member of A's My devices, uses A's family code / invitation and
        // claims A's person (as it does: its My devices person is A).
        // Expected: admitted, as person A (one of A's devices).
        let (a, b, plog, slog) = setup();
        let e = invite_entry_in(&slog, &a, &joiner(&b, Some(a.device())), NOW_(), false, Some(&plog)).unwrap();
        assert_eq!(person_in(&slog, &e), Some(a.device()));
    }

    #[test]
    fn a_stranger_cannot_claim_the_admitters_person() {
        // Case: M (device 7), not in A's My devices, claims A's person — with A's My devices log,
        // without it (no way to check), and as a device A once removed from My devices.
        // Expected: refused every time ("joiner claims to be one of this person's devices"); in
        // particular M never shows as A's device or gets to rename A.
        let (a, _b, plog, slog) = setup();
        let m = id(7);
        let claim = joiner(&m, Some(a.device()));
        assert_eq!(invite_entry_in(&slog, &a, &claim, NOW_(), false, Some(&plog)), Err(refused_mine()));
        assert_eq!(invite_entry_in(&slog, &a, &claim, NOW_(), false, None), Err(refused_mine()));
        let mut removed = plog.clone();
        removed.push(add(&a, &m, None, 3));
        removed.push(sign_entry(&a, MemberOp::Remove { device: m.device() }, Hlc::new(4, 0)));
        assert_eq!(invite_entry_in(&slog, &a, &claim, NOW_(), false, Some(&removed)), Err(refused_mine()));
    }

    #[test]
    fn a_stranger_cannot_claim_a_member_person_or_device() {
        // Case: C joined as itself; then E claims C's person, and F claims B's device id after B
        // joined the shared group as A's device.
        // Expected: both refused ("already in the group"); a person or device id in use is never
        // handed to someone else.
        let (a, b, plog, mut slog) = setup();
        let c = id(3);
        slog.push(invite_entry_in(&slog, &a, &joiner(&c, None), NOW_(), false, Some(&plog)).unwrap());
        let e = id(5);
        assert_eq!(
            invite_entry_in(&slog, &a, &joiner(&e, Some(c.device())), NOW_(), false, Some(&plog)),
            Err(refused_taken())
        );
        slog.push(invite_entry_in(&slog, &a, &joiner(&b, Some(a.device())), NOW_(), false, Some(&plog)).unwrap());
        let f = id(6);
        assert_eq!(
            invite_entry_in(&slog, &a, &joiner(&f, Some(b.device())), NOW_(), false, Some(&plog)),
            Err(refused_taken())
        );
    }

    #[test]
    fn new_people_join_as_themselves_or_their_own_my_devices_person() {
        // Case: C claims nothing; D claims itself; G claims Y (device 8, the founder of G's own
        // My devices, not in the shared group).
        // Expected: C and D are their own people; G is person Y (so G's other devices join it).
        let (a, _b, plog, slog) = setup();
        let (c, d, g) = (id(3), id(4), id(9));
        let y = DeviceId([8; 16]);
        for (j, want) in [
            (joiner(&c, None), c.device()),
            (joiner(&d, Some(d.device())), d.device()),
            (joiner(&g, Some(y)), y),
        ] {
            let e = invite_entry_in(&slog, &a, &j, NOW_(), false, Some(&plog)).unwrap();
            assert_eq!(person_in(&slog, &e), Some(want));
        }
    }

    #[test]
    fn a_person_who_left_can_be_admitted_again() {
        // Case: C joined as itself and was removed; C (re-keyed device 13) claims person C again.
        // Expected: admitted as C (no current member uses it), as the membership rules allow.
        let (a, _b, plog, mut slog) = setup();
        let c = id(3);
        slog.push(invite_entry_in(&slog, &a, &joiner(&c, None), NOW_(), false, Some(&plog)).unwrap());
        slog.push(sign_entry(&a, MemberOp::Remove { device: c.device() }, Hlc::new(11, 0)));
        let again = id(13);
        let e = invite_entry_in(&slog, &a, &joiner(&again, Some(c.device())), Hlc::new(12, 0), false, Some(&plog)).unwrap();
        assert_eq!(person_in(&slog, &e), Some(c.device()));
    }

    #[test]
    fn the_password_and_code_join_checks_the_same_way() {
        // Case: the shared-group password/code join path uses the same check (`claimed_person`)
        // with the admitter's My devices as `own_devices`.
        // Expected: B as A's person accepted; a stranger as A's person refused.
        let (a, b, plog, slog) = setup();
        let st = membership::derive(&slog);
        let info = |d: &DeviceIdentity, p: Option<DeviceId>| join::JoinerInfo {
            device: d.device(),
            name: "J".into(),
            kind: DeviceKind::Iphone,
            sign_pub: d.sign_pub(),
            dh_pub: d.dh_pub(),
            pop: Vec::new(),
            join_as: Some(join::JoinAs::NewPerson),
            person: p,
        };
        assert_eq!(join::claimed_person(&st, &a.device(), &info(&b, Some(a.device())), Some(&plog)), Ok(a.device()));
        assert_eq!(
            join::claimed_person(&st, &a.device(), &info(&id(7), Some(a.device())), Some(&plog)),
            Err(refused_mine())
        );
    }
}

mod ask_to_join {
    use super::*;
    use crate::ask::{check_new_person, JoinRequest, JoinRequestAnswer, JoinRequestChannel};
    use crate::invite::invite_entry_in;

    fn req(d: &DeviceIdentity, person: DeviceId) -> JoinRequest {
        JoinRequest {
            name: "Anna".into(),
            kind: DeviceKind::Iphone,
            device: d.device(),
            person,
        }
    }

    // Case: J asks the founder M (device 1); M reads the request, accepts, adds J with
    // `invite_entry_in` (new person, no own-devices log) and sends the welcome with its name.
    // Expected: M reads exactly what J sent; both channels show the same number (< 100); J's
    // join returns M's name, M's group id and the full log; J is a current member as the person
    // it asked for (its own device id here), M's person is another.
    #[tokio::test]
    async fn accepted_request_admits_a_new_person() {
        let f = founder();
        let j = new_manager(2);
        let ((atx, arx), (btx, brx)) = pair();
        let (m_id, j_id) = (f.mgr.identity().clone(), j.identity().clone());
        let (config, log) = (f.config.clone(), f.log.clone());
        let jd = j_id.device();
        let member = tokio::spawn(async move {
            let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
            let r = ch.read_request().await.unwrap();
            let joiner = ch.accept().await.unwrap();
            let entry = invite_entry_in(&log, &m_id, &joiner, Hlc::new(2_000, 0), false, None).unwrap();
            let mut full = log.clone();
            full.push(entry);
            ch.welcome("Wen's Mac", &config, full.clone()).await.unwrap();
            (r, ch.number, full)
        });
        let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
        ch.ask(&req(&j_id, jd)).await.unwrap();
        assert_eq!(ch.answer(Duration::from_secs(5)).await.unwrap(), JoinRequestAnswer::Accepted);
        let (name, cfg, got) = ch.join(&j_id, "Anna's iPhone", DeviceKind::Iphone, jd).await.unwrap();
        let (r, number, full) = member.await.unwrap();
        assert_eq!(r, req(&j_id, jd));
        assert_eq!(number, ch.number);
        assert!(number < 100);
        assert_eq!(name, "Wen's Mac");
        assert_eq!(cfg.group_id, f.config.group_id);
        assert_eq!(got, full);
        let st = membership::derive(&got);
        assert_eq!(st.person_of(&jd), Some(jd));
        assert_ne!(st.person_of(&f.mgr.identity().device()), Some(jd));
    }

    // Case: the member answers Busy, AlreadyMember, Declined, Refused; then one that never
    // answers (J waits 200 ms).
    // Expected: J reads each answer as sent; the silent one is Timeout.
    #[tokio::test]
    async fn every_answer_reaches_the_asker_and_silence_times_out() {
        for want in [
            JoinRequestAnswer::Busy,
            JoinRequestAnswer::AlreadyMember,
            JoinRequestAnswer::Declined,
            JoinRequestAnswer::Refused,
        ] {
            let (m, j) = (new_manager(1), new_manager(2));
            let ((atx, arx), (btx, brx)) = pair();
            let (m_id, j_id) = (m.identity().clone(), j.identity().clone());
            let member = tokio::spawn(async move {
                let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
                ch.read_request().await.unwrap();
                match want {
                    JoinRequestAnswer::Busy => ch.decline(true).await,
                    JoinRequestAnswer::Declined => ch.decline(false).await,
                    JoinRequestAnswer::AlreadyMember => ch.already_member().await,
                    _ => ch.refuse().await,
                }
                ch
            });
            let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
            ch.ask(&req(&j_id, j_id.device())).await.unwrap();
            assert_eq!(ch.answer(Duration::from_secs(5)).await.unwrap(), want);
            let _keep = member.await.unwrap();
        }
        let (m, j) = (new_manager(1), new_manager(2));
        let ((atx, arx), (btx, brx)) = pair();
        let (m_id, j_id) = (m.identity().clone(), j.identity().clone());
        let member = tokio::spawn(async move {
            let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
            ch.read_request().await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            ch
        });
        let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
        ch.ask(&req(&j_id, j_id.device())).await.unwrap();
        assert_eq!(
            ch.answer(Duration::from_millis(200)).await.err(),
            Some(CoreError::Timeout)
        );
        let _ = member.await;
    }

    // Case: J asks with protocol version 2 (a newer build) and with version 0.
    // Expected: the member's read_request fails with Protocol and J hears Refused (never a
    // hang).
    #[tokio::test]
    async fn another_version_is_refused() {
        for v in [0, 2] {
            let (m, j) = (new_manager(1), new_manager(2));
            let ((atx, arx), (btx, brx)) = pair();
            let (m_id, j_id) = (m.identity().clone(), j.identity().clone());
            let member = tokio::spawn(async move {
                let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
                let r = ch.read_request().await;
                (r.is_err(), ch)
            });
            let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
            ch.ask_version(v, &req(&j_id, j_id.device())).await.unwrap();
            assert_eq!(
                ch.answer(Duration::from_secs(5)).await.unwrap(),
                JoinRequestAnswer::Refused,
                "v{v}"
            );
            let (failed, _ch) = member.await.unwrap();
            assert!(failed, "v{v}");
        }
    }

    // Case: after Accept, J sends (a) its info with the keys of another identity (same device
    // id), (b) a different person than it asked as, (c) a different device id (other keys).
    // Expected: the member's accept fails with Invalid each time (nothing to add); J's join
    // fails (the member refuses).
    #[tokio::test]
    async fn info_that_differs_from_the_request_is_refused() {
        for case in ["other keys", "other person", "other device"] {
            let (m, j) = (new_manager(1), new_manager(2));
            let ((atx, arx), (btx, brx)) = pair();
            let (m_id, j_id) = (m.identity().clone(), j.identity().clone());
            let member = tokio::spawn(async move {
                let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
                ch.read_request().await.unwrap();
                let r = ch.accept().await;
                ch.refuse().await;
                r.err()
            });
            let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
            let asked = DeviceId([9; 16]);
            ch.ask(&req(&j_id, asked)).await.unwrap();
            assert_eq!(ch.answer(Duration::from_secs(5)).await.unwrap(), JoinRequestAnswer::Accepted);
            let r = match case {
                "other keys" => {
                    let other = DeviceIdentity::generate(j_id.device());
                    ch.join(&other, "x", DeviceKind::Mac, asked).await
                }
                "other person" => ch.join(&j_id, "x", DeviceKind::Mac, DeviceId([8; 16])).await,
                _ => {
                    let other = DeviceIdentity::generate(DeviceId([7; 16]));
                    ch.join(&other, "x", DeviceKind::Mac, asked).await
                }
            };
            assert!(r.is_err(), "{case}");
            assert!(matches!(member.await.unwrap(), Some(CoreError::Invalid(_))), "{case}");
        }
    }

    // Case: the member's welcome admits J as another person than it asked for (J asked as
    // person 9; the member signs person = J's own id), and a welcome of a group the member is
    // not in (another founder's log and configuration, J added there by that founder).
    // Expected: J's join fails with Protocol both times (it accepts only what it asked for).
    #[tokio::test]
    async fn a_welcome_that_is_not_what_was_asked_is_refused() {
        for case in ["other person", "member not in the log"] {
            let f = founder();
            let other = founder_with(5);
            let j = new_manager(2);
            let ((atx, arx), (btx, brx)) = pair();
            let (m_id, j_id) = (f.mgr.identity().clone(), j.identity().clone());
            let (config, log) = if case == "other person" {
                (f.config.clone(), f.log.clone())
            } else {
                (other.config.clone(), other.log.clone())
            };
            let signer = if case == "other person" {
                m_id.clone()
            } else {
                other.mgr.identity().clone()
            };
            let other_person = case == "other person";
            let member = tokio::spawn(async move {
                let mut ch = JoinRequestChannel::respond(btx, brx, &m_id).await.unwrap();
                ch.read_request().await.unwrap();
                let mut joiner = ch.accept().await.unwrap();
                if other_person {
                    joiner.person = None; // signs it as its own person instead
                }
                let entry = invite_entry_in(&log, &signer, &joiner, Hlc::new(2_000, 0), false, None).unwrap();
                let mut full = log.clone();
                full.push(entry);
                ch.welcome("M", &config, full).await.unwrap();
                ch
            });
            let mut ch = JoinRequestChannel::initiate(atx, arx, &j_id).await.unwrap();
            let asked = DeviceId([9; 16]);
            ch.ask(&req(&j_id, asked)).await.unwrap();
            assert_eq!(ch.answer(Duration::from_secs(5)).await.unwrap(), JoinRequestAnswer::Accepted);
            let r = ch.join(&j_id, "J", DeviceKind::Iphone, asked).await;
            assert!(matches!(r, Err(CoreError::Protocol(_))), "{case}: {r:?}");
            let _ = member.await;
        }
    }

    fn founder_with(n: u8) -> Founder {
        let mgr = new_manager(n);
        let (config, entry) = mgr
            .create_group_with_params(PW, "Other", DeviceKind::Mac, Hlc::new(1_000, 0), KdfParams::INSECURE_TEST)
            .unwrap();
        Founder { mgr, config, log: vec![entry] }
    }

    // Case: `check_new_person` for a member A (device 1, person 1) whose log also has T
    // (device 3, its own person 3) and T's second device 4 (person 3): rows of (device,
    // claimed person).
    // Expected: a fresh device as itself or as a fresh person → that person; claiming A's
    // person, using A's device id or A's person id as the device, a teammate's person, a
    // teammate's device id as the person, or a device id in use → refused (Invalid); an empty
    // log refuses only A's own ids.
    #[test]
    fn check_new_person_table() {
        let a = DeviceIdentity::generate(DeviceId([1; 16]));
        let t = DeviceIdentity::generate(DeviceId([3; 16]));
        let t2 = DeviceIdentity::generate(DeviceId([4; 16]));
        let add = |by: &DeviceIdentity, d: &DeviceIdentity, p: DeviceId, ms| {
            sign_entry(
                by,
                MemberOp::Add {
                    device: d.device(),
                    name: "d".into(),
                    kind: DeviceKind::Mac,
                    sign_pub: d.sign_pub(),
                    dh_pub: d.dh_pub(),
                    person: Some(p),
                },
                Hlc::new(ms, 0),
            )
        };
        let (ad, td, t2d) = (a.device(), t.device(), t2.device());
        let log = vec![add(&a, &a, ad, 1), add(&a, &t, td, 2), add(&t, &t2, td, 3)];
        let fresh = DeviceId([7; 16]);
        let fresh_p = DeviceId([8; 16]);
        let rows: Vec<(&str, DeviceId, DeviceId, bool)> = vec![
            ("itself", fresh, fresh, true),
            ("a fresh person", fresh, fresh_p, true),
            ("A's person", fresh, ad, false),
            ("A's device id as device", ad, fresh_p, false),
            ("T's person", fresh, td, false),
            ("T's second device as person", fresh, t2d, false),
            ("T's device id in use", t2d, fresh_p, false),
        ];
        for (label, device, person, ok) in rows {
            let r = check_new_person(&log, &ad, &ad, device, person);
            assert_eq!(r.is_ok(), ok, "{label}: {r:?}");
            if ok {
                assert_eq!(r.unwrap(), person, "{label}");
            } else {
                assert!(matches!(r, Err(CoreError::Invalid(_))), "{label}");
            }
        }
        assert!(check_new_person(&[], &ad, &ad, fresh, fresh_p).is_ok());
        assert!(check_new_person(&[], &ad, &ad, fresh, ad).is_err());
        assert!(check_new_person(&[], &ad, &ad, ad, fresh_p).is_err());
    }
}
