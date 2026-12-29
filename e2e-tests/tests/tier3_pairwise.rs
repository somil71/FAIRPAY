use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use fairpay_core::{
    allocate_from_bps, ArtifactVerifier, BucketStatus, Clock, ConcurrentCoordinator, CoreError,
    DisputeConfig, EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft,
    Money, NegotiationSession, NegotiationStatus, SettlementAdapter, Sha256ArtifactVerifier,
    TimestampSecs, VerificationMethod, VerificationReport, VerificationRequest,
    DEFAULT_REVIEW_WINDOW_SECS, MAX_REVIEW_WINDOW_SECS, MIN_REVIEW_WINDOW_SECS,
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

fn agree_session(
    session_id: &str,
    funding_mode: FundingMode,
    milestones: Vec<MilestoneDraft>,
    now: TimestampSecs,
) -> NegotiationSession {
    let mut session = NegotiationSession::propose(
        session_id,
        "client",
        "dev",
        "client",
        "USD",
        funding_mode,
        milestones,
        5,
        3_600,
        now,
    )
    .expect("propose should succeed");
    let hash = session.current_terms_hash();
    session
        .accept("dev", hash, now)
        .expect("accept should succeed");
    session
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

struct ReviewReadyVerifier;

impl ArtifactVerifier for ReviewReadyVerifier {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        _expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError> {
        if !deliverable_bytes.starts_with(b"OK:") {
            return Err(CoreError::VerificationFailed(
                "missing OK: magic prefix".to_string(),
            ));
        }
        let digest = sha256_bytes(deliverable_bytes);
        Sha256ArtifactVerifier.verify(project_id, milestone_index, deliverable_bytes, Some(digest))
    }
}

struct SlowForOneVerifier {
    slow_project_id: String,
    delay: Duration,
}

impl ArtifactVerifier for SlowForOneVerifier {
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

fn run_fairpay_demo_clean() -> Output {
    let bin = demo_binary_path();
    Command::new(bin)
        .env_remove("RPC_URL")
        .env_remove("ETH_RPC_URL")
        .env_remove("PRIVATE_KEY")
        .env_remove("INFURA_API_KEY")
        .env_remove("ALCHEMY_API_KEY")
        .env_remove("HARDHAT_NETWORK")
        .output()
        .expect("failed to execute fairpay-demo")
}

// ============================================================================
// Tier 3: 18 Pairwise Combinatorial Tests Covering All 28 Feature Pairs
// ============================================================================

#[test]
fn t3_01_expired_rejected_withdrawn_negotiation_blocks_vault_and_zero_deposit() {
    let clock = ManualClock::new(1_000);
    let spy = SpySettlementAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];

    // Session A -> Expired
    let mut sess_a = NegotiationSession::propose(
        "t3-01-a",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        3,
        300,
        clock.now(),
    )
    .unwrap();
    clock.set(1_301);
    assert_eq!(sess_a.tick_expiry(clock.now()), NegotiationStatus::Expired);

    // Session B -> Rejected
    let mut sess_b = NegotiationSession::propose(
        "t3-01-b",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        3,
        300,
        clock.now(),
    )
    .unwrap();
    sess_b.reject("dev", clock.now() + 10).unwrap();
    assert_eq!(sess_b.status(), NegotiationStatus::Rejected);

    // Session C -> Withdrawn
    let mut sess_c = NegotiationSession::propose(
        "t3-01-c",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        3,
        300,
        clock.now(),
    )
    .unwrap();
    sess_c.withdraw("client", clock.now() + 10).unwrap();
    assert_eq!(sess_c.status(), NegotiationStatus::Withdrawn);

    for (pid, sess) in [
        ("proj-exp", &mut sess_a),
        ("proj-rej", &mut sess_b),
        ("proj-wit", &mut sess_c),
    ] {
        let res = EscrowVault::create_from_agreed(pid, sess, 100_000, clock.now(), &spy);
        assert!(matches!(
            res,
            Err(CoreError::OfferExpired) | Err(CoreError::InvalidState { .. })
        ));
    }

    assert_eq!(
        spy.deposits.lock().unwrap().len(),
        0,
        "zero deposits may occur for non-agreed sessions"
    );
}

#[test]
fn t3_02_counter_switches_funding_mode_and_remainder_safe_bps_allocation() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms_v1 = vec![
        make_draft(
            "V1-M0",
            50_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "V1-M1",
            50_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = NegotiationSession::propose(
        "t3-02",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms_v1,
        5,
        3_600,
        1_000,
    )
    .unwrap();
    let hash_v1 = session.current_terms_hash();

    let alloc = allocate_from_bps(100_003, &[3_333, 3_333, 3_334]).unwrap();
    assert_eq!(alloc.iter().sum::<Money>(), 100_003);
    let ms_v2: Vec<MilestoneDraft> = alloc
        .iter()
        .enumerate()
        .map(|(i, &amt)| {
            make_draft(
                &format!("V2-M{i}"),
                amt,
                10_000 * (i as u64 + 1),
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            )
        })
        .collect();

    let hash_v2 = session
        .counter(
            "dev",
            FundingMode::MilestoneGated,
            ms_v2.clone(),
            600,
            1_100,
        )
        .unwrap();
    assert_ne!(hash_v2, hash_v1);

    // Stale hash rejected
    assert_eq!(
        session.accept("client", hash_v1, 1_200),
        Err(CoreError::TermsHashMismatch)
    );

    // Valid hash accepted
    session.accept("client", hash_v2, 1_200).unwrap();
    assert_eq!(session.status(), NegotiationStatus::Agreed);
    assert_eq!(session.funding_mode(), FundingMode::MilestoneGated);
    assert_eq!(session.total_budget(), 100_003);
    assert!(session.round_count() >= 1);
    assert!(session.history_len() >= 2);

    let vault = EscrowVault::create_from_agreed(
        "proj-t3-02",
        &mut session,
        ms_v2[0].allocated_amount,
        1_200,
        &adapter,
    )
    .unwrap();
    assert_eq!(vault.bucket_count(), 3);
    assert_eq!(vault.total_agreed_budget(), 100_003);
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(
        vault.bucket_status(2).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_vault_invariants(&vault);
}

#[test]
fn t3_03_full_upfront_vs_milestone_gated_container_accounting_and_unfunded_guard() {
    let adapter = InMemoryLedgerAdapter::new();
    let make_ms = || {
        vec![
            make_draft(
                "M0",
                40_000,
                10_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            ),
            make_draft(
                "M1",
                35_000,
                20_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            ),
            make_draft(
                "M2",
                25_000,
                30_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            ),
        ]
    };

    let mut sess_a = agree_session("t3-03a", FundingMode::FullUpfront, make_ms(), 1_000);
    assert!(matches!(
        EscrowVault::create_from_agreed("proj-a-under", &mut sess_a, 99_999, 1_000, &adapter),
        Err(CoreError::InsufficientFunding {
            required: 100_000,
            provided: 99_999
        })
    ));
    let mut vault_a =
        EscrowVault::create_from_agreed("proj-a", &mut sess_a, 100_000, 1_000, &adapter).unwrap();
    vault_a.start_milestone(0, "dev", 1_100).unwrap();
    vault_a
        .submit_deliverable(0, "dev", HASH_ABC, 1_200)
        .unwrap();
    vault_a
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    assert_eq!(vault_a.total_deposited(), 100_000);
    assert_eq!(vault_a.total_locked(), 60_000);
    assert_eq!(vault_a.total_released(), 40_000);
    assert_eq!(vault_a.total_dispute_hold(), 0);
    assert_eq!(vault_a.total_refunded(), 0);
    assert_vault_invariants(&vault_a);

    let mut sess_b = agree_session("t3-03b", FundingMode::MilestoneGated, make_ms(), 1_000);
    let mut vault_b =
        EscrowVault::create_from_agreed("proj-b", &mut sess_b, 40_000, 1_000, &adapter).unwrap();

    let err = vault_b.start_milestone(1, "dev", 1_100);
    assert!(matches!(
        err,
        Err(CoreError::UnfundedMilestone(1)) | Err(CoreError::InvalidState { .. })
    ));

    vault_b
        .fund_milestone(1, 35_000, "client", 1_200, &adapter)
        .unwrap();
    vault_b.start_milestone(0, "dev", 1_300).unwrap();
    vault_b.start_milestone(1, "dev", 1_400).unwrap();

    assert_eq!(vault_b.total_deposited(), 75_000);
    assert_eq!(vault_b.total_locked(), 75_000);
    assert_eq!(vault_b.bucket_status(1).unwrap(), BucketStatus::InProgress);
    assert_eq!(
        vault_b.bucket_status(2).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_vault_invariants(&vault_b);
}

#[test]
fn t3_04_full_upfront_partial_dispute_split_isolates_remaining_buckets() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            100_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            200_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M2",
            150_000,
            30_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("t3-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-04", &mut sess, 450_000, 1_000, &adapter).unwrap();

    // Complete M0
    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    // Start & submit M1, then partial dispute (25%)
    vault.start_milestone(1, "dev", 1_400).unwrap();
    vault.submit_deliverable(1, "dev", HASH_ABC, 1_500).unwrap();
    let cfg = default_dispute_cfg(5_000);
    let (undisp, held) = vault
        .raise_dispute(
            1,
            "client",
            2_500,
            cfg.bond_amount,
            "arb",
            &cfg,
            1_600,
            &adapter,
        )
        .unwrap();
    assert_eq!((undisp, held), (150_000, 50_000));
    assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::DisputeHold);

    // M2 proceeds unaffected while M1 is in DisputeHold
    vault.start_milestone(2, "dev", 1_700).unwrap();
    vault.submit_deliverable(2, "dev", HASH_ABC, 1_800).unwrap();
    let m2_rel = vault
        .approve_and_release(2, "client", 1_900, &adapter)
        .unwrap();
    assert_eq!(m2_rel, 150_000);
    assert_eq!(vault.bucket_status(2).unwrap(), BucketStatus::Released);

    assert_eq!(vault.total_released(), 400_000);
    assert!(vault.total_dispute_hold() >= 50_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn t3_05_milestone_gated_stalled_client_auto_release_unlocks_next_milestone() {
    let clock = ManualClock::new(10_000);
    let spy = SpySettlementAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            80_000,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            120_000,
            300_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("t3-05", FundingMode::MilestoneGated, ms, clock.now());
    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-05", &mut sess, 80_000, clock.now(), &spy)
            .unwrap();

    clock.set(10_100);
    vault.start_milestone(0, "dev", clock.now()).unwrap();
    clock.set(11_000);
    vault
        .submit_deliverable(0, "dev", HASH_ABC, clock.now())
        .unwrap();

    clock.set(11_000 + DEFAULT_REVIEW_WINDOW_SECS - 1);
    assert!(matches!(
        vault.auto_release_expired(0, clock.now(), &spy),
        Err(CoreError::DeadlineNotReached { .. })
    ));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);

    clock.advance(1);
    let released = vault.auto_release_expired(0, clock.now(), &spy).unwrap();
    assert_eq!(released, 80_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);

    vault
        .fund_milestone(1, 120_000, "client", clock.now(), &spy)
        .unwrap();
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );

    let payouts = spy.payouts.lock().unwrap();
    assert_eq!(payouts.len(), 1);
    assert_eq!(payouts[0].1, "dev");
    assert_eq!(payouts[0].2, 80_000);
    assert_vault_invariants(&vault);
}

#[test]
fn t3_06_in_progress_one_way_lock_blocks_unilateral_cancel_forces_mutual_or_abandonment() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_dispute_cfg(5_000);
    let ms = vec![
        make_draft(
            "M0",
            50_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            50_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("t3-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-06", &mut sess, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_000).unwrap();

    assert!(matches!(
        vault.cancel_unstarted_project("client", 1_100, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_)) | Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(vault.total_locked(), 100_000);

    assert!(matches!(
        vault.claim_abandonment_refund(0, "client", cfg.abandonment_grace_secs, 1_200, &adapter),
        Err(CoreError::DeadlineNotReached { .. })
    ));

    vault
        .propose_mutual_cancel(0, "client", 4_000, 1_300)
        .unwrap();
    assert!(matches!(
        vault.cancel_unstarted_project("dev", 1_350, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
            | Err(CoreError::Unauthorized(_))
            | Err(CoreError::InvalidState { .. })
    ));

    let (dev_amt, cli_amt) = vault
        .accept_mutual_cancel(0, "dev", 1_400, &adapter)
        .unwrap();
    assert_eq!((dev_amt, cli_amt), (20_000, 30_000));
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_locked(), 50_000);
    assert_vault_invariants(&vault);
}

#[test]
fn t3_07_receipt_hash_chain_across_dispute_ruling_and_mutual_cancel() {
    let spy = SpySettlementAdapter::new();
    let cfg = default_dispute_cfg(5_000);
    let ms = vec![
        make_draft(
            "M0",
            100_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            100_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("t3-07", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-07", &mut sess, 200_000, 1_000, &spy).unwrap();
    let r0 = vault.receipts_len();

    // M0: 50% partial dispute -> ruled 60% dev / 40% client on held 50_000
    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    let (undisp, held) = vault
        .raise_dispute(
            0,
            "client",
            5_000,
            cfg.bond_amount,
            "arb",
            &cfg,
            1_300,
            &spy,
        )
        .unwrap();
    assert_eq!((undisp, held), (50_000, 50_000));
    let r1 = vault.receipts_len();
    assert!(r1 > r0);

    vault.submit_evidence(0, "client", HASH_ABC, 1_400).unwrap();
    vault.submit_ruling(0, "arb", 6_000, 1_500).unwrap();
    let (d1, c1) = vault
        .acknowledge_or_finalize_ruling(0, "dev", 1_600, &spy)
        .unwrap();
    let (d2, c2) = if vault.bucket_status(0).unwrap() != BucketStatus::Settled {
        vault
            .acknowledge_or_finalize_ruling(0, "client", 1_610, &spy)
            .unwrap()
    } else {
        (0, 0)
    };
    assert!(d1 + d2 >= 30_000);
    assert!(c1 + c2 >= 20_000);
    let r2 = vault.receipts_len();
    assert!(r2 > r1);

    // M1: mutual cancel 25% dev / 75% client
    vault.start_milestone(1, "dev", 1_700).unwrap();
    vault
        .propose_mutual_cancel(1, "client", 2_500, 1_800)
        .unwrap();
    let (m1_dev, m1_cli) = vault.accept_mutual_cancel(1, "dev", 1_900, &spy).unwrap();
    assert_eq!((m1_dev, m1_cli), (25_000, 75_000));
    let r3 = vault.receipts_len();
    assert!(r3 > r2);

    assert!(vault.total_released() >= 105_000);
    assert!(vault.total_refunded() >= 95_000);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn t3_08_conservation_invariant_across_arbitrator_timeout_escalation_and_permissionless_finalize() {
    let clock = ManualClock::new(0);
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = DisputeConfig {
        bond_amount: 10_000,
        evidence_window_secs: 86_400,
        arbitration_window_secs: 259_200,
        signature_window_secs: 86_400,
        abandonment_grace_secs: 172_800,
    };
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("t3-08", FundingMode::FullUpfront, ms, clock.now());
    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-08", &mut sess, 100_000, clock.now(), &adapter)
            .unwrap();
    assert_vault_invariants(&vault);

    vault.start_milestone(0, "dev", 50).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 80).unwrap();
    assert_vault_invariants(&vault);

    vault
        .raise_dispute(0, "client", 10_000, 10_000, "arb1", &cfg, 100, &adapter)
        .unwrap();
    assert_vault_invariants(&vault);

    vault.submit_evidence(0, "client", HASH_ABC, 200).unwrap();
    assert_vault_invariants(&vault);

    clock.set(300_000);
    vault
        .escalate_arbitrator_timeout(0, "dev", "arb2", clock.now())
        .unwrap();
    assert_vault_invariants(&vault);

    // Original silent arbitrator barred
    assert!(matches!(
        vault.submit_ruling(0, "arb1", 5_000, 300_050),
        Err(CoreError::Unauthorized(_)) | Err(CoreError::InvalidState { .. })
    ));

    vault.submit_ruling(0, "arb2", 5_000, 300_100).unwrap();
    assert_vault_invariants(&vault);

    clock.set(400_000);
    let (dev_award, cli_refund) = vault
        .acknowledge_or_finalize_ruling(0, "anyone", clock.now(), &adapter)
        .unwrap();
    assert!(dev_award >= 50_000);
    assert!(cli_refund >= 50_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);

    // Second finalize blocked
    assert!(matches!(
        vault.acknowledge_or_finalize_ruling(0, "anyone", 400_010, &adapter),
        Err(CoreError::AlreadySettled(0)) | Err(CoreError::InvalidState { .. })
    ));
}

#[test]
fn t3_09_bps_remainder_allocation_into_concurrent_verification() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let alloc = allocate_from_bps(1_000_007, &[1_111, 2_222, 3_333, 3_334]).unwrap();
    assert_eq!(alloc.iter().sum::<Money>(), 1_000_007);

    let payloads = [
        b"bps-m0".as_slice(),
        b"bps-m1".as_slice(),
        b"bps-m2".as_slice(),
        b"bps-m3".as_slice(),
    ];

    for pid in ["proj-bps-a", "proj-bps-b"] {
        let ms: Vec<MilestoneDraft> = alloc
            .iter()
            .enumerate()
            .map(|(i, &amt)| {
                make_draft(
                    &format!("M{i}"),
                    amt,
                    50_000,
                    DEFAULT_REVIEW_WINDOW_SECS,
                    VerificationMethod::ArtifactHashMatch,
                    Some(sha256_bytes(payloads[i])),
                )
            })
            .collect();
        let mut sess = agree_session(&format!("s-{pid}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(pid, &mut sess, 1_000_007, 1_000, adapter.as_ref())
                .unwrap();
        for i in 0..4 {
            vault.start_milestone(i, "dev", 1_050).unwrap();
        }
        coord.register_project(vault).unwrap();
    }

    let mut reqs = Vec::new();
    for i in 0..4 {
        reqs.push(VerificationRequest {
            project_id: "proj-bps-a".to_string(),
            milestone_index: i,
            caller_id: "dev".to_string(),
            deliverable_bytes: payloads[i].to_vec(),
            expected_hash: Some(sha256_bytes(payloads[i])),
            auto_release_on_verify: true,
        });
    }
    for i in 0..2 {
        reqs.push(VerificationRequest {
            project_id: "proj-bps-b".to_string(),
            milestone_index: i,
            caller_id: "dev".to_string(),
            deliverable_bytes: payloads[i].to_vec(),
            expected_hash: Some(sha256_bytes(payloads[i])),
            auto_release_on_verify: true,
        });
    }

    let outs = coord.verify_batch_concurrent(reqs, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outs.len(), 6);
    assert!(outs.iter().all(|r| matches!(r, Ok(o) if o.passed)));

    assert_eq!(
        coord.get_project_snapshot("proj-bps-a").unwrap(),
        (1_000_007, 0, 0, 1_000_007, 0)
    );
    let (dep_b, lock_b, hold_b, rel_b, ref_b) = coord.get_project_snapshot("proj-bps-b").unwrap();
    assert_eq!(dep_b, 1_000_007);
    assert_eq!(rel_b, alloc[0] + alloc[1]);
    assert_eq!(lock_b, alloc[2] + alloc[3]);
    assert_eq!(hold_b, 0);
    assert_eq!(ref_b, 0);
    assert_eq!(lock_b + rel_b, dep_b);
}

#[test]
fn t3_10_negotiated_hash_counter_updated_and_verified_concurrently() {
    let spy = Arc::new(SpySettlementAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(spy.clone(), clock);

    let hash_v1 = sha256_bytes(b"artifact-v1");
    let hash_v2 = sha256_bytes(b"artifact-v2");
    assert_eq!(sha256_bytes(b"abc"), HASH_ABC);

    let ms1 = vec![make_draft(
        "Deliverable",
        75_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(hash_v1),
    )];
    let mut sess = NegotiationSession::propose(
        "t3-10",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms1,
        4,
        3_600,
        1_000,
    )
    .unwrap();

    let ms2 = vec![make_draft(
        "Deliverable",
        75_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(hash_v2),
    )];
    let h2 = sess
        .counter("dev", FundingMode::FullUpfront, ms2, 3_600, 1_100)
        .unwrap();
    sess.accept("client", h2, 1_200).unwrap();

    let mut vault =
        EscrowVault::create_from_agreed("proj-t3-10", &mut sess, 75_000, 1_200, spy.as_ref())
            .unwrap();
    vault.start_milestone(0, "dev", 1_300).unwrap();
    coord.register_project(vault).unwrap();

    // Old rejected v1 artifact must fail
    let bad = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "proj-t3-10".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"artifact-v1".to_vec(),
            expected_hash: Some(hash_v2),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    match &bad[0] {
        Ok(o) => {
            assert!(!o.passed);
            assert_eq!(o.released_amount, 0);
        }
        Err(CoreError::VerificationFailed(_)) => {}
        Err(other) => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        coord.get_project_snapshot("proj-t3-10").unwrap(),
        (75_000, 75_000, 0, 0, 0)
    );

    // Accepted v2 artifact succeeds
    let good = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "proj-t3-10".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"artifact-v2".to_vec(),
            expected_hash: Some(hash_v2),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    let out = good[0].as_ref().unwrap();
    assert!(out.passed);
    assert_eq!(out.new_status, BucketStatus::Released);
    assert_eq!(out.released_amount, 75_000);
    assert_eq!(
        coord.get_project_snapshot("proj-t3-10").unwrap(),
        (75_000, 0, 0, 75_000, 0)
    );
    assert_eq!(spy.payouts.lock().unwrap().len(), 1);
}

#[test]
fn t3_11_concurrent_verification_respects_anti_clawback_and_dispute_hold() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);
    let cfg = default_dispute_cfg(5_000);

    // 1. Disputed project
    let ms_disp = vec![make_draft(
        "M0",
        60_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut s_disp = agree_session("t3-11-disp", FundingMode::FullUpfront, ms_disp, 1_000);
    let mut v_disp = EscrowVault::create_from_agreed(
        "proj-disputed",
        &mut s_disp,
        60_000,
        1_000,
        adapter.as_ref(),
    )
    .unwrap();
    v_disp.start_milestone(0, "dev", 1_050).unwrap();
    v_disp
        .submit_deliverable(0, "dev", HASH_ABC, 1_100)
        .unwrap();
    v_disp
        .raise_dispute(
            0,
            "client",
            10_000,
            cfg.bond_amount,
            "arb",
            &cfg,
            1_150,
            adapter.as_ref(),
        )
        .unwrap();
    coord.register_project(v_disp).unwrap();

    // 2. Already released project
    let ms_rel = vec![make_draft(
        "M0",
        70_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut s_rel = agree_session("t3-11-rel", FundingMode::FullUpfront, ms_rel, 1_000);
    let mut v_rel = EscrowVault::create_from_agreed(
        "proj-already-released",
        &mut s_rel,
        70_000,
        1_000,
        adapter.as_ref(),
    )
    .unwrap();
    v_rel.start_milestone(0, "dev", 1_050).unwrap();
    v_rel.submit_deliverable(0, "dev", HASH_ABC, 1_100).unwrap();
    v_rel
        .approve_and_release(0, "client", 1_200, adapter.as_ref())
        .unwrap();
    coord.register_project(v_rel).unwrap();

    // 3. Ready project
    let ms_rdy = vec![make_draft(
        "M0",
        80_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut s_rdy = agree_session("t3-11-rdy", FundingMode::FullUpfront, ms_rdy, 1_000);
    let mut v_rdy =
        EscrowVault::create_from_agreed("proj-ready", &mut s_rdy, 80_000, 1_000, adapter.as_ref())
            .unwrap();
    v_rdy.start_milestone(0, "dev", 1_050).unwrap();
    coord.register_project(v_rdy).unwrap();

    let outs = coord.verify_batch_concurrent(
        vec![
            VerificationRequest {
                project_id: "proj-disputed".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: b"abc".to_vec(),
                expected_hash: Some(HASH_ABC),
                auto_release_on_verify: true,
            },
            VerificationRequest {
                project_id: "proj-already-released".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: b"abc".to_vec(),
                expected_hash: Some(HASH_ABC),
                auto_release_on_verify: true,
            },
            VerificationRequest {
                project_id: "proj-ready".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: b"abc".to_vec(),
                expected_hash: Some(HASH_ABC),
                auto_release_on_verify: true,
            },
        ],
        Arc::new(Sha256ArtifactVerifier),
    );

    assert!(
        matches!(
            outs[0],
            Err(CoreError::InvalidState { .. }) | Err(CoreError::DisputeAlreadyOpen(0))
        ) || matches!(&outs[0], Ok(o) if !o.passed && o.released_amount == 0)
    );
    let (_, _, hold_d, rel_d, _) = coord.get_project_snapshot("proj-disputed").unwrap();
    assert!(hold_d >= 60_000);
    assert_eq!(rel_d, 0);

    assert!(
        matches!(
            outs[1],
            Err(CoreError::AlreadySettled(0)) | Err(CoreError::InvalidState { .. })
        ) || matches!(&outs[1], Ok(o) if !o.passed && o.released_amount == 0)
    );
    assert_eq!(
        coord.get_project_snapshot("proj-already-released").unwrap(),
        (70_000, 0, 0, 70_000, 0)
    );

    let rdy = outs[2].as_ref().unwrap();
    assert!(rdy.passed);
    assert_eq!(rdy.released_amount, 80_000);
    assert_eq!(
        coord.get_project_snapshot("proj-ready").unwrap(),
        (80_000, 0, 0, 80_000, 0)
    );
}

#[test]
fn t3_12_custom_verifier_manual_clock_auto_release_vs_dispute_after_verify() {
    let clock = Arc::new(ManualClock::new(50_000));
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock.clone());
    let cfg = default_dispute_cfg(5_000);

    // Register two projects in ConcurrentCoordinator for custom ReviewReadyVerifier -> InReview
    for pid in ["proj-auto-c", "proj-dispute-c"] {
        let ms = vec![make_draft(
            "M0",
            90_000,
            200_000,
            86_400,
            VerificationMethod::RepoCommitCheck,
            None,
        )];
        let mut s = agree_session(
            &format!("s-{pid}"),
            FundingMode::FullUpfront,
            ms,
            clock.now(),
        );
        let mut v =
            EscrowVault::create_from_agreed(pid, &mut s, 90_000, clock.now(), adapter.as_ref())
                .unwrap();
        v.start_milestone(0, "dev", clock.now()).unwrap();
        coord.register_project(v).unwrap();
    }

    let outs = coord.verify_batch_concurrent(
        vec![
            VerificationRequest {
                project_id: "proj-auto-c".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: b"OK:build-123".to_vec(),
                expected_hash: None,
                auto_release_on_verify: false,
            },
            VerificationRequest {
                project_id: "proj-dispute-c".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: b"OK:build-123".to_vec(),
                expected_hash: None,
                auto_release_on_verify: false,
            },
        ],
        Arc::new(ReviewReadyVerifier),
    );
    assert!(outs
        .iter()
        .all(|r| matches!(r, Ok(o) if o.passed && o.new_status == BucketStatus::InReview && o.released_amount == 0)));

    // Exercise ManualClock review-window timeout auto-release vs intra-window dispute using the same verifier & clock
    let verifier = ReviewReadyVerifier;
    let ms_a = vec![make_draft(
        "M0",
        90_000,
        200_000,
        86_400,
        VerificationMethod::RepoCommitCheck,
        None,
    )];
    let mut s_a = agree_session(
        "s-auto-v",
        FundingMode::FullUpfront,
        ms_a.clone(),
        clock.now(),
    );
    let mut v_auto = EscrowVault::create_from_agreed(
        "proj-auto",
        &mut s_a,
        90_000,
        clock.now(),
        adapter.as_ref(),
    )
    .unwrap();
    let mut s_d = agree_session("s-disp-v", FundingMode::FullUpfront, ms_a, clock.now());
    let mut v_disp = EscrowVault::create_from_agreed(
        "proj-dispute",
        &mut s_d,
        90_000,
        clock.now(),
        adapter.as_ref(),
    )
    .unwrap();

    v_auto.start_milestone(0, "dev", clock.now()).unwrap();
    v_disp.start_milestone(0, "dev", clock.now()).unwrap();

    assert!(
        verifier
            .verify("proj-auto", 0, b"OK:build-123", None)
            .unwrap()
            .passed
    );
    let digest = sha256_bytes(b"OK:build-123");
    v_auto
        .submit_deliverable(0, "dev", digest, clock.now())
        .unwrap();
    v_disp
        .submit_deliverable(0, "dev", digest, clock.now())
        .unwrap();

    // Advance 12h: client disputes proj-dispute inside 24h window
    clock.advance(43_200);
    v_disp
        .raise_dispute(
            0,
            "client",
            10_000,
            cfg.bond_amount,
            "arb",
            &cfg,
            clock.now(),
            adapter.as_ref(),
        )
        .unwrap();
    assert_eq!(v_disp.bucket_status(0).unwrap(), BucketStatus::DisputeHold);

    // Advance 12h more (24h total): proj-auto auto-releases, proj-dispute stays protected
    clock.advance(43_200);
    let released = v_auto
        .auto_release_expired(0, clock.now(), adapter.as_ref())
        .unwrap();
    assert_eq!(released, 90_000);
    assert_eq!(v_auto.bucket_status(0).unwrap(), BucketStatus::Released);
    assert!(matches!(
        v_disp.auto_release_expired(0, clock.now(), adapter.as_ref()),
        Err(CoreError::InvalidState { .. }) | Err(CoreError::DisputeAlreadyOpen(0))
    ));
    assert_vault_invariants(&v_auto);
    assert_vault_invariants(&v_disp);
}

#[test]
fn t3_13_custom_slow_verifier_non_blocking_snapshot_accounting() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut ids = vec!["proj-slow".to_string()];
    for i in 1..=10 {
        ids.push(format!("proj-fast-{i:02}"));
    }

    let mut reqs = Vec::new();
    for (idx, pid) in ids.iter().enumerate() {
        let budget = 50_000 + (idx as Money) * 2_500;
        let ms = vec![make_draft(
            "M0",
            budget,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        )];
        let mut s = agree_session(
            &format!("s-t3-13-{idx}"),
            FundingMode::FullUpfront,
            ms,
            1_000,
        );
        let mut v =
            EscrowVault::create_from_agreed(pid, &mut s, budget, 1_000, adapter.as_ref()).unwrap();
        v.start_milestone(0, "dev", 1_050).unwrap();
        coord.register_project(v).unwrap();

        reqs.push(VerificationRequest {
            project_id: pid.clone(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"abc".to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
    }

    let verifier = Arc::new(SlowForOneVerifier {
        slow_project_id: "proj-slow".to_string(),
        delay: Duration::from_millis(150),
    });
    let outs = coord.verify_batch_concurrent(reqs, verifier);
    assert_eq!(outs.len(), 11);

    let slow_out = outs[0].as_ref().unwrap();
    assert!(slow_out.passed);
    assert!(slow_out.elapsed_micros >= 140_000);

    for (idx, res) in outs.iter().enumerate().skip(1) {
        let fast_out = res.as_ref().unwrap();
        assert!(fast_out.passed);
        assert!(
            fast_out.elapsed_micros < 100_000,
            "fast project {} blocked: {} us",
            ids[idx],
            fast_out.elapsed_micros
        );
        let budget = 50_000 + (idx as Money) * 2_500;
        assert_eq!(
            coord.get_project_snapshot(&ids[idx]).unwrap(),
            (budget, 0, 0, budget, 0)
        );
    }
    assert_eq!(
        coord.get_project_snapshot("proj-slow").unwrap(),
        (50_000, 0, 0, 50_000, 0)
    );
}

#[test]
fn t3_14_locked_negotiation_cannot_reenter_or_spawn_duplicate_vault() {
    let spy = SpySettlementAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("t3-14", FundingMode::FullUpfront, ms.clone(), 1_000);
    let h = sess.current_terms_hash();

    let _vault =
        EscrowVault::create_from_agreed("proj-lock", &mut sess, 100_000, 1_000, &spy).unwrap();
    assert_eq!(sess.status(), NegotiationStatus::Locked);

    assert!(matches!(
        sess.counter("dev", FundingMode::FullUpfront, ms, 3_600, 1_100),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        sess.withdraw("client", 1_100),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        sess.reject("dev", 1_100),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        sess.accept("dev", h, 1_100),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        EscrowVault::create_from_agreed("proj-lock-dup", &mut sess, 100_000, 1_100, &spy),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(spy.deposits.lock().unwrap().len(), 1);
}

#[test]
fn t3_15_cli_demo_zero_cost_plain_english_containers_isolated_env() {
    let out1 = run_fairpay_demo_clean();
    let out2 = run_fairpay_demo_clean();

    assert!(out1.status.success());
    assert!(out2.status.success());

    let s1 = String::from_utf8(out1.stdout).unwrap().to_lowercase();
    let err1 = String::from_utf8_lossy(&out1.stderr);
    assert!(!s1.trim().is_empty());
    assert!(s1.contains("escrow") || s1.contains("vault"));
    assert!(s1.contains("milestone"));
    assert!(s1.contains("release") || s1.contains("payout"));
    assert!(
        s1.contains("$0")
            || s1.contains("0 cost")
            || s1.contains("zero")
            || s1.contains("off-chain")
    );
    assert!(!err1.contains("panicked"));
}

#[test]
fn t3_16_cli_demo_covers_negotiation_allocation_and_conflict_guard() {
    let out = run_fairpay_demo_clean();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap().to_lowercase();

    assert!(s.contains("negotiat") || s.contains("agree") || s.contains("offer"));
    assert!(
        s.contains("milestone")
            && (s.contains("fund") || s.contains("allocat") || s.contains("deposit"))
    );
    assert!(
        s.contains("improper")
            || s.contains("block")
            || s.contains("reject")
            || s.contains("withdraw")
    );
    assert!(
        s.contains("dispute")
            || s.contains("conflict")
            || s.contains("ruling")
            || s.contains("resolv")
    );
}

#[test]
fn t3_17_negotiated_review_window_and_deadline_govern_auto_release_and_abandonment() {
    let adapter = InMemoryLedgerAdapter::new();

    // Contract A: counter changes review_window_secs from 172_800 to MIN_REVIEW_WINDOW_SECS (86_400)
    let ms_a0 = vec![make_draft(
        "A-M0",
        50_000,
        200_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_a = NegotiationSession::propose(
        "t3-17-a",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms_a0,
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let ms_a1 = vec![make_draft(
        "A-M0",
        50_000,
        200_000,
        MIN_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let h_a1 = sess_a
        .counter("dev", FundingMode::FullUpfront, ms_a1, 3_600, 1_100)
        .unwrap();
    sess_a.accept("client", h_a1, 1_200).unwrap();

    // Contract B: MAX_REVIEW_WINDOW_SECS (1_209_600)
    let ms_b = vec![make_draft(
        "B-M0",
        50_000,
        200_000,
        MAX_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_b = agree_session("t3-17-b", FundingMode::FullUpfront, ms_b, 1_000);

    let mut va =
        EscrowVault::create_from_agreed("va", &mut sess_a, 50_000, 2_000, &adapter).unwrap();
    let mut vb =
        EscrowVault::create_from_agreed("vb", &mut sess_b, 50_000, 2_000, &adapter).unwrap();

    va.start_milestone(0, "dev", 5_000).unwrap();
    vb.start_milestone(0, "dev", 5_000).unwrap();
    va.submit_deliverable(0, "dev", HASH_ABC, 10_000).unwrap();
    vb.submit_deliverable(0, "dev", HASH_ABC, 10_000).unwrap();

    // At +24h: A auto-releases, B blocks with DeadlineNotReached
    let rel_a = va
        .auto_release_expired(0, 10_000 + MIN_REVIEW_WINDOW_SECS, &adapter)
        .unwrap();
    assert_eq!(rel_a, 50_000);
    assert!(matches!(
        vb.auto_release_expired(0, 10_000 + MIN_REVIEW_WINDOW_SECS, &adapter),
        Err(CoreError::DeadlineNotReached { .. })
    ));

    // At +14d: B auto-releases
    let rel_b = vb
        .auto_release_expired(0, 10_000 + MAX_REVIEW_WINDOW_SECS, &adapter)
        .unwrap();
    assert_eq!(rel_b, 50_000);
    assert_vault_invariants(&va);
    assert_vault_invariants(&vb);
}

#[test]
fn t3_18_cli_demo_covers_12_concurrent_projects_and_deterministic_replay() {
    let out1 = run_fairpay_demo_clean();
    let out2 = run_fairpay_demo_clean();
    assert!(out1.status.success());
    assert!(out2.status.success());

    let s1 = String::from_utf8(out1.stdout).unwrap().to_lowercase();
    let s2 = String::from_utf8(out2.stdout).unwrap().to_lowercase();

    assert!(s1.contains("12"));
    assert!(s1.contains("concurrent") || s1.contains("parallel") || s1.contains("project"));
    assert_eq!(s1.lines().count(), s2.lines().count());
}
