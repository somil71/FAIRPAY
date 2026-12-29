use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use fairpay_core::{
    allocate_from_bps, ArtifactVerifier, BucketStatus, Clock, ConcurrentCoordinator, CoreError,
    DisputeConfig, EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft,
    Money, NegotiationSession, NegotiationStatus, SettlementAdapter, Sha256ArtifactVerifier,
    TimestampSecs, VerificationMethod, VerificationReport, VerificationRequest,
    DEFAULT_REVIEW_WINDOW_SECS,
};

// ============================================================================
// Self-Contained Opaque-Box Helpers & Pure-Std SHA-256 (FIPS 180-4)
// ============================================================================

const HASH_ABC: [u8; 32] = [
    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
    0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
];

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        let vals = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(vals[i]);
        }
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn make_draft(
    title: &str,
    amount: Money,
    deadline_secs: TimestampSecs,
    review_window_secs: u64,
    verification_method: VerificationMethod,
    expected_artifact_hash: Option<[u8; 32]>,
) -> MilestoneDraft {
    MilestoneDraft {
        title: title.to_string(),
        deliverable_spec: format!("Spec for {title}"),
        acceptance_criteria: format!("Acceptance criteria for {title}"),
        deadline_secs,
        review_window_secs,
        allocated_amount: amount,
        verification_method,
        expected_artifact_hash,
    }
}

fn default_dispute_cfg(bond_amount: Money) -> DisputeConfig {
    DisputeConfig {
        bond_amount,
        evidence_window_secs: 86_400,
        arbitration_window_secs: 259_200,
        signature_window_secs: 86_400,
        abandonment_grace_secs: 172_800,
    }
}

fn assert_vault_invariants(vault: &EscrowVault) {
    vault
        .verify_conservation()
        .expect("vault conservation invariant must hold");
    assert_eq!(
        vault.total_locked()
            + vault.total_dispute_hold()
            + vault.total_released()
            + vault.total_refunded(),
        vault.total_deposited(),
        "containers must sum to total_deposited"
    );
    if vault.receipts_len() > 0 {
        assert!(
            vault.verify_receipt_chain(),
            "hash-chained receipts must verify cleanly"
        );
    }
}

#[derive(Default)]
struct SpySettlementAdapter {
    deposits: Mutex<Vec<(String, String, Money)>>,
    payouts: Mutex<Vec<(String, String, Money, String)>>,
    refunds: Mutex<Vec<(String, String, Money, String)>>,
    seq: Mutex<u64>,
}

impl SpySettlementAdapter {
    fn new() -> Self {
        Self::default()
    }

    fn next_id(&self, prefix: &str) -> String {
        let mut s = self.seq.lock().unwrap();
        *s += 1;
        format!("{prefix}-{}", *s)
    }

    fn sum_deposits(&self) -> Money {
        self.deposits.lock().unwrap().iter().map(|d| d.2).sum()
    }

    fn sum_payouts(&self) -> Money {
        self.payouts.lock().unwrap().iter().map(|p| p.2).sum()
    }

    fn sum_refunds(&self) -> Money {
        self.refunds.lock().unwrap().iter().map(|r| r.2).sum()
    }
}

impl SettlementAdapter for SpySettlementAdapter {
    fn record_deposit(
        &self,
        project_id: &str,
        from: &str,
        amount: Money,
    ) -> Result<String, CoreError> {
        self.deposits
            .lock()
            .unwrap()
            .push((project_id.to_string(), from.to_string(), amount));
        Ok(self.next_id("dep"))
    }

    fn record_payout(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.payouts.lock().unwrap().push((
            project_id.to_string(),
            to.to_string(),
            amount,
            reason.to_string(),
        ));
        Ok(self.next_id("pay"))
    }

    fn record_refund(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.refunds.lock().unwrap().push((
            project_id.to_string(),
            to.to_string(),
            amount,
            reason.to_string(),
        ));
        Ok(self.next_id("ref"))
    }
}

struct ContentionTestVerifier {
    slow_project_id: String,
    delay: Duration,
}

impl ArtifactVerifier for ContentionTestVerifier {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError> {
        if project_id == self.slow_project_id {
            std::thread::sleep(self.delay);
        }
        Sha256ArtifactVerifier.verify(
            project_id,
            milestone_index,
            deliverable_bytes,
            expected_hash,
        )
    }
}

fn demo_binary_path() -> PathBuf {
    static BUILD_ONCE: Once = Once::new();

    let exe_name = if cfg!(windows) {
        "fairpay-demo.exe"
    } else {
        "fairpay-demo"
    };

    if let Ok(curr_exe) = std::env::current_exe() {
        if let Some(target_debug_dir) = curr_exe.parent().and_then(|p| p.parent()) {
            let candidate = target_debug_dir.join(exe_name);
            if candidate.exists() {
                return candidate;
            }
        }
    }

    let core_manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("core-engine")
        .join("Cargo.toml");

    BUILD_ONCE.call_once(|| {
        let status = Command::new("cargo")
            .args([
                "build",
                "--quiet",
                "--manifest-path",
                core_manifest.to_str().expect("valid utf-8 manifest path"),
                "--bin",
                "fairpay-demo",
            ])
            .status()
            .expect("failed to invoke cargo build for fairpay-demo");
        assert!(status.success(), "building fairpay-demo must succeed");
    });

    if let Ok(curr_exe) = std::env::current_exe() {
        if let Some(target_debug_dir) = curr_exe.parent().and_then(|p| p.parent()) {
            let candidate = target_debug_dir.join(exe_name);
            if candidate.exists() {
                return candidate;
            }
        }
    }

    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("core-engine")
        .join("target")
        .join("debug")
        .join(exe_name)
}

// ============================================================================
// Tier 4: Real-World Multi-Project E2E Workloads (S1 - S6)
// ============================================================================

#[test]
fn workload_s1_fixed_price_webapp_delivery_full_upfront() {
    let clock = Arc::new(ManualClock::new(1_700_000_000));
    let spy = Arc::new(SpySettlementAdapter::new());

    // 1. Initial client proposal (500_000 across 2 milestones)
    let init_ms = vec![
        make_draft(
            "Initial-M0",
            250_000,
            1_700_100_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "Initial-M1",
            250_000,
            1_700_200_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = NegotiationSession::propose(
        "s1-neg",
        "acme-client",
        "dev-alice",
        "acme-client",
        "USD",
        FundingMode::FullUpfront,
        init_ms,
        4,
        3_600,
        clock.now(),
    )
    .unwrap();

    // 2. Developer counters at +300s with 3 milestones summing to 600_005 via allocate_from_bps
    clock.advance(300);
    let splits = allocate_from_bps(600_005, &[3_000, 3_500, 3_500]).unwrap();
    assert_eq!(splits.iter().sum::<Money>(), 600_005);

    let api_bytes = b"s1-api-v1";
    let ui_bytes = b"s1-ui-v1";
    let counter_ms = vec![
        make_draft(
            "Architecture & Auth",
            splits[0],
            1_700_100_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "API & Escrow Integration",
            splits[1],
            1_700_200_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(sha256_bytes(api_bytes)),
        ),
        make_draft(
            "UI & Deployment Bundle",
            splits[2],
            1_700_300_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(sha256_bytes(ui_bytes)),
        ),
    ];
    let agreed_hash = session
        .counter(
            "dev-alice",
            FundingMode::FullUpfront,
            counter_ms,
            3_600,
            clock.now(),
        )
        .unwrap();

    // 3. Client accepts & funds vault in full
    clock.advance(300);
    session
        .accept("acme-client", agreed_hash, clock.now())
        .unwrap();
    assert_eq!(session.status(), NegotiationStatus::Agreed);

    let mut vault = EscrowVault::create_from_agreed(
        "s1-webapp",
        &mut session,
        600_005,
        clock.now(),
        spy.as_ref(),
    )
    .unwrap();
    assert_eq!(session.status(), NegotiationStatus::Locked);
    assert_vault_invariants(&vault);

    // 4. M0: start -> clawback blocked -> submit -> approve & release
    clock.advance(1_000);
    vault.start_milestone(0, "dev-alice", clock.now()).unwrap();
    assert!(matches!(
        vault.cancel_unstarted_project("acme-client", clock.now(), spy.as_ref()),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));
    clock.advance(1_000);
    vault
        .submit_deliverable(0, "dev-alice", [1u8; 32], clock.now())
        .unwrap();
    clock.advance(500);
    let m0_paid = vault
        .approve_and_release(0, "acme-client", clock.now(), spy.as_ref())
        .unwrap();
    assert_eq!(m0_paid, splits[0]);
    assert_vault_invariants(&vault);

    // 5. Start M1 and M2, register vault in ConcurrentCoordinator, and verify concurrently
    vault.start_milestone(1, "dev-alice", clock.now()).unwrap();
    vault.start_milestone(2, "dev-alice", clock.now()).unwrap();

    let coord = ConcurrentCoordinator::new(spy.clone(), clock.clone());
    coord.register_project(vault).unwrap();

    let outs = coord.verify_batch_concurrent(
        vec![
            VerificationRequest {
                project_id: "s1-webapp".to_string(),
                milestone_index: 1,
                caller_id: "dev-alice".to_string(),
                deliverable_bytes: api_bytes.to_vec(),
                expected_hash: Some(sha256_bytes(api_bytes)),
                auto_release_on_verify: true,
            },
            VerificationRequest {
                project_id: "s1-webapp".to_string(),
                milestone_index: 2,
                caller_id: "dev-alice".to_string(),
                deliverable_bytes: ui_bytes.to_vec(),
                expected_hash: Some(sha256_bytes(ui_bytes)),
                auto_release_on_verify: true,
            },
        ],
        Arc::new(Sha256ArtifactVerifier),
    );

    assert_eq!(outs.len(), 2);
    for res in outs {
        let out = res.expect("concurrent verification should pass");
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
    }

    assert_eq!(
        coord.get_project_snapshot("s1-webapp").unwrap(),
        (600_005, 0, 0, 600_005, 0)
    );
    assert_eq!(spy.sum_deposits(), 600_005);
    assert_eq!(spy.sum_payouts(), 600_005);
    assert_eq!(spy.sum_refunds(), 0);
}

#[test]
fn workload_s2_milestone_gated_stalled_client_and_partial_dispute() {
    let clock = ManualClock::new(2_000_000);
    let spy = SpySettlementAdapter::new();
    let cfg = default_dispute_cfg(20_000);

    let ms = vec![
        make_draft(
            "Mobile-M0",
            100_000,
            2_500_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "Mobile-M1",
            200_000,
            3_000_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "Mobile-M2",
            150_000,
            3_500_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = NegotiationSession::propose(
        "s2-neg",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::MilestoneGated,
        ms,
        3,
        3_600,
        clock.now(),
    )
    .unwrap();
    let h = session.current_terms_hash();
    session.accept("dev", h, clock.now()).unwrap();

    let mut vault =
        EscrowVault::create_from_agreed("s2-mobile", &mut session, 100_000, clock.now(), &spy)
            .unwrap();
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert!(matches!(
        vault.start_milestone(1, "dev", clock.now()),
        Err(CoreError::UnfundedMilestone(1)) | Err(CoreError::InvalidState { .. })
    ));

    // M0: stalled client -> 48h auto-release
    vault.start_milestone(0, "dev", clock.now()).unwrap();
    clock.advance(500);
    vault
        .submit_deliverable(0, "dev", HASH_ABC, clock.now())
        .unwrap();
    clock.advance(DEFAULT_REVIEW_WINDOW_SECS);
    let m0_rel = vault.auto_release_expired(0, clock.now(), &spy).unwrap();
    assert_eq!(m0_rel, 100_000);
    assert_vault_invariants(&vault);

    // M1: funded, submitted, partial dispute (25% disputed, 75% immediate release)
    vault
        .fund_milestone(1, 200_000, "client", clock.now(), &spy)
        .unwrap();
    vault.start_milestone(1, "dev", clock.now()).unwrap();
    clock.advance(500);
    vault
        .submit_deliverable(1, "dev", sha256_bytes(b"s2-m1"), clock.now())
        .unwrap();
    let (undisp, held) = vault
        .raise_dispute(
            1,
            "client",
            2_500,
            cfg.bond_amount,
            "arb-1",
            &cfg,
            clock.now(),
            &spy,
        )
        .unwrap();
    assert_eq!((undisp, held), (150_000, 50_000));

    vault
        .submit_evidence(1, "client", sha256_bytes(b"ev-client"), clock.now() + 10)
        .unwrap();
    vault
        .submit_evidence(1, "dev", sha256_bytes(b"ev-dev"), clock.now() + 20)
        .unwrap();
    clock.advance(1_000);
    vault.submit_ruling(1, "arb-1", 4_000, clock.now()).unwrap();

    let (d1, c1) = vault
        .acknowledge_or_finalize_ruling(1, "dev", clock.now() + 10, &spy)
        .unwrap();
    let (d2, c2) = if vault.bucket_status(1).unwrap() != BucketStatus::Settled {
        vault
            .acknowledge_or_finalize_ruling(1, "client", clock.now() + 20, &spy)
            .unwrap()
    } else {
        (0, 0)
    };
    assert!(d1 + d2 >= 20_000);
    assert!(c1 + c2 >= 30_000);
    assert_vault_invariants(&vault);

    // M2: funded, completed, approved
    vault
        .fund_milestone(2, 150_000, "client", clock.now(), &spy)
        .unwrap();
    vault.start_milestone(2, "dev", clock.now()).unwrap();
    vault
        .submit_deliverable(2, "dev", sha256_bytes(b"s2-m2"), clock.now() + 100)
        .unwrap();
    let m2_rel = vault
        .approve_and_release(2, "client", clock.now() + 200, &spy)
        .unwrap();
    assert_eq!(m2_rel, 150_000);

    assert!(vault.total_deposited() >= 450_000);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert!(vault.total_released() >= 420_000);
    assert!(vault.total_refunded() >= 30_000);
    assert_vault_invariants(&vault);
}

#[test]
fn workload_s3_full_lifecycle_escalation_permissionless_finalize_and_receipt_chain() {
    let clock = ManualClock::new(10_000);
    let spy = SpySettlementAdapter::new();
    let cfg = default_dispute_cfg(10_000);

    // 1. Multi-round counter-offer negotiation
    let s0 = allocate_from_bps(400_000, &[2_500, 2_500, 2_500, 2_500]).unwrap();
    let ms0: Vec<MilestoneDraft> = s0
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            make_draft(
                &format!("S3-M{i}"),
                a,
                100_000 + (i as u64) * 50_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            )
        })
        .collect();
    let mut sess = NegotiationSession::propose(
        "s3-neg",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms0,
        5,
        7_200,
        clock.now(),
    )
    .unwrap();

    let s1 = allocate_from_bps(400_000, &[3_000, 3_000, 2_000, 2_000]).unwrap();
    let ms1: Vec<MilestoneDraft> = s1
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            make_draft(
                &format!("S3-M{i}"),
                a,
                100_000 + (i as u64) * 50_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            )
        })
        .collect();
    sess.counter(
        "dev",
        FundingMode::FullUpfront,
        ms1,
        7_200,
        clock.now() + 100,
    )
    .unwrap();

    let s2 = allocate_from_bps(400_000, &[3_000, 3_000, 1_500, 2_500]).unwrap();
    assert_eq!(s2, vec![120_000, 120_000, 60_000, 100_000]);
    let m2_deadline = 200_000;
    let ms2 = vec![
        make_draft(
            "S3-M0",
            s2[0],
            100_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "S3-M1",
            s2[1],
            150_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "S3-M2",
            s2[2],
            m2_deadline,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "S3-M3",
            s2[3],
            500_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let h_final = sess
        .counter(
            "client",
            FundingMode::FullUpfront,
            ms2,
            7_200,
            clock.now() + 200,
        )
        .unwrap();
    sess.accept("dev", h_final, clock.now() + 300).unwrap();

    // 2. FullUpfront funding
    clock.set(20_000);
    let mut vault =
        EscrowVault::create_from_agreed("s3-lifecycle", &mut sess, 400_000, clock.now(), &spy)
            .unwrap();
    assert_eq!(sess.status(), NegotiationStatus::Locked);

    // 3. M0 happy payout (120_000)
    vault.start_milestone(0, "dev", clock.now() + 10).unwrap();
    vault
        .submit_deliverable(0, "dev", HASH_ABC, clock.now() + 20)
        .unwrap();
    assert_eq!(
        vault
            .approve_and_release(0, "client", clock.now() + 30, &spy)
            .unwrap(),
        120_000
    );

    // 4. M1 partial dispute -> arbitrator timeout escalation -> permissionless finalize
    vault.start_milestone(1, "dev", clock.now() + 40).unwrap();
    vault
        .submit_deliverable(1, "dev", sha256_bytes(b"s3-m1"), clock.now() + 50)
        .unwrap();
    let t_disp = clock.now() + 60;
    let (undisp, held) = vault
        .raise_dispute(
            1,
            "client",
            5_000,
            cfg.bond_amount,
            "arb-primary",
            &cfg,
            t_disp,
            &spy,
        )
        .unwrap();
    assert_eq!((undisp, held), (60_000, 60_000));

    vault
        .submit_evidence(1, "client", sha256_bytes(b"c-ev"), t_disp + 100)
        .unwrap();
    vault
        .submit_evidence(1, "dev", sha256_bytes(b"d-ev"), t_disp + 200)
        .unwrap();

    clock.set(t_disp + cfg.arbitration_window_secs + 1);
    vault
        .escalate_arbitrator_timeout(1, "dev", "arb-fallback", clock.now())
        .unwrap();
    assert!(matches!(
        vault.submit_ruling(1, "arb-primary", 5_000, clock.now()),
        Err(CoreError::Unauthorized(_)) | Err(CoreError::InvalidState { .. })
    ));

    let t_rule = clock.now() + 10;
    vault
        .submit_ruling(1, "arb-fallback", 7_000, t_rule)
        .unwrap();
    clock.set(t_rule + cfg.signature_window_secs + 1);
    let (d_award, c_ref) = vault
        .acknowledge_or_finalize_ruling(1, "keeper-bot", clock.now(), &spy)
        .unwrap();
    assert!(d_award >= 42_000);
    assert!(c_ref >= 18_000);

    // 5. M2 developer abandonment refund (60_000)
    vault.start_milestone(2, "dev", clock.now()).unwrap();
    // Advance past m2_deadline, still inside abandonment_grace_secs -> rejected
    clock.set(m2_deadline + cfg.abandonment_grace_secs - 10);
    assert!(matches!(
        vault.claim_abandonment_refund(2, "client", cfg.abandonment_grace_secs, clock.now(), &spy),
        Err(CoreError::DeadlineNotReached { .. })
    ));
    clock.set(m2_deadline + cfg.abandonment_grace_secs + 1);
    let aband_ref = vault
        .claim_abandonment_refund(2, "client", cfg.abandonment_grace_secs, clock.now(), &spy)
        .unwrap();
    assert_eq!(aband_ref, 60_000);

    // 6. M3 mutual cancel (100_000 -> 30_000 dev / 70_000 client)
    vault.start_milestone(3, "dev", clock.now()).unwrap();
    assert!(matches!(
        vault.cancel_unstarted_project("client", clock.now(), &spy),
        Err(CoreError::ImproperWithdrawalBlocked(_)) | Err(CoreError::InvalidState { .. })
    ));
    vault
        .propose_mutual_cancel(3, "client", 3_000, clock.now())
        .unwrap();
    let (m3_dev, m3_cli) = vault
        .accept_mutual_cancel(3, "dev", clock.now() + 10, &spy)
        .unwrap();
    assert_eq!((m3_dev, m3_cli), (30_000, 70_000));

    assert_vault_invariants(&vault);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert!(vault.total_released() >= 252_000);
    assert!(vault.total_refunded() >= 148_000);

    for i in 0..4 {
        let st = vault.bucket_status(i).unwrap();
        assert!(
            matches!(
                st,
                BucketStatus::Released | BucketStatus::Settled | BucketStatus::Refunded
            ),
            "bucket {i} must be terminal, got {st:?}"
        );
    }
}

#[test]
fn workload_s4_twelve_plus_concurrent_projects_non_blocking_isolation() {
    let clock = Arc::new(ManualClock::new(100_000));
    let spy = Arc::new(SpySettlementAdapter::new());
    let coord = ConcurrentCoordinator::new(spy.clone(), clock.clone());
    let cfg = default_dispute_cfg(10_000);

    let mut requests = Vec::new();
    let mut budgets = Vec::new();

    for i in 1..=13usize {
        let pid = format!("proj-{i:02}");
        let budget: Money = 100_000 + (i as Money) * 10_000;
        budgets.push(budget);

        let deliverable_str = format!("deliverable-project-{i}-valid");
        let expected_hash = sha256_bytes(deliverable_str.as_bytes());
        let ms = vec![make_draft(
            "Deliverable",
            budget,
            500_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(expected_hash),
        )];
        let mut sess = NegotiationSession::propose(
            format!("s4-neg-{i:02}"),
            format!("client-{i}"),
            format!("dev-{i}"),
            format!("client-{i}"),
            "USD",
            FundingMode::FullUpfront,
            ms,
            3,
            3_600,
            clock.now(),
        )
        .unwrap();
        let h = sess.current_terms_hash();
        sess.accept(&format!("dev-{i}"), h, clock.now())
            .unwrap();

        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, budget, clock.now(), spy.as_ref())
                .unwrap();
        vault
            .start_milestone(0, &format!("dev-{i}"), clock.now() + 10)
            .unwrap();

        if i == 3 {
            vault
                .submit_deliverable(0, "dev-3", expected_hash, clock.now() + 20)
                .unwrap();
            let (undisp, held) = vault
                .raise_dispute(
                    0,
                    "client-3",
                    4_000,
                    cfg.bond_amount,
                    "arb-3",
                    &cfg,
                    clock.now() + 30,
                    spy.as_ref(),
                )
                .unwrap();
            assert_eq!((undisp, held), (78_000, 52_000));
        }

        coord.register_project(vault).unwrap();

        let bytes = if i == 2 {
            b"CORRUPTED_BYTES".to_vec()
        } else {
            deliverable_str.into_bytes()
        };

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: format!("dev-{i}"),
            deliverable_bytes: bytes,
            expected_hash: Some(expected_hash),
            auto_release_on_verify: true,
        });
    }

    let verifier = Arc::new(ContentionTestVerifier {
        slow_project_id: "proj-01".to_string(),
        delay: Duration::from_millis(300),
    });

    let started = Instant::now();
    let outcomes = coord.verify_batch_concurrent(requests, verifier);
    let total_wall = started.elapsed();

    assert_eq!(outcomes.len(), 13);
    assert!(
        total_wall < Duration::from_secs(2),
        "total wall time {:?} indicates blocking",
        total_wall
    );

    // Project 1: slow verifier succeeded cleanly
    let o1 = outcomes[0].as_ref().unwrap();
    assert!(o1.passed);
    assert_eq!(o1.new_status, BucketStatus::Released);
    assert_eq!(o1.released_amount, budgets[0]);
    assert!(o1.elapsed_micros >= 280_000);

    // Project 2: tampered deliverable failed verification, zero released
    match &outcomes[1] {
        Ok(o) => {
            assert!(!o.passed);
            assert_eq!(o.released_amount, 0);
        }
        Err(CoreError::VerificationFailed(_)) => {}
        Err(other) => panic!("unexpected error for proj-02: {other:?}"),
    }
    assert_eq!(
        coord.get_project_snapshot("proj-02").unwrap(),
        (120_000, 120_000, 0, 0, 0)
    );

    // Project 3: disputed project protected against concurrent release
    assert!(
        matches!(
            outcomes[2],
            Err(CoreError::InvalidState { .. }) | Err(CoreError::DisputeAlreadyOpen(0))
        ) || matches!(&outcomes[2], Ok(o) if !o.passed && o.released_amount == 0)
    );
    let (dep3, lock3, hold3, rel3, ref3) = coord.get_project_snapshot("proj-03").unwrap();
    assert_eq!(rel3, 78_000);
    assert!(hold3 >= 52_000);
    assert_eq!(lock3, 0);
    assert_eq!(ref3, 0);
    assert_eq!(lock3 + hold3 + rel3 + ref3, dep3);

    // Projects 4..=13 (10 projects): non-blocking completions with exact budgets
    let mut expected_total_payouts: Money = budgets[0] + 78_000;
    for i in 4..=13usize {
        let idx = i - 1;
        let out = outcomes[idx]
            .as_ref()
            .unwrap_or_else(|e| panic!("proj-{i:02} failed unexpectedly: {e:?}"));
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
        assert_eq!(out.released_amount, budgets[idx]);
        assert!(
            out.elapsed_micros < 100_000,
            "proj-{i:02} elapsed_micros {} >= 100_000 (blocked by proj-01)",
            out.elapsed_micros
        );
        assert_eq!(
            coord.get_project_snapshot(&format!("proj-{i:02}")).unwrap(),
            (budgets[idx], 0, 0, budgets[idx], 0)
        );
        expected_total_payouts += budgets[idx];
    }

    assert_eq!(spy.sum_payouts(), expected_total_payouts);
}

#[test]
fn workload_s5_agency_portfolio_prework_cancel_bps_dust_zero_and_receipt_audit() {
    let clock = Arc::new(ManualClock::new(50_000));
    let spy = Arc::new(SpySettlementAdapter::new());

    // Project A: Prime budget 999_983 split across 5 milestones
    let splits = allocate_from_bps(999_983, &[1_700, 2_300, 1_900, 2_100, 2_000]).unwrap();
    assert_eq!(splits.iter().sum::<Money>(), 999_983);
    let m4_bytes = b"agency-a-m4-final";
    let ms_a: Vec<MilestoneDraft> = splits
        .iter()
        .enumerate()
        .map(|(i, &amt)| {
            let (method, exp_hash) = if i == 4 {
                (
                    VerificationMethod::ArtifactHashMatch,
                    Some(sha256_bytes(m4_bytes)),
                )
            } else {
                (VerificationMethod::ClientApprovalWithTimeout, None)
            };
            make_draft(
                &format!("A-M{i}"),
                amt,
                500_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                method,
                exp_hash,
            )
        })
        .collect();
    let mut sess_a = NegotiationSession::propose(
        "s5-a",
        "client-a",
        "dev-a",
        "client-a",
        "USD",
        FundingMode::FullUpfront,
        ms_a,
        3,
        3_600,
        clock.now(),
    )
    .unwrap();
    let ha = sess_a.current_terms_hash();
    sess_a.accept("dev-a", ha, clock.now()).unwrap();
    let mut va = EscrowVault::create_from_agreed(
        "agency-a",
        &mut sess_a,
        999_983,
        clock.now(),
        spy.as_ref(),
    )
    .unwrap();

    for i in 0..3 {
        va.start_milestone(i, "dev-a", clock.now() + 20).unwrap();
        va.submit_deliverable(i, "dev-a", HASH_ABC, clock.now() + 30)
            .unwrap();
        va.approve_and_release(i, "client-a", clock.now() + 40, spy.as_ref())
            .unwrap();
    }
    va.start_milestone(3, "dev-a", clock.now() + 50).unwrap();
    let m3_sub = clock.now() + 60;
    va.submit_deliverable(3, "dev-a", HASH_ABC, m3_sub).unwrap();
    va.auto_release_expired(3, m3_sub + DEFAULT_REVIEW_WINDOW_SECS, spy.as_ref())
        .unwrap();

    va.start_milestone(4, "dev-a", clock.now() + 70).unwrap();
    assert_vault_invariants(&va);

    let coord = ConcurrentCoordinator::new(spy.clone(), clock.clone());
    coord.register_project(va).unwrap();
    let out_a = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "agency-a".to_string(),
            milestone_index: 4,
            caller_id: "dev-a".to_string(),
            deliverable_bytes: m4_bytes.to_vec(),
            expected_hash: Some(sha256_bytes(m4_bytes)),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert!(matches!(
        &out_a[0],
        Ok(o) if o.passed && o.new_status == BucketStatus::Released
    ));
    assert_eq!(
        coord.get_project_snapshot("agency-a").unwrap(),
        (999_983, 0, 0, 999_983, 0)
    );

    // Project B: Pre-work full refund
    let ms_b = vec![make_draft(
        "B-M0",
        300_000,
        500_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_b = NegotiationSession::propose(
        "s5-b",
        "client-b",
        "dev-b",
        "client-b",
        "USD",
        FundingMode::FullUpfront,
        ms_b,
        3,
        3_600,
        clock.now(),
    )
    .unwrap();
    let hb = sess_b.current_terms_hash();
    sess_b.accept("dev-b", hb, clock.now()).unwrap();
    let mut vb = EscrowVault::create_from_agreed(
        "agency-b",
        &mut sess_b,
        300_000,
        clock.now(),
        spy.as_ref(),
    )
    .unwrap();
    assert_eq!(
        vb.cancel_unstarted_project("client-b", clock.now() + 20, spy.as_ref())
            .unwrap(),
        300_000
    );
    assert!(matches!(
        vb.start_milestone(0, "dev-b", clock.now() + 30),
        Err(CoreError::InvalidState { .. }) | Err(CoreError::AlreadySettled(_))
    ));
    assert_eq!(vb.total_refunded(), 300_000);
    assert_eq!(vb.total_locked(), 0);
    assert_vault_invariants(&vb);

    // Project C: Mid-work cancel blocked
    let ms_c = vec![
        make_draft(
            "C-M0",
            100_000,
            500_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "C-M1",
            100_000,
            600_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess_c = NegotiationSession::propose(
        "s5-c",
        "client-c",
        "dev-c",
        "client-c",
        "USD",
        FundingMode::MilestoneGated,
        ms_c,
        3,
        3_600,
        clock.now(),
    )
    .unwrap();
    let hc = sess_c.current_terms_hash();
    sess_c.accept("dev-c", hc, clock.now()).unwrap();
    let mut vc = EscrowVault::create_from_agreed(
        "agency-c",
        &mut sess_c,
        100_000,
        clock.now(),
        spy.as_ref(),
    )
    .unwrap();
    vc.start_milestone(0, "dev-c", clock.now() + 20).unwrap();
    assert!(matches!(
        vc.cancel_unstarted_project("client-c", clock.now() + 30, spy.as_ref()),
        Err(CoreError::ImproperWithdrawalBlocked(_)) | Err(CoreError::InvalidState { .. })
    ));
    vc.submit_deliverable(0, "dev-c", HASH_ABC, clock.now() + 40)
        .unwrap();
    vc.approve_and_release(0, "client-c", clock.now() + 50, spy.as_ref())
        .unwrap();
    assert_eq!(vc.total_deposited(), 100_000);
    assert_eq!(vc.total_released(), 100_000);
    assert_eq!(vc.total_locked(), 0);
    assert_vault_invariants(&vc);

    // Project D: Expired negotiation records zero adapter events
    let deposits_before_d = spy.deposits.lock().unwrap().len();
    let ms_d = vec![make_draft(
        "D-M0",
        250_000,
        500_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_d = NegotiationSession::propose(
        "s5-d",
        "client-d",
        "dev-d",
        "client-d",
        "USD",
        FundingMode::FullUpfront,
        ms_d,
        3,
        600,
        50_000,
    )
    .unwrap();
    assert_eq!(sess_d.tick_expiry(50_601), NegotiationStatus::Expired);
    assert!(matches!(
        EscrowVault::create_from_agreed("agency-d", &mut sess_d, 250_000, 50_601, spy.as_ref()),
        Err(CoreError::OfferExpired) | Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(spy.deposits.lock().unwrap().len(), deposits_before_d);

    let _unused_in_mem = InMemoryLedgerAdapter::new();
}

#[test]
fn workload_s6_fairpay_demo_cli_execution_and_plain_english_zero_cost_audit() {
    let bin = demo_binary_path();
    let output = Command::new(&bin)
        .env_remove("RPC_URL")
        .env_remove("ETH_RPC_URL")
        .env_remove("PRIVATE_KEY")
        .env_remove("INFURA_API_KEY")
        .env_remove("ALCHEMY_API_KEY")
        .env_remove("HARDHAT_NETWORK")
        .output()
        .expect("failed to execute fairpay-demo");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fairpay-demo must exit 0; stderr: {stderr}"
    );
    assert!(!stderr.contains("panic"), "stderr had panic: {stderr}");
    assert!(!stderr.contains("error:"), "stderr had error: {stderr}");

    let stdout_raw = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    assert!(!stdout_raw.trim().is_empty(), "stdout must be non-empty");
    let stdout = stdout_raw.to_lowercase();

    // 1. Cost negotiation & terms
    assert!(
        stdout.contains("negotiat")
            && (stdout.contains("agree") || stdout.contains("counter") || stdout.contains("offer")),
        "missing cost negotiation pillar in output:\n{stdout_raw}"
    );
    // 2. Plain-English Escrow Vault & Funding
    assert!(
        (stdout.contains("escrow") || stdout.contains("vault"))
            && stdout.contains("milestone")
            && (stdout.contains("fund") || stdout.contains("lock") || stdout.contains("release")),
        "missing plain-English escrow/milestone pillar in output:\n{stdout_raw}"
    );
    // 3. 12 Concurrent Projects
    assert!(
        stdout.contains("12")
            && (stdout.contains("concurrent")
                || stdout.contains("parallel")
                || stdout.contains("project")),
        "missing 12 concurrent projects pillar in output:\n{stdout_raw}"
    );
    // 4. Improper Withdrawal Guard & Conflict Resolution
    assert!(
        (stdout.contains("withdraw") || stdout.contains("clawback") || stdout.contains("block"))
            && (stdout.contains("dispute")
                || stdout.contains("conflict")
                || stdout.contains("ruling")),
        "missing conflict/clawback guard pillar in output:\n{stdout_raw}"
    );
    // 5. $0 Cost / Zero On-Chain Transactions
    assert!(
        stdout.contains("$0")
            || stdout.contains("0 cost")
            || stdout.contains("zero")
            || stdout.contains("off-chain"),
        "missing $0 cost / off-chain pillar in output:\n{stdout_raw}"
    );
}
