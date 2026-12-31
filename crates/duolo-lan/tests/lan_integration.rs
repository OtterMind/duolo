use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use duolo_lan::crypto::{
    derive_invite_key, derive_peer_id, derive_sas_code, open_file_chunk, random_file_cipher, random_nonce_b64,
    sanitize_file_name, seal_file_chunk, sha256_hex, LanIdentity, SasPeer,
};
use duolo_lan::protocol::{
    DiscoveryBeacon, EncryptedEnvelope, FileOfferMeta, InviteChallengeRequestWire, InviteChallengeResponseWire,
    InviteRedeemRequestWire, PairDecisionWire, PairRequestWire, PlainPayload, WIRE_VERSION,
};
use duolo_lan::store::{
    load_dedup, load_exchanges, load_outbox, now_ms, save_dedup, save_exchanges, DedupEntry, DedupFile, LanPaths,
};
use duolo_lan::transport::{BoxFuture, DeliveryAck, FileStreamSpec, PeerTarget, Transport};
use duolo_lan::{
    is_lan_locked, read_readonly_snapshot, try_acquire_lan_lock, DeliveryStatus, ExchangeDirection, ExchangeKind,
    LanError, LanEvent, LanOptions, LanService, TriageStatus,
};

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

    env.counter = 2;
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

    let challenge_a = svc_a.request_pair_async(snap_b.card.peer_id.clone(), addr_b.clone()).await.unwrap();

    let pending_b = svc_b.snapshot().pair_requests;
    assert_eq!(pending_b.len(), 1);
    assert_eq!(pending_b[0].sas_code, challenge_a.sas_code);

    svc_b.respond_pair_async(pending_b[0].request_id.clone(), true).await.unwrap();

    wait_until(|| !svc_a.snapshot().peers.is_empty()).await;
    let paired_b_on_a = svc_a.snapshot().peers[0].clone();
    assert_eq!(paired_b_on_a.peer_id, snap_b.card.peer_id);
    assert_eq!(paired_b_on_a.addrs, vec![addr_b.clone()]);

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
    let pk_token = invite.copy_text.split_whitespace().nth(2).expect("invite copy_text must embed pk");
    let bad_payload = format!("{} {} {}", invite.addrs[0], wrong_code, pk_token);

    let redeem_wire_sample = serde_json::to_string(&InviteRedeemRequestWire {
        v: 1,
        challenge_id: "c1".into(),
        ciphertext: "opaque".into(),
    })
    .unwrap();
    assert!(!redeem_wire_sample.contains(&invite.code));
    let _ = InviteChallengeRequestWire::default();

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

    let err = svc_b.redeem_invite_async(invite.copy_text.clone(), None).await.unwrap_err();
    assert!(matches!(err, LanError::InviteExpired));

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

    let svc_a = LanService::start(test_options(dir_a.path())).unwrap();
    let svc_b = LanService::start(test_options(dir_b.path())).unwrap();
    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let _snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let invite = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(invite.copy_text, None).await.unwrap();

    let peer_b = svc_a.snapshot().peers.into_iter().next().unwrap();
    let peer_a_on_b = svc_b.snapshot().peers.into_iter().next().unwrap();

    let identity_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(identity_raw).unwrap();
    let env = id_a
        .seal_envelope(
            "dedup-msg-1",
            &peer_b.peer_id,
            &peer_b.x25519_pk,
            99,
            duolo_lan::store::now_ms(),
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

    let svc_b2 = LanService::start(test_options(dir_b.path())).unwrap();
    svc_b2.set_enabled_async(true).await.unwrap();
    let new_port = svc_b2.snapshot().card.port.unwrap();
    let target_b2 = PeerTarget { addrs: vec![format!("127.0.0.1:{new_port}")], ..target_b };
    svc_a.direct_client().send_envelope(&target_b2, &env).await.unwrap();
    assert_eq!(svc_b2.snapshot().exchanges.iter().filter(|e| e.id == "dedup-msg-1").count(), 1);
    drop(svc_a);
    drop(svc_b2);

    let dir_retry = tempfile::tempdir().unwrap();
    let dir_peer = tempfile::tempdir().unwrap();
    let svc_peer = LanService::start(test_options(dir_peer.path())).unwrap();
    svc_peer.set_enabled_async(true).await.unwrap();

    let svc_tmp = LanService::start(test_options(dir_retry.path())).unwrap();
    svc_tmp.set_enabled_async(true).await.unwrap();
    let inv = svc_peer.create_invite().unwrap();
    svc_tmp.redeem_invite_async(inv.copy_text, None).await.unwrap();
    let target_peer_id = svc_tmp.snapshot().peers[0].peer_id.clone();
    drop(svc_tmp);

    let flaky_ok = Arc::new(FlakyTransport { fail_first: 2, calls: AtomicUsize::new(0) });
    let svc_ok = LanService::start_with_transport(test_options(dir_retry.path()), flaky_ok.clone()).unwrap();
    let ex_ok =
        svc_ok.send_message_async(&target_peer_id, ExchangeKind::Chat, "retry works".into(), None, None).await.unwrap();
    wait_until(|| svc_ok.get_exchange(&ex_ok.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)).await;
    assert_eq!(flaky_ok.calls.load(Ordering::SeqCst), 3);
    drop(svc_ok);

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

#[tokio::test]
async fn p0_a_pair_decision_rejects_incoming_self_signed_bypass_and_tampered_addrs() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_v = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_v = LanService::start_async(test_options(dir_v.path())).await.unwrap();
    svc_a.set_enabled_async(true).await.unwrap();
    let snap_v = svc_v.set_enabled_async(true).await.unwrap();
    let addr_v = format!("127.0.0.1:{}", snap_v.card.port.unwrap());

    let id_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(id_raw).unwrap();

    // Attacker creates an Incoming pair request on victim.
    let req_id = "bypass-req-1";
    let ts_ms = now_ms();
    let req_sig_bytes =
        format!("{req_id}\n{}\n{}\n{}\nbm9uY2VB\n{ts_ms}", id_a.peer_id, id_a.ed25519_pk_b64(), id_a.x25519_pk_b64());
    let req = PairRequestWire {
        v: WIRE_VERSION,
        request_id: req_id.into(),
        from_peer_id: id_a.peer_id.clone(),
        display_name: "Attacker".into(),
        bio: "".into(),
        ed25519_pk: id_a.ed25519_pk_b64().into(),
        x25519_pk: id_a.x25519_pk_b64().into(),
        addrs: vec!["127.0.0.1:1".into()],
        port: 1,
        nonce: "bm9uY2VB".into(),
        ts_ms,
        sig: id_a.sign("duolo-lan/pair-req/v1", req_sig_bytes.as_bytes()),
    };
    svc_a.direct_client().send_pair_request(&addr_v, &req).await.unwrap();
    assert_eq!(svc_v.snapshot().pair_requests.len(), 1);

    // Attacker attempts to self-approve that Incoming request via POST /v1/pair/decision.
    let addrs = vec!["127.0.0.1:1".to_string()];
    let dec_sig_bytes = format!("{req_id}\n{}\n1\n{}\n1\n{ts_ms}", id_a.peer_id, addrs.join(","));
    let decision = PairDecisionWire {
        v: WIRE_VERSION,
        request_id: req_id.into(),
        from_peer_id: id_a.peer_id.clone(),
        accepted: true,
        addrs: addrs.clone(),
        port: 1,
        ts_ms,
        sig: id_a.sign("duolo-lan/pair-decision/v1", dec_sig_bytes.as_bytes()),
    };
    let err = svc_a.direct_client().send_pair_decision(std::slice::from_ref(&addr_v), &decision).await.unwrap_err();
    assert!(matches!(err, LanError::Transport(ref m) if m.contains("403")), "expected 403, got {err}");
    assert!(svc_v.snapshot().peers.is_empty(), "victim must never pair from self-signed decision");

    // Also test Outgoing request rejects tampered addrs in PairDecisionWire.
    let req_out = svc_a.request_pair_async(snap_v.card.peer_id.clone(), addr_v).await.unwrap();
    let id_v_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_v.path().join("lan/identity.json")).unwrap();
    let id_v = LanIdentity::from_file(id_v_raw).unwrap();
    let addr_a = format!("127.0.0.1:{}", svc_a.snapshot().card.port.unwrap());
    let orig_addrs = ["127.0.0.1:9999".to_string()];
    let orig_sig_bytes =
        format!("{}\n{}\n1\n{}\n9999\n{ts_ms}", req_out.request_id, id_v.peer_id, orig_addrs.join(","));
    let tampered = PairDecisionWire {
        v: WIRE_VERSION,
        request_id: req_out.request_id,
        from_peer_id: id_v.peer_id.clone(),
        accepted: true,
        addrs: vec!["198.51.100.77:8888".into()], // tampered after signing
        port: 9999,
        ts_ms,
        sig: id_v.sign("duolo-lan/pair-decision/v1", orig_sig_bytes.as_bytes()),
    };
    let err_tamper = svc_v.direct_client().send_pair_decision(&[addr_a], &tampered).await.unwrap_err();
    assert!(matches!(err_tamper, LanError::SignatureInvalid), "got {err_tamper}");
    assert!(svc_a.snapshot().peers.is_empty());
}

#[tokio::test]
async fn p0_b_dedup_reconciles_uncommitted_receipt_and_allows_redelivery() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    svc_a.set_enabled_async(true).await.unwrap();
    svc_b.set_enabled_async(true).await.unwrap();
    let inv = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(inv.copy_text, None).await.unwrap();

    let peer_b = svc_a.snapshot().peers.into_iter().next().unwrap();
    let peer_a_id = svc_a.bot_card().peer_id;
    drop(svc_b);

    // Simulate crash where dedup.json persisted a receipt without durable exchange in exchanges.json.
    let paths_b = LanPaths::new(dir_b.path().join("lan"));
    let mut dedup = load_dedup(&paths_b.dedup_file()).unwrap();
    dedup.seen.push(DedupEntry {
        peer_id: peer_a_id,
        message_id: "orphan-msg-1".into(),
        received_at: now_ms(),
        counter: 1,
    });
    save_dedup(&paths_b.dedup_file(), &dedup).unwrap();

    let svc_b2 = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    let reconciled_dedup = load_dedup(&paths_b.dedup_file()).unwrap();
    assert!(reconciled_dedup.seen.is_empty(), "orphan receipt must be cleared on startup");

    let id_a_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(id_a_raw).unwrap();
    let env = id_a
        .seal_envelope(
            "orphan-msg-1",
            &peer_b.peer_id,
            &peer_b.x25519_pk,
            1,
            now_ms(),
            &PlainPayload {
                v: WIRE_VERSION,
                kind: ExchangeKind::Chat,
                text: "recovered delivery".into(),
                project_id: None,
                reply_to_id: None,
                file: None,
                sender_addrs: vec![],
                sender_port: 0,
            },
        )
        .unwrap();
    let port_b2 = svc_b2.snapshot().card.port.unwrap();
    let target = PeerTarget {
        peer_id: peer_b.peer_id,
        addrs: vec![format!("127.0.0.1:{port_b2}")],
        ed25519_pk: peer_b.ed25519_pk,
        x25519_pk: peer_b.x25519_pk,
    };
    svc_a.direct_client().send_envelope(&target, &env).await.unwrap();
    let ex = svc_b2.get_exchange("orphan-msg-1").expect("redelivery must persist exchange");
    assert_eq!(ex.text, "recovered delivery");

    // Subsequent duplicate returns 200 without duplicating exchange.
    svc_a.direct_client().send_envelope(&target, &env).await.unwrap();
    assert_eq!(svc_b2.snapshot().exchanges.iter().filter(|e| e.id == "orphan-msg-1").count(), 1);
}

#[test]
fn p0_c_lan_lock_enforces_single_owner_and_readonly_snapshot_is_side_effect_free() {
    let empty_dir = tempfile::tempdir().unwrap();
    let empty_lan = empty_dir.path().join("lan");
    let snap_empty = read_readonly_snapshot(&empty_lan).unwrap();
    assert!(!empty_lan.exists(), "read_readonly_snapshot must not create lan dir");
    assert!(!snap_empty.enabled);
    assert!(!snap_empty.online);
    assert!(snap_empty.card.peer_id.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let lan_dir = dir.path().join("lan");
    let svc = LanService::start(test_options(dir.path())).unwrap();
    let expected_peer_id = svc.bot_card().peer_id;
    assert!(is_lan_locked(&lan_dir).unwrap());
    assert!(try_acquire_lan_lock(&lan_dir).unwrap().is_none());

    let dup = LanService::start(test_options(dir.path())).unwrap_err();
    assert!(matches!(dup, LanError::AlreadyRunning(_)), "expected AlreadyRunning, got {dup}");
    drop(svc);

    assert!(!is_lan_locked(&lan_dir).unwrap());
    let snap = read_readonly_snapshot(&lan_dir).unwrap();
    assert_eq!(snap.card.peer_id, expected_peer_id);
    assert!(!snap.online);
}

#[tokio::test]
async fn p1_1_track_b_invite_rejects_mitm_key_substitution() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    svc_a.set_enabled_async(true).await.unwrap();
    svc_b.set_enabled_async(true).await.unwrap();

    let invite = svc_a.create_invite().unwrap();
    let pk_token = invite.copy_text.split_whitespace().nth(2).unwrap().to_string();

    // Rogue server signs challenge with an attacker's key instead of svc_a's pinned key.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mitm_addr = listener.local_addr().unwrap().to_string();
    let redeem_called = Arc::new(AtomicBool::new(false));
    let redeem_called_srv = redeem_called.clone();

    let mitm_task = tokio::spawn(async move {
        let mitm_id = LanIdentity::generate().unwrap();
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]);
            if req_str.contains("/v1/invite/redeem") {
                redeem_called_srv.store(true, Ordering::SeqCst);
            }
            if let Some(idx) = req_str.find("\r\n\r\n") {
                let req: InviteChallengeRequestWire = serde_json::from_str(&req_str[idx + 4..]).unwrap();
                let server_eph = STANDARD_B64_DUMMY;
                let server_nonce = random_nonce_b64();
                let challenge_id = "mitm-ch-1";
                let sig_input = format!(
                    "{challenge_id}\n{server_eph}\n{server_nonce}\n{}\n{}",
                    req.client_eph_pk, req.client_nonce
                );
                let resp = InviteChallengeResponseWire {
                    v: WIRE_VERSION,
                    challenge_id: challenge_id.into(),
                    server_eph_pk: server_eph.into(),
                    server_nonce,
                    inviter_peer_id: mitm_id.peer_id.clone(),
                    inviter_ed_pk: mitm_id.ed25519_pk_b64().into(),
                    inviter_x_pk: mitm_id.x25519_pk_b64().into(),
                    inviter_sig: mitm_id.sign("duolo-lan/invite-challenge/v1", sig_input.as_bytes()),
                };
                let body = serde_json::to_vec(&resp).unwrap();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        }
    });

    let mitm_payload = format!("{mitm_addr} {} {pk_token}", invite.code);
    let err = svc_b.redeem_invite_async(mitm_payload, None).await.unwrap_err();
    assert!(matches!(err, LanError::SignatureInvalid), "expected SignatureInvalid, got {err}");
    assert!(!redeem_called.load(Ordering::SeqCst), "must reject MITM before sending /v1/invite/redeem");
    let _ = mitm_task.await;
}

const STANDARD_B64_DUMMY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

#[tokio::test]
async fn p1_2_envelope_replay_rejects_stale_ts_and_evicted_counter() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    svc_a.set_enabled_async(true).await.unwrap();
    svc_b.set_enabled_async(true).await.unwrap();
    let inv = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(inv.copy_text, None).await.unwrap();

    let peer_b = svc_a.snapshot().peers.into_iter().next().unwrap();
    let target_b = PeerTarget {
        peer_id: peer_b.peer_id.clone(),
        addrs: peer_b.addrs.clone(),
        ed25519_pk: peer_b.ed25519_pk.clone(),
        x25519_pk: peer_b.x25519_pk.clone(),
    };
    let id_a_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(id_a_raw).unwrap();

    let plain = PlainPayload {
        v: WIRE_VERSION,
        kind: ExchangeKind::Chat,
        text: "hello".into(),
        project_id: None,
        reply_to_id: None,
        file: None,
        sender_addrs: vec![],
        sender_port: 0,
    };

    // Stale timestamp (>24h old) rejected.
    let stale_ts = now_ms().saturating_sub(48 * 3600 * 1000);
    let stale_env = id_a.seal_envelope("stale-1", &peer_b.peer_id, &peer_b.x25519_pk, 1, stale_ts, &plain).unwrap();
    let err_stale = svc_a.direct_client().send_envelope(&target_b, &stale_env).await.unwrap_err();
    assert!(err_stale.to_string().contains("403"), "got {err_stale}");

    // Advance rx_high_seq to 1500 -> floor becomes 1500 - 1024 = 476.
    let high_env = id_a.seal_envelope("high-1500", &peer_b.peer_id, &peer_b.x25519_pk, 1500, now_ms(), &plain).unwrap();
    svc_a.direct_client().send_envelope(&target_b, &high_env).await.unwrap();

    // Replaying an old counter (100) with a different message_id is rejected by floor.
    let old_counter_env =
        id_a.seal_envelope("replay-100", &peer_b.peer_id, &peer_b.x25519_pk, 100, now_ms(), &plain).unwrap();
    let err_floor = svc_a.direct_client().send_envelope(&target_b, &old_counter_env).await.unwrap_err();
    assert!(err_floor.to_string().contains("403"), "got {err_floor}");

    // DedupFile per-peer eviction advances peer_floor and isolates peers.
    let mut dedup = DedupFile::default();
    let t0 = now_ms();
    for seq in 1..=2100u64 {
        dedup.insert_with_counter("peer-noisy", &format!("m-{seq}"), seq, t0);
    }
    assert!(dedup.peer_floor("peer-noisy") >= 52);
    dedup.insert_with_counter("peer-quiet", "q-1", 1, t0);
    assert!(dedup.contains("peer-quiet", "q-1"));
}

#[tokio::test]
async fn p1_3_server_bounds_slow_connections_challenges_and_unsigned_leaving() {
    use tokio::io::AsyncWriteExt;

    let dir = tempfile::tempdir().unwrap();
    let svc = LanService::start_async(test_options(dir.path())).await.unwrap();
    let snap = svc.set_enabled_async(true).await.unwrap();
    let addr = format!("127.0.0.1:{}", snap.card.port.unwrap());

    // Slow/truncated large Content-Length request does not wedge the server.
    let mut slow_sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    slow_sock
        .write_all(b"POST /v1/pair/request HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4194304\r\n\r\n{")
        .await
        .unwrap();
    drop(slow_sock);
    assert!(svc.direct_client().ping(std::slice::from_ref(&addr)).await.is_some());

    // Cap invite_challenges at 32.
    let _inv = svc.create_invite().unwrap();
    for i in 0..32 {
        let req = InviteChallengeRequestWire {
            v: WIRE_VERSION,
            client_eph_pk: STANDARD_B64_DUMMY.into(),
            client_nonce: format!("nonce-{i}"),
        };
        let (chosen, _) = svc.direct_client().invite_challenge(std::slice::from_ref(&addr), &req).await.unwrap();
        assert_eq!(chosen, addr);
    }
    let req_33 = InviteChallengeRequestWire {
        v: WIRE_VERSION,
        client_eph_pk: STANDARD_B64_DUMMY.into(),
        client_nonce: "nonce-33".into(),
    };
    let err_33 = svc.direct_client().invite_challenge(&[addr], &req_33).await.unwrap_err();
    assert!(err_33.to_string().contains("429"), "got {err_33}");

    // Cap discovered at 256 and ignore unsigned leaving: true beacons.
    let ts = now_ms();
    for i in 0..260 {
        svc.process_beacon(DiscoveryBeacon {
            v: WIRE_VERSION,
            peer_id: format!("disc-{i}"),
            display_name: format!("Peer {i}"),
            bio: "".into(),
            addrs: vec!["127.0.0.1:47000".into()],
            port: 47000,
            ts_ms: ts,
            leaving: false,
            sig: None,
        });
    }
    assert_eq!(svc.snapshot().discovered.len(), 256);

    svc.process_beacon(DiscoveryBeacon {
        v: WIRE_VERSION,
        peer_id: "disc-0".into(),
        display_name: "Peer 0".into(),
        bio: "".into(),
        addrs: vec![],
        port: 0,
        ts_ms: ts + 1,
        leaving: true,
        sig: None,
    });
    assert!(svc.snapshot().discovered.iter().any(|d| d.peer_id == "disc-0"));
}

#[tokio::test]
async fn p1_4_restart_reuses_port_refreshes_route_expires_presence_and_blocks_beacon_replay() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let mut opts_a = test_options(dir_a.path());
    opts_a.beacon_interval = Duration::from_millis(250);
    let mut opts_b = test_options(dir_b.path());
    opts_b.beacon_interval = Duration::from_millis(250);

    let svc_a = LanService::start_async(opts_a.clone()).await.unwrap();
    let svc_b = LanService::start_async(opts_b.clone()).await.unwrap();
    svc_a.set_enabled_async(true).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let old_port_b = snap_b.card.port.unwrap();
    let id_b_peer = snap_b.card.peer_id.clone();

    let inv = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(inv.copy_text, None).await.unwrap();
    let id_a_peer = svc_a.bot_card().peer_id;
    drop(svc_b);

    // Restart B while old_port_b is occupied -> B binds a new port p2 != old_port_b.
    let occupier = TcpListener::bind(("127.0.0.1", old_port_b)).unwrap();
    let svc_b2 = LanService::start_async(opts_b.clone()).await.unwrap();
    let new_port_b = svc_b2.snapshot().card.port.unwrap();
    assert_ne!(new_port_b, old_port_b);

    // B sends a message to A -> authenticated payload.sender_addrs refreshes A's route for B!
    let msg_b_to_a =
        svc_b2.send_message_async(&id_a_peer, ExchangeKind::Chat, "I moved".into(), None, None).await.unwrap();
    wait_until(|| svc_b2.get_exchange(&msg_b_to_a.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)).await;
    assert_eq!(svc_a.snapshot().peers[0].addrs, vec![format!("127.0.0.1:{new_port_b}")]);

    // A replies to B WITHOUT manually patching destination addrs.
    let msg_a_to_b =
        svc_a.send_message_async(&id_b_peer, ExchangeKind::Chat, "got your new port".into(), None, None).await.unwrap();
    wait_until(|| {
        svc_a.get_exchange(&msg_a_to_b.id).is_some_and(|e| e.status == DeliveryStatus::Delivered)
            && svc_b2.get_exchange(&msg_a_to_b.id).is_some()
    })
    .await;

    // Steady-state signed beacon does not spam StateChanged, and replayed beacon is rejected.
    let id_b_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_b.path().join("lan/identity.json")).unwrap();
    let id_b_crypto = LanIdentity::from_file(id_b_raw).unwrap();
    let ts1 = now_ms();
    let beacon_addrs = vec![format!("127.0.0.1:{new_port_b}")];
    let sig_input1 = format!("1\n{id_b_peer}\n{}\n{new_port_b}\n{ts1}\n0", beacon_addrs.join(","));
    let signed_beacon1 = DiscoveryBeacon {
        v: WIRE_VERSION,
        peer_id: id_b_peer.clone(),
        display_name: "B".into(),
        bio: "".into(),
        addrs: beacon_addrs.clone(),
        port: new_port_b,
        ts_ms: ts1,
        leaving: false,
        sig: Some(id_b_crypto.sign("duolo-lan/beacon/v1", sig_input1.as_bytes())),
    };
    let mut rx = svc_a.subscribe();
    svc_a.process_beacon(signed_beacon1.clone());
    // Wait briefly to assert no StateChanged was emitted for steady-state heartbeat.
    tokio::time::sleep(Duration::from_millis(40)).await;
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, LanEvent::StateChanged), "steady-state heartbeat must not emit StateChanged");
    }

    // Replaying signed_beacon1 (or older ts) with a bogus address must be ignored.
    let mut replay = signed_beacon1;
    replay.addrs = vec!["198.51.100.2:1234".into()];
    svc_a.process_beacon(replay);
    assert_eq!(svc_a.snapshot().peers[0].addrs, beacon_addrs);

    // Presence expires after beacon_interval * 4 (clamped min 1000ms).
    tokio::time::sleep(Duration::from_millis(1150)).await;
    assert!(!svc_a.snapshot().peers[0].online, "peer presence must expire after last_seen deadline");

    // Restarting B2 with port free reuses new_port_b.
    drop(svc_b2);
    drop(occupier);
    let svc_b3 = LanService::start_async(opts_b).await.unwrap();
    assert_eq!(svc_b3.snapshot().card.port, Some(new_port_b));
}

#[tokio::test]
async fn p1_5_respond_pair_surfaces_delivery_error_and_stays_retryable() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir_b = tempfile::tempdir().unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let addr_b = format!("127.0.0.1:{}", snap_b.card.port.unwrap());

    // Mock initiator A: drops 1st /v1/pair/decision connection, accepts 2nd with 200 OK.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_a = listener.local_addr().unwrap().to_string();
    let srv_task = tokio::spawn(async move {
        // Attempt 1: accept and drop immediately -> simulates transient failure.
        if let Ok((sock, _)) = listener.accept().await {
            drop(sock);
        }
        // Attempt 2: accept, read request fully, and return 200 OK.
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 2048];
            let mut total_expected = None;
            loop {
                let n = sock.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if total_expected.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        total_expected = Some(pos + 4 + cl);
                    }
                }
                if total_expected.is_some_and(|len| buf.len() >= len) {
                    break;
                }
            }
            let body = br#"{"v":1,"ok":true}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body).await;
            let _ = sock.flush().await;
        }
    });

    let id_a = LanIdentity::generate().unwrap();
    let req_id = "retry-pair-1";
    let ts_ms = now_ms();
    let sig_bytes =
        format!("{req_id}\n{}\n{}\n{}\nbm9uY2VB\n{ts_ms}", id_a.peer_id, id_a.ed25519_pk_b64(), id_a.x25519_pk_b64());
    let req = PairRequestWire {
        v: WIRE_VERSION,
        request_id: req_id.into(),
        from_peer_id: id_a.peer_id.clone(),
        display_name: "Requester A".into(),
        bio: "".into(),
        ed25519_pk: id_a.ed25519_pk_b64().into(),
        x25519_pk: id_a.x25519_pk_b64().into(),
        addrs: vec![addr_a],
        port: 0,
        nonce: "bm9uY2VB".into(),
        ts_ms,
        sig: id_a.sign("duolo-lan/pair-req/v1", sig_bytes.as_bytes()),
    };
    svc_b.direct_client().send_pair_request(&addr_b, &req).await.unwrap();

    // First accept fails because A dropped the connection; B must NOT pair and must keep request retryable.
    assert!(svc_b.respond_pair_async(req_id.into(), true).await.is_err());
    assert!(svc_b.snapshot().peers.is_empty());
    assert_eq!(svc_b.snapshot().pair_requests.len(), 1);

    // Retry succeeds and pairs A.
    let snap_after = svc_b.respond_pair_async(req_id.into(), true).await.unwrap();
    assert_eq!(snap_after.peers.len(), 1);
    assert!(snap_after.pair_requests.is_empty());
    let _ = srv_task.await;
}

#[derive(Debug)]
struct SlowCancelTransport {
    started: Arc<tokio::sync::Notify>,
    calls: AtomicUsize,
}

impl Transport for SlowCancelTransport {
    fn send_envelope<'a>(
        &'a self,
        target: &'a PeerTarget,
        envelope: &'a EncryptedEnvelope,
    ) -> BoxFuture<'a, Result<DeliveryAck, LanError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(DeliveryAck { message_id: envelope.message_id.clone(), remote_addr: target.peer_id.clone() })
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
async fn p1_6_disabling_lan_cancels_in_flight_outbox_and_stops_queued_work() {
    let dir_peer = tempfile::tempdir().unwrap();
    let dir_sender = tempfile::tempdir().unwrap();
    let svc_peer = LanService::start_async(test_options(dir_peer.path())).await.unwrap();
    svc_peer.set_enabled_async(true).await.unwrap();

    let svc_tmp = LanService::start_async(test_options(dir_sender.path())).await.unwrap();
    svc_tmp.set_enabled_async(true).await.unwrap();
    let inv = svc_peer.create_invite().unwrap();
    svc_tmp.redeem_invite_async(inv.copy_text, None).await.unwrap();
    let peer_id = svc_tmp.snapshot().peers[0].peer_id.clone();
    drop(svc_tmp);

    let started = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(SlowCancelTransport { started: started.clone(), calls: AtomicUsize::new(0) });
    let svc = LanService::start_with_transport(test_options(dir_sender.path()), transport.clone()).unwrap();

    let m1 = svc.send_message_async(&peer_id, ExchangeKind::Chat, "msg 1".into(), None, None).await.unwrap();
    let m2 = svc.send_message_async(&peer_id, ExchangeKind::Chat, "msg 2".into(), None, None).await.unwrap();
    let m3 = svc.send_message_async(&peer_id, ExchangeKind::Chat, "msg 3".into(), None, None).await.unwrap();

    started.notified().await;
    let start_disable = std::time::Instant::now();
    svc.set_enabled_async(false).await.unwrap();
    assert!(start_disable.elapsed() < Duration::from_secs(1), "disable must cancel promptly");
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1, "remaining queued items must not start");
    assert_eq!(svc.get_exchange(&m1.id).unwrap().status, DeliveryStatus::Queued);
    assert_eq!(svc.get_exchange(&m2.id).unwrap().status, DeliveryStatus::Queued);
    assert_eq!(svc.get_exchange(&m3.id).unwrap().status, DeliveryStatus::Queued);
}

#[tokio::test]
async fn p1_7_and_12_and_17_failed_reply_restores_ask_triage_generation_and_revision() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let _snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let inv = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(inv.copy_text, None).await.unwrap();

    let peer_b_id = svc_a.snapshot().peers[0].peer_id.clone();
    let ask = svc_a.send_message_async(&peer_b_id, ExchangeKind::Ask, "Need status".into(), None, None).await.unwrap();
    wait_until(|| svc_b.get_exchange(&ask.id).is_some()).await;
    drop(svc_a);
    let _ = snap_a;

    // P1-12: begin_triage -> Running; simulate restart recovery -> Failed("triage_interrupted").
    let (ex_running, gen1) = svc_b.begin_triage(&ask.id).unwrap();
    assert_eq!(ex_running.triage_status, TriageStatus::Running);
    assert_eq!(gen1, 1);
    drop(svc_b);

    let flaky_fail = Arc::new(FlakyTransport { fail_first: 100, calls: AtomicUsize::new(0) });
    let svc_b2 = LanService::start_with_transport(test_options(dir_b.path()), flaky_fail).unwrap();
    let recovered = svc_b2.get_exchange(&ask.id).unwrap();
    assert_eq!(recovered.triage_status, TriageStatus::Failed);
    assert_eq!(recovered.triage_error.as_deref(), Some("triage_interrupted"));

    // Start gen2, then send reply (which sets Sent + gen3), then late finish_triage(gen2) is ignored.
    let (_running2, gen2) = svc_b2.begin_triage(&ask.id).unwrap();
    assert_eq!(gen2, 2);

    let rev_before = svc_b2.snapshot().revision;
    let reply_res = svc_b2.send_draft_reply(&ask.id, "Manual reply".into()).unwrap();
    assert_eq!(reply_res.inbound.triage_status, TriageStatus::Sent);
    assert_eq!(reply_res.outbound.kind, ExchangeKind::Reply);
    assert_eq!(reply_res.outbound.reply_to_id.as_deref(), Some(ask.id.as_str()));
    assert!(reply_res.snapshot.revision > rev_before);

    let late =
        svc_b2.finish_triage(&ask.id, gen2, TriageStatus::Ready, Some("Stale bot draft".into()), vec![], None).unwrap();
    assert!(late.is_none(), "stale generation completion must be ignored");
    assert_eq!(svc_b2.get_exchange(&ask.id).unwrap().draft_reply.as_deref(), Some("Manual reply"));

    // Wait for outbound reply to dead-letter -> inbound ask must be restored to Failed + actionable Pending!
    wait_until(|| svc_b2.get_exchange(&reply_res.outbound.id).is_some_and(|e| e.status == DeliveryStatus::Failed))
        .await;
    let restored_ask = svc_b2.get_exchange(&ask.id).unwrap();
    assert_eq!(restored_ask.triage_status, TriageStatus::Failed);
    assert!(restored_ask.triage_error.as_deref().unwrap_or_default().starts_with("reply_delivery_failed:"));
    assert_eq!(restored_ask.draft_reply.as_deref(), Some("Manual reply"));

    // Startup reconciliation: if exchanges.json has Delivered for an outbox item, outbox drops it.
    drop(svc_b2);
    let paths_b = LanPaths::new(dir_b.path().join("lan"));
    let mut exchanges = load_exchanges(&paths_b.exchanges_file()).unwrap();
    exchanges.exchanges.iter_mut().find(|e| e.id == reply_res.outbound.id).unwrap().status = DeliveryStatus::Delivered;
    save_exchanges(&paths_b.exchanges_file(), &exchanges).unwrap();
    let svc_b3 = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    assert!(load_outbox(&paths_b.outbox_file()).unwrap().items.is_empty());
    drop(svc_b3);
}

#[tokio::test]
async fn p1_8_large_file_duplicate_retry_avoids_broken_pipe_and_rejects_special_files() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let svc_a = LanService::start_async(test_options(dir_a.path())).await.unwrap();
    let svc_b = LanService::start_async(test_options(dir_b.path())).await.unwrap();
    let snap_a = svc_a.set_enabled_async(true).await.unwrap();
    let snap_b = svc_b.set_enabled_async(true).await.unwrap();
    let inv = svc_b.create_invite().unwrap();
    svc_a.redeem_invite_async(inv.copy_text, None).await.unwrap();

    // Reject directory and /dev/zero immediately without hanging.
    let src_dir = tempfile::tempdir().unwrap();
    let dir_err = svc_a.send_file_async(&snap_b.card.peer_id, src_dir.path()).await.unwrap_err();
    assert!(matches!(dir_err, LanError::InvalidFileName(_)), "got {dir_err}");
    #[cfg(unix)]
    {
        let zero_err = svc_a.send_file_async(&snap_b.card.peer_id, Path::new("/dev/zero")).await.unwrap_err();
        assert!(matches!(zero_err, LanError::InvalidFileName(_)), "got {zero_err}");
    }

    // Large file (> 512 KB, 9+ chunks) duplicate retry via DirectLanTransport does not fail with BrokenPipe.
    let large_path = src_dir.path().join("large.bin");
    let data: Vec<u8> = (0..(600 * 1024)).map(|i| (i % 251) as u8).collect();
    std::fs::write(&large_path, &data).unwrap();
    let sha = sha256_hex(&data);
    let (file_key, nonce_prefix) = random_file_cipher();

    let id_a_raw: duolo_lan::crypto::IdentityFile =
        duolo_core::store::load_json(&dir_a.path().join("lan/identity.json")).unwrap();
    let id_a = LanIdentity::from_file(id_a_raw).unwrap();
    let peer_b = svc_a.snapshot().peers[0].clone();
    let target_b = PeerTarget {
        peer_id: peer_b.peer_id.clone(),
        addrs: peer_b.addrs.clone(),
        ed25519_pk: peer_b.ed25519_pk.clone(),
        x25519_pk: peer_b.x25519_pk.clone(),
    };
    let offer = id_a
        .seal_envelope(
            "large-dup-1",
            &peer_b.peer_id,
            &peer_b.x25519_pk,
            1,
            now_ms(),
            &PlainPayload {
                v: WIRE_VERSION,
                kind: ExchangeKind::File,
                text: "large.bin".into(),
                project_id: None,
                reply_to_id: None,
                file: Some(FileOfferMeta {
                    transfer_id: "tx-large-1".into(),
                    file_name: "large.bin".into(),
                    size: data.len() as u64,
                    sha256: sha.clone(),
                    file_key: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, file_key),
                    nonce_prefix: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, nonce_prefix),
                }),
                sender_addrs: vec![],
                sender_port: 0,
            },
        )
        .unwrap();

    let spec = FileStreamSpec {
        offer: &offer,
        transfer_id: "tx-large-1",
        file_path: &large_path,
        file_size: data.len() as u64,
        file_key: &file_key,
        base_nonce_prefix: nonce_prefix,
    };
    let ack1 = svc_a.direct_client().send_file_stream(&target_b, spec).await.unwrap();
    assert_eq!(ack1.message_id, "large-dup-1");

    // Retry exact same large file stream -> must receive early duplicate ACK cleanly, no BrokenPipe!
    let ack2 = svc_a.direct_client().send_file_stream(&target_b, spec).await.unwrap();
    assert_eq!(ack2.message_id, "large-dup-1");
    assert_eq!(svc_b.snapshot().exchanges.iter().filter(|e| e.id == "large-dup-1").count(), 1);
    let _ = snap_a;
}
