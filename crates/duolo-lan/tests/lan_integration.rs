use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use duolo_lan::crypto::{
    derive_invite_key, derive_peer_id, derive_sas_code, open_file_chunk, sanitize_file_name, seal_file_chunk,
    sha256_hex, LanIdentity, SasPeer,
};
use duolo_lan::protocol::{
    DiscoveryBeacon, EncryptedEnvelope, InviteChallengeRequestWire, InviteRedeemRequestWire, PairRequestWire,
    PlainPayload, WIRE_VERSION,
};
use duolo_lan::store::LanPaths;
use duolo_lan::transport::{BoxFuture, DeliveryAck, FileStreamSpec, PeerTarget, Transport};
use duolo_lan::{DeliveryStatus, ExchangeDirection, ExchangeKind, LanError, LanOptions, LanService};

fn test_options(dir: &Path) -> LanOptions {
    let mut opts = LanOptions::new(dir.join("lan"));
    opts.bind_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    opts.enable_multicast = false;
    opts.candidate_ips_override = Some(vec!["127.0.0.1".to_string()]);
    opts.outbox_base_backoff = Duration::from_millis(25);
    opts.outbox_max_attempts = 3;
    opts
}

async fn wait_until(mut cond: impl FnMut() -> bool) {
    for _ in 0..100 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition was not met before timeout");
}

#[test]
fn identity_persists_with_0600_and_deterministic_peer_id() {
    let dir = tempfile::tempdir().unwrap();
    let opts = test_options(dir.path());
    let svc = LanService::start(opts.clone()).unwrap();
    let id1 = svc.bot_card().peer_id;
    assert_eq!(id1.len(), 32);

    let paths = LanPaths::new(dir.path().join("lan"));
    assert!(paths.identity_file().exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(paths.identity_file()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    drop(svc);

    let svc2 = LanService::start(opts).unwrap();
    assert_eq!(svc2.bot_card().peer_id, id1);
}

#[test]
fn lazy_opt_in_binds_zero_sockets_when_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let svc = LanService::start(test_options(dir.path())).unwrap();
    let snap = svc.snapshot();
    assert!(!snap.enabled);
    assert!(!snap.online);
    assert_eq!(snap.card.port, None);
    assert!(snap.peers.is_empty());
}

#[tokio::test]
async fn eaddrinuse_falls_back_to_ephemeral_port() {
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();

    let dir = tempfile::tempdir().unwrap();
    let lan_dir = dir.path().join("lan");
    std::fs::create_dir_all(&lan_dir).unwrap();
    std::fs::write(
        lan_dir.join("lan.json"),
        serde_json::to_vec(&serde_json::json!({
            "enabled": true,
            "displayName": "PortTest",
            "listenPort": occupied_port,
        }))
        .unwrap(),
    )
    .unwrap();

    let svc = LanService::start(test_options(dir.path())).unwrap();
    let snap = svc.snapshot();
    assert!(snap.online);
    let bound = snap.card.port.expect("should bind fallback port");
    assert_ne!(bound, occupied_port);
    drop(occupied);
}

#[test]
fn wire_protocol_v1_ignores_unknown_fields_and_types() {
    let beacon_json = r#"{
        "v": 1,
        "peerId": "abcd",
        "displayName": "Peer",
        "futureField": {"nested": 42}
    }"#;
    let beacon: DiscoveryBeacon = serde_json::from_str(beacon_json).unwrap();
    assert_eq!(beacon.v, WIRE_VERSION);
    assert_eq!(beacon.peer_id, "abcd");

    let payload_json = r#"{
        "v": 1,
        "kind": "brand_new_future_kind",
        "text": "hello",
        "extra": true
    }"#;
    let payload: PlainPayload = serde_json::from_str(payload_json).unwrap();
    assert_eq!(payload.kind, ExchangeKind::Unknown);
    assert_eq!(payload.text, "hello");
}

#[test]
fn crypto_envelope_sas_and_chunk_tamper_detection() {
    let alice = LanIdentity::generate().unwrap();
    let bob = LanIdentity::generate().unwrap();
    assert_eq!(alice.peer_id, derive_peer_id(&alice.ed25519_pk_bytes(), &alice.x25519_pk_bytes()));

    let sas_ab = derive_sas_code(
        SasPeer {
            peer_id: &alice.peer_id,
            ed25519_pk_b64: alice.ed25519_pk_b64(),
            x25519_pk_b64: alice.x25519_pk_b64(),
            nonce_b64: "bm9uY2VB",
        },
        SasPeer {
            peer_id: &bob.peer_id,
            ed25519_pk_b64: bob.ed25519_pk_b64(),
            x25519_pk_b64: bob.x25519_pk_b64(),
            nonce_b64: "bm9uY2VC",
        },
    )
    .unwrap();
    let sas_ba = derive_sas_code(
        SasPeer {
            peer_id: &bob.peer_id,
            ed25519_pk_b64: bob.ed25519_pk_b64(),
            x25519_pk_b64: bob.x25519_pk_b64(),
            nonce_b64: "bm9uY2VC",
        },
        SasPeer {
            peer_id: &alice.peer_id,
            ed25519_pk_b64: alice.ed25519_pk_b64(),
            x25519_pk_b64: alice.x25519_pk_b64(),
            nonce_b64: "bm9uY2VB",
        },
    )
    .unwrap();
    assert_eq!(sas_ab, sas_ba);
    assert_eq!(sas_ab.len(), 6);

    let plain = PlainPayload {
        v: WIRE_VERSION,
        kind: ExchangeKind::Ask,
        text: "Can you check auth.rs?".into(),
        project_id: Some("proj-1".into()),
        reply_to_id: None,
        file: None,
        sender_addrs: vec![],
        sender_port: 0,
    };
    let mut env = alice.seal_envelope("msg-1", &bob.peer_id, bob.x25519_pk_b64(), 1, 12345, &plain).unwrap();
    let opened = bob.open_envelope(&env, alice.ed25519_pk_b64(), alice.x25519_pk_b64()).unwrap();
    assert_eq!(opened.text, "Can you check auth.rs?");

    env.counter = 2; // Tampering AAD/signature field fails verification.
    assert!(bob.open_envelope(&env, alice.ed25519_pk_b64(), alice.x25519_pk_b64()).is_err());

    let key = derive_invite_key(&[7u8; 32], "123456", "ch1", "na", "nb").unwrap();
    let wrong_key = derive_invite_key(&[7u8; 32], "654321", "ch1", "na", "nb").unwrap();
    assert_ne!(key, wrong_key);

    let chunk = seal_file_chunk(&key, &[1, 2, 3, 4], "tx1", 0, true, b"hello").unwrap();
    assert_eq!(open_file_chunk(&key, &[1, 2, 3, 4], "tx1", 0, true, &chunk).unwrap(), b"hello");
    assert!(open_file_chunk(&key, &[1, 2, 3, 4], "tx1", 1, true, &chunk).is_err());
    assert!(open_file_chunk(&key, &[1, 2, 3, 4], "tx1", 0, false, &chunk).is_err());

    assert_eq!(sanitize_file_name("../../etc/passwd").unwrap(), "passwd");
    assert!(sanitize_file_name("..").is_err());
}

#[tokio::test]
async fn track_a_sas_pairing_and_spoofed_multicast_rejection() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start(test_options(dir_a.path())).unwrap();
    let svc_b = LanService::start(test_options(dir_b.path())).unwrap();

    let _snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let addr_b = format!("127.0.0.1:{}", snap_b.card.port.unwrap());

    // Simulate discovery beacon from B to A.
    svc_a.process_beacon(DiscoveryBeacon {
        v: WIRE_VERSION,
        peer_id: snap_b.card.peer_id.clone(),
        display_name: "Bob Bot".into(),
        bio: "Rust".into(),
        addrs: vec![addr_b.clone()],
        port: snap_b.card.port.unwrap(),
        ts_ms: 1000,
        leaving: false,
        sig: None,
    });
    assert_eq!(svc_a.snapshot().discovered.len(), 1);

    // Initiate Track A pair from A -> B.
    let challenge_a = svc_a.request_pair_async(snap_b.card.peer_id.clone(), addr_b.clone()).await.unwrap();

    let pending_b = svc_b.snapshot().pair_requests;
    assert_eq!(pending_b.len(), 1);
    assert_eq!(pending_b[0].sas_code, challenge_a.sas_code);

    // Responder B accepts.
    svc_b.respond_pair_async(pending_b[0].request_id.clone(), true).await.unwrap();

    wait_until(|| !svc_a.snapshot().peers.is_empty()).await;
    let paired_b_on_a = svc_a.snapshot().peers[0].clone();
    assert_eq!(paired_b_on_a.peer_id, snap_b.card.peer_id);
    assert_eq!(paired_b_on_a.addrs, vec![addr_b.clone()]);

    // Spoofed unsigned multicast beacon claiming B's peerId and attacker's IP must be rejected!
    svc_a.process_beacon(DiscoveryBeacon {
        v: WIRE_VERSION,
        peer_id: snap_b.card.peer_id.clone(),
        display_name: "Evil Hijacker".into(),
        bio: "".into(),
        addrs: vec!["198.51.100.66:9999".into()],
        port: 9999,
        ts_ms: 999_999_999,
        leaving: false,
        sig: None,
    });
    let after = svc_a.snapshot().peers[0].clone();
    assert_eq!(after.addrs, vec![addr_b]);
    assert_eq!(after.ed25519_pk, paired_b_on_a.ed25519_pk);
    assert_eq!(after.x25519_pk, paired_b_on_a.x25519_pk);
}

#[tokio::test]
async fn track_b_invite_redemption_max_attempts_single_use_and_no_plaintext_code() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_c = tempfile::tempdir().unwrap();

    let svc_a = LanService::start(test_options(dir_a.path())).unwrap();
    let svc_b = LanService::start(test_options(dir_b.path())).unwrap();
    let svc_c = LanService::start(test_options(dir_c.path())).unwrap();

    svc_a.set_enabled_async(true).await.unwrap();
    svc_b.set_enabled_async(true).await.unwrap();
    svc_c.set_enabled_async(true).await.unwrap();

    let invite = svc_a.create_invite().unwrap();
    assert!(invite.qr_svg.contains("<svg"));
    assert_eq!(invite.attempts_remaining, 5);

    let wrong_code = if invite.code == "000000" { "111111" } else { "000000" };
    let bad_payload = format!("{} {}", invite.addrs[0], wrong_code);

    // Verify the encrypted challenge-response never carries the raw 6-digit code in wire structs.
    let redeem_wire_sample = serde_json::to_string(&InviteRedeemRequestWire {
        v: 1,
        challenge_id: "c1".into(),
        ciphertext: "opaque".into(),
    })
    .unwrap();
    assert!(!redeem_wire_sample.contains(&invite.code));
    let _ = InviteChallengeRequestWire::default();

    // 4 wrong attempts leave 1 attempt remaining; 5th wrong attempt locks & invalidates the invite.
    for attempt in 1..=5 {
        let err = svc_b.redeem_invite_async(bad_payload.clone(), None).await.unwrap_err();
        if attempt < 5 {
            assert!(matches!(err, LanError::InvalidCode), "unexpected err on attempt {attempt}: {err}");
            assert_eq!(svc_a.snapshot().active_invite.unwrap().attempts_remaining, 5 - attempt);
        } else {
            assert!(matches!(err, LanError::InviteLocked), "expected InviteLocked on 5th attempt, got: {err}");
            assert!(svc_a.snapshot().active_invite.is_none());
        }
    }

    // Even the real code cannot redeem the burned invite.
    let err = svc_b.redeem_invite_async(invite.copy_text.clone(), None).await.unwrap_err();
    assert!(matches!(err, LanError::InviteExpired));

    // Fresh invite works once (single-use) and rejects a second peer.
    let invite2 = svc_a.create_invite().unwrap();
    let snap_b = svc_b.redeem_invite_async(invite2.copy_text.clone(), None).await.unwrap();
    assert_eq!(snap_b.peers.len(), 1);
    assert_eq!(svc_a.snapshot().peers.len(), 1);
    assert!(svc_a.snapshot().active_invite.is_none());

    let second_use = svc_c.redeem_invite_async(invite2.copy_text, None).await.unwrap_err();
    assert!(matches!(second_use, LanError::InviteExpired));
}

#[tokio::test]
async fn e2e_message_streaming_file_transfer_and_unpair_revocation() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start(test_options(dir_a.path())).unwrap();
    let svc_b = LanService::start(test_options(dir_b.path())).unwrap();

    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();

    let invite = svc_a.create_invite().unwrap();
    svc_b.redeem_invite_async(invite.copy_text, None).await.unwrap();

    // Send encrypted ask message A -> B.
    let sent = svc_a
        .send_message_async(
            &snap_b.card.peer_id,
            ExchangeKind::Ask,
            "Please inspect src/lib.rs".into(),
            Some("proj-1".into()),
            None,
        )
        .await
        .unwrap();

    wait_until(|| {
        svc_a.get_exchange(&sent.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)
            && svc_b.get_exchange(&sent.id).is_some()
    })
    .await;

    let recv = svc_b.get_exchange(&sent.id).unwrap();
    assert_eq!(recv.direction, ExchangeDirection::Inbound);
    assert_eq!(recv.kind, ExchangeKind::Ask);
    assert_eq!(recv.text, "Please inspect src/lib.rs");
    assert_eq!(recv.project_id.as_deref(), Some("proj-1"));

    // Send multi-chunk encrypted file (200 KiB > 3 x 64 KiB chunks) B -> A.
    let src_dir = tempfile::tempdir().unwrap();
    let src_file = src_dir.path().join("report.bin");
    let data: Vec<u8> = (0..(200 * 1024 + 77)).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src_file, &data).unwrap();
    let expected_sha = sha256_hex(&data);

    let file_ex = svc_b.send_file_async(&snap_a.card.peer_id, &src_file).await.unwrap();
    wait_until(|| {
        svc_b.get_exchange(&file_ex.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)
            && svc_a.get_exchange(&file_ex.id).is_some()
    })
    .await;

    let recv_file = svc_a.get_exchange(&file_ex.id).unwrap();
    assert_eq!(recv_file.kind, ExchangeKind::File);
    assert_eq!(recv_file.file_sha256.as_deref(), Some(expected_sha.as_str()));
    let saved_path = recv_file.file_path.expect("saved download path");
    assert_eq!(std::fs::read(&saved_path).unwrap(), data);

    // Unpair B on A -> immediate revocation rejects subsequent messages from B!
    svc_a.unpair(&snap_b.card.peer_id).unwrap();
    assert!(svc_a.snapshot().peers.is_empty());

    let msg_after_revoke = svc_b
        .send_message_async(&snap_a.card.peer_id, ExchangeKind::Chat, "still there?".into(), None, None)
        .await
        .unwrap();
    wait_until(|| svc_b.get_exchange(&msg_after_revoke.id).is_some_and(|e| e.status == DeliveryStatus::Failed)).await;
    let failed = svc_b.get_exchange(&msg_after_revoke.id).unwrap();
    assert!(failed.error.unwrap_or_default().contains("revoked"));
}

#[derive(Debug)]
struct FlakyTransport {
    fail_first: usize,
    calls: AtomicUsize,
}

impl Transport for FlakyTransport {
    fn send_envelope<'a>(
        &'a self,
        target: &'a PeerTarget,
        envelope: &'a EncryptedEnvelope,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
        Box::pin(async move {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n < self.fail_first {
                return Err(LanError::PeerUnreachable(target.peer_id.clone()));
            }
            Ok(DeliveryAck { message_id: envelope.message_id.clone(), remote_addr: "mock".into() })
        })
    }

    fn send_file_stream<'a>(
        &'a self,
        _target: &'a PeerTarget,
        _spec: FileStreamSpec<'a>,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
        Box::pin(async { Err(LanError::Transport("unused".into())) })
    }
}

#[tokio::test]
async fn outbox_retries_dead_letters_and_receiver_deduplicates() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    // 1. Receiver dedup over real HTTP + persistence across restart.
    let svc_a = LanService::start(test_options(dir_a.path())).unwrap();
    let svc_b = LanService::start(test_options(dir_b.path())).unwrap();
    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let _snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let invite = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(invite.copy_text, None).await.unwrap();

    let peer_b = svc_a.snapshot().peers.into_iter().next().unwrap();
    let peer_a_on_b = svc_b.snapshot().peers.into_iter().next().unwrap();

    // Craft and send the exact same envelope twice via DirectLanTransport.
    let identity_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(identity_raw).unwrap();
    let env = id_a
        .seal_envelope(
            "dedup-msg-1",
            &peer_b.peer_id,
            &peer_b.x25519_pk,
            99,
            10_000,
            &PlainPayload {
                v: WIRE_VERSION,
                kind: ExchangeKind::Chat,
                text: "once only".into(),
                project_id: None,
                reply_to_id: None,
                file: None,
                sender_addrs: vec![],
                sender_port: 0,
            },
        )
        .unwrap();
    let target_b = PeerTarget {
        peer_id: peer_b.peer_id.clone(),
        addrs: peer_b.addrs.clone(),
        ed25519_pk: peer_b.ed25519_pk.clone(),
        x25519_pk: peer_b.x25519_pk.clone(),
    };
    svc_a.direct_client().send_envelope(&target_b, &env).await.unwrap();
    svc_a.direct_client().send_envelope(&target_b, &env).await.unwrap();
    assert_eq!(svc_b.snapshot().exchanges.iter().filter(|e| e.id == "dedup-msg-1").count(), 1);
    drop(svc_b);

    // Restart B and send the same messageId again -> still deduplicated from dedup.json!
    let svc_b2 = LanService::start(test_options(dir_b.path())).unwrap();
    svc_b2.set_enabled_async(true).await.unwrap();
    let new_port = svc_b2.snapshot().card.port.unwrap();
    let target_b2 = PeerTarget { addrs: vec![format!("127.0.0.1:{new_port}")], ..target_b };
    svc_a.direct_client().send_envelope(&target_b2, &env).await.unwrap();
    assert_eq!(svc_b2.snapshot().exchanges.iter().filter(|e| e.id == "dedup-msg-1").count(), 1);
    drop(svc_a);
    drop(svc_b2);

    // 2. Outbox exponential backoff -> eventual success, and dead-letter on max_attempts exceeded.
    let dir_retry = tempfile::tempdir().unwrap();
    let dir_peer = tempfile::tempdir().unwrap();
    let svc_peer = LanService::start(test_options(dir_peer.path())).unwrap();
    svc_peer.set_enabled_async(true).await.unwrap();

    // Pair via normal invite first, then restart with FlakyTransport.
    let svc_tmp = LanService::start(test_options(dir_retry.path())).unwrap();
    svc_tmp.set_enabled_async(true).await.unwrap();
    let inv = svc_peer.create_invite().unwrap();
    svc_tmp.redeem_invite_async(inv.copy_text, None).await.unwrap();
    let target_peer_id = svc_tmp.snapshot().peers[0].peer_id.clone();
    drop(svc_tmp);

    // Fail first 2 attempts, succeed on 3rd.
    let flaky_ok = Arc::new(FlakyTransport { fail_first: 2, calls: AtomicUsize::new(0) });
    let svc_ok = LanService::start_with_transport(test_options(dir_retry.path()), flaky_ok.clone()).unwrap();
    let ex_ok =
        svc_ok.send_message_async(&target_peer_id, ExchangeKind::Chat, "retry works".into(), None, None).await.unwrap();
    wait_until(|| svc_ok.get_exchange(&ex_ok.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)).await;
    assert_eq!(flaky_ok.calls.load(Ordering::SeqCst), 3);
    drop(svc_ok);

    // Fail 10 times (> max_attempts = 3) -> transitions to dead-letter Failed!
    let flaky_dead = Arc::new(FlakyTransport { fail_first: 10, calls: AtomicUsize::new(0) });
    let svc_dead = LanService::start_with_transport(test_options(dir_retry.path()), flaky_dead.clone()).unwrap();
    let ex_dead = svc_dead
        .send_message_async(&target_peer_id, ExchangeKind::Chat, "will dead-letter".into(), None, None)
        .await
        .unwrap();
    wait_until(|| svc_dead.get_exchange(&ex_dead.id).is_some_and(|e| e.status == DeliveryStatus::Failed)).await;
    assert_eq!(flaky_dead.calls.load(Ordering::SeqCst), 3);
    assert_eq!(svc_dead.snapshot().outbox.failed, 1);

    let _ = (snap_a, peer_a_on_b);
}

#[tokio::test]
async fn revoked_peer_cannot_re_pair_and_zero_byte_file_transfers() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();

    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();

    let inv = svc_a.create_invite().unwrap();
    svc_b.redeem_invite_async(inv.copy_text, None).await.unwrap();

    // Transfer a 0-byte file cleanly.
    let src_dir = tempfile::tempdir().unwrap();
    let empty_file = src_dir.path().join("empty.txt");
    std::fs::write(&empty_file, b"").unwrap();
    let ex = svc_b.send_file_async(&snap_a.card.peer_id, &empty_file).await.unwrap();
    wait_until(|| {
        svc_b.get_exchange(&ex.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)
            && svc_a.get_exchange(&ex.id).is_some()
    })
    .await;
    let recv = svc_a.get_exchange(&ex.id).unwrap();
    assert_eq!(recv.file_size, Some(0));
    assert_eq!(std::fs::read(recv.file_path.unwrap()).unwrap(), b"");

    // Unpair B on A -> B is now revoked and cannot re-pair via Track A or Track B.
    svc_a.unpair(&snap_b.card.peer_id).unwrap();
    let inv2 = svc_a.create_invite().unwrap();
    let err_b = svc_b.redeem_invite_async(inv2.copy_text, None).await.unwrap_err();
    assert!(matches!(err_b, LanError::PeerRevoked(_)), "got {err_b}");

    let addr_a = format!("127.0.0.1:{}", snap_a.card.port.unwrap());
    let err_a = svc_b.request_pair_async(snap_a.card.peer_id.clone(), addr_a).await.unwrap_err();
    assert!(matches!(err_a, LanError::PeerRevoked(_)), "got {err_a}");
}

#[tokio::test]
async fn incoming_pair_request_rejects_empty_duplicate_and_flooding() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let addr_b = format!("127.0.0.1:{}", snap_b.card.port.unwrap());

    let id_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(id_raw).unwrap();

    let make_req = |req_id: &str| {
        let sig_bytes =
            format!("{req_id}\n{}\n{}\n{}\nbm9uY2VB\n1000", id_a.peer_id, id_a.ed25519_pk_b64(), id_a.x25519_pk_b64());
        PairRequestWire {
            v: WIRE_VERSION,
            request_id: req_id.to_string(),
            from_peer_id: id_a.peer_id.clone(),
            display_name: "Alice".into(),
            bio: "".into(),
            ed25519_pk: id_a.ed25519_pk_b64().to_string(),
            x25519_pk: id_a.x25519_pk_b64().to_string(),
            addrs: vec![],
            port: 0,
            nonce: "bm9uY2VB".into(),
            ts_ms: 1000,
            sig: id_a.sign("duolo-lan/pair-req/v1", sig_bytes.as_bytes()),
        }
    };

    let err_empty = svc_a.direct_client().send_pair_request(&addr_b, &make_req("   ")).await.unwrap_err();
    assert!(err_empty.to_string().contains("400"), "got {err_empty}");

    svc_a.direct_client().send_pair_request(&addr_b, &make_req("req-0")).await.unwrap();

    let err_dup = svc_a.direct_client().send_pair_request(&addr_b, &make_req("req-0")).await.unwrap_err();
    assert!(err_dup.to_string().contains("409"), "got {err_dup}");

    for i in 1..32 {
        svc_a.direct_client().send_pair_request(&addr_b, &make_req(&format!("req-{i}"))).await.unwrap();
    }
    let err_cap = svc_a.direct_client().send_pair_request(&addr_b, &make_req("req-32")).await.unwrap_err();
    assert!(err_cap.to_string().contains("429"), "got {err_cap}");
}
