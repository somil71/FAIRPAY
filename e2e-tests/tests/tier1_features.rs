use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use fairpay_core::{
    allocate_from_bps, ArtifactVerifier, BucketStatus, Clock, ConcurrentCoordinator, CoreError,
    DisputeConfig, EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft,
    Money, NegotiationSession, NegotiationStatus, SettlementAdapter, Sha256ArtifactVerifier,
    TimestampSecs, VerificationMethod, VerificationReport, VerificationRequest,
    DEFAULT_REVIEW_WINDOW_SECS, MAX_REVIEW_WINDOW_SECS, MIN_REVIEW_WINDOW_SECS,
};

// ============================================================================
// Self-Contained Opaque-Box Helpers & NIST SHA-256 Vectors
// ============================================================================

#[allow(dead_code)]
const BYTES_EMPTY: &[u8] = b"";
#[allow(dead_code)]
const HASH_EMPTY: [u8; 32] = [
    0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24,
    0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
];

const BYTES_ABC: &[u8] = b"abc";
const HASH_ABC: [u8; 32] = [
    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
    0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
];

#[allow(dead_code)]
const HASH_ALT: [u8; 32] = [
    0x24, 0x8d, 0x6a, 0x61, 0xd2, 0x06, 0x38, 0xb8, 0xe5, 0xc0, 0x26, 0x93, 0x0c, 0x3e, 0x60, 0x39,
    0xa3, 0x3c, 0xe4, 0x59, 0x64, 0xff, 0x21, 0x67, 0xf6, 0xec, 0xed, 0xd4, 0x19, 0xdb, 0x06, 0xc1,
];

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
        "plain-English money containers must sum exactly to total_deposited"
    );
    if vault.receipts_len() > 0 {
        assert!(
            vault.verify_receipt_chain(),
            "hash-chained ledger receipts must verify cleanly"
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

struct SlowVerifierWrapper {
    slow_project_id: String,
    delay: Duration,
    inner: Sha256ArtifactVerifier,
}

impl ArtifactVerifier for SlowVerifierWrapper {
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
        self.inner.verify(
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

fn run_fairpay_demo(args: &[&str]) -> Output {
    let bin = demo_binary_path();
    Command::new(&bin)
        .args(args)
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
// F1: Plain-English Money Containers & Accounting (6 Tests)
// ============================================================================

#[test]
fn tier1_f1_full_upfront_initial_containers() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            60_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            40_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f1-01", FundingMode::FullUpfront, ms, 1_000);
    let vault = EscrowVault::create_from_agreed("p1-f1-1", &mut session, 100_000, 1_000, &adapter)
        .expect("FullUpfront vault creation should succeed");

    assert_eq!(vault.bucket_count(), 2);
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_agreed_budget(), 100_000);
    assert_eq!(vault.total_deposited(), 100_000);
    assert_eq!(vault.total_locked(), 100_000);
    assert_eq!(vault.total_released(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_eq!(vault.total_refunded(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f1_milestone_gated_partial_initial_containers() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            30_000,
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
        make_draft(
            "M2",
            20_000,
            30_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f1-02", FundingMode::MilestoneGated, ms, 1_000);
    let vault = EscrowVault::create_from_agreed("p1-f1-2", &mut session, 30_000, 1_000, &adapter)
        .expect("MilestoneGated partial initial deposit should succeed");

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
    assert_eq!(vault.total_agreed_budget(), 100_000);
    assert_eq!(vault.total_deposited(), 30_000);
    assert_eq!(vault.total_locked(), 30_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f1_release_moves_locked_to_released() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            60_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            40_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f1-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p1-f1-3", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_050).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_100).unwrap();
    let payout = vault
        .approve_and_release(0, "client", 1_200, &adapter)
        .unwrap();

    assert_eq!(payout, 60_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_locked(), 40_000);
    assert_eq!(vault.total_released(), 60_000);
    assert_eq!(vault.total_deposited(), 100_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f1_dispute_hold_container_accounting() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f1-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p1-f1-4", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let cfg = default_dispute_cfg(5_000);
    let (undisputed, held) = vault
        .raise_dispute(0, "client", 4_000, 5_000, "arb", &cfg, 1_300, &adapter)
        .unwrap();

    assert_eq!(undisputed, 60_000);
    assert_eq!(held, 40_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(vault.total_released(), 60_000);
    assert!(vault.total_dispute_hold() >= 40_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f1_cancel_unstarted_moves_locked_to_refunded() {
    let adapter = InMemoryLedgerAdapter::new();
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
    let mut session = agree_session("s-f1-05", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p1-f1-5", &mut session, 100_000, 1_000, &adapter).unwrap();

    let refunded = vault
        .cancel_unstarted_project("client", 1_100, &adapter)
        .unwrap();

    assert_eq!(refunded, 100_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::Refunded);
    assert_eq!(vault.total_refunded(), 100_000);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_released(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f1_independent_multi_bucket_states() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            10_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            10_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M2",
            10_000,
            30_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f1-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p1-f1-6", &mut session, 30_000, 1_000, &adapter).unwrap();

    // M0 -> Released
    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    // M1 -> InReview
    vault.start_milestone(1, "dev", 1_400).unwrap();
    vault.submit_deliverable(1, "dev", HASH_ALT, 1_500).unwrap();

    // M2 -> InProgress
    vault.start_milestone(2, "dev", 1_600).unwrap();

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.bucket_status(2).unwrap(), BucketStatus::InProgress);
    assert_eq!(vault.total_released(), 10_000);
    assert_eq!(vault.total_locked(), 20_000);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F3: Deterministic Off-Chain Ledger + Adapter (6 Tests)
// ============================================================================

#[test]
fn tier1_f3_in_memory_adapter_zero_cost_lifecycle() {
    let adapter = InMemoryLedgerAdapter::new();
    let clock = ManualClock::new(1_000);
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f3-01", FundingMode::FullUpfront, ms, clock.now());
    let mut vault =
        EscrowVault::create_from_agreed("p1-f3-1", &mut session, 50_000, clock.now(), &adapter)
            .unwrap();

    clock.advance(100);
    vault.start_milestone(0, "dev", clock.now()).unwrap();
    clock.advance(200);
    vault
        .submit_deliverable(0, "dev", HASH_ABC, clock.now())
        .unwrap();
    clock.advance(50);
    let payout = vault
        .approve_and_release(0, "client", clock.now(), &adapter)
        .unwrap();

    assert_eq!(payout, 50_000);
    assert!(vault.receipts_len() >= 2);
    assert!(vault.verify_receipt_chain());
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f3_receipt_chain_grows_on_financial_events() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            25_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            25_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f3-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p1-f3-2", &mut session, 50_000, 1_000, &adapter).unwrap();

    let r0 = vault.receipts_len();
    assert!(r0 >= 1);
    assert!(vault.verify_receipt_chain());

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();
    let r1 = vault.receipts_len();
    assert!(r1 > r0);
    assert!(vault.verify_receipt_chain());

    vault.start_milestone(1, "dev", 1_400).unwrap();
    vault.submit_deliverable(1, "dev", HASH_ALT, 1_500).unwrap();
    vault
        .approve_and_release(1, "client", 1_600, &adapter)
        .unwrap();
    let r2 = vault.receipts_len();
    assert!(r2 > r1);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f3_manual_clock_deterministic_replay() {
    fn run_once() -> (Money, Money, usize, BucketStatus) {
        let adapter = InMemoryLedgerAdapter::new();
        let clock = ManualClock::new(5_000);
        let ms = vec![make_draft(
            "M0",
            45_000,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        )];
        let mut session = agree_session("s-f3-03", FundingMode::MilestoneGated, ms, clock.now());
        let mut vault =
            EscrowVault::create_from_agreed("p1-f3-3", &mut session, 45_000, clock.now(), &adapter)
                .unwrap();

        clock.advance(100);
        vault.start_milestone(0, "dev", clock.now()).unwrap();
        clock.advance(200);
        vault
            .submit_deliverable(0, "dev", HASH_ABC, clock.now())
            .unwrap();
        clock.advance(DEFAULT_REVIEW_WINDOW_SECS);
        vault
            .auto_release_expired(0, clock.now(), &adapter)
            .unwrap();

        assert_vault_invariants(&vault);
        (
            vault.total_deposited(),
            vault.total_released(),
            vault.receipts_len(),
            vault.bucket_status(0).unwrap(),
        )
    }

    let first = run_once();
    let second = run_once();
    assert_eq!(first, second);
    assert_eq!(first.0, 45_000);
    assert_eq!(first.1, 45_000);
    assert_eq!(first.3, BucketStatus::Released);
}

#[test]
fn tier1_f3_spy_adapter_captures_exact_calls() {
    let spy = SpySettlementAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            30_000,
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
    let mut session = agree_session("s-f3-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p-spy", &mut session, 80_000, 1_000, &spy).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    vault.approve_and_release(0, "client", 1_300, &spy).unwrap();

    vault.start_milestone(1, "dev", 1_400).unwrap();
    vault.submit_deliverable(1, "dev", HASH_ALT, 1_500).unwrap();
    vault
        .auto_release_expired(1, 1_500 + DEFAULT_REVIEW_WINDOW_SECS, &spy)
        .unwrap();

    let deposits = spy.deposits.lock().unwrap();
    let payouts = spy.payouts.lock().unwrap();
    assert_eq!(deposits.len(), 1);
    assert_eq!(
        deposits[0],
        ("p-spy".to_string(), "client".to_string(), 80_000)
    );
    assert_eq!(payouts.len(), 2);
    assert_eq!(payouts[0].0, "p-spy");
    assert_eq!(payouts[0].1, "dev");
    assert_eq!(payouts[0].2, 30_000);
    assert_eq!(payouts[1].0, "p-spy");
    assert_eq!(payouts[1].1, "dev");
    assert_eq!(payouts[1].2, 50_000);

    let total_paid: Money = payouts.iter().map(|p| p.2).sum();
    assert_eq!(total_paid, vault.total_released());
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f3_shared_adapter_isolates_multiple_projects() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms_a = vec![make_draft(
        "Alpha-M0",
        40_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let ms_b = vec![make_draft(
        "Beta-M0",
        70_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_a = agree_session("s-alpha", FundingMode::FullUpfront, ms_a, 1_000);
    let mut sess_b = agree_session("s-beta", FundingMode::FullUpfront, ms_b, 1_000);

    let mut alpha =
        EscrowVault::create_from_agreed("proj-alpha", &mut sess_a, 40_000, 1_000, &adapter)
            .unwrap();
    let mut beta =
        EscrowVault::create_from_agreed("proj-beta", &mut sess_b, 70_000, 1_000, &adapter).unwrap();

    alpha.start_milestone(0, "dev", 1_100).unwrap();
    alpha.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    alpha
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    beta.cancel_unstarted_project("client", 1_400, &adapter)
        .unwrap();

    assert_eq!(alpha.total_released(), 40_000);
    assert_eq!(alpha.total_refunded(), 0);
    assert_eq!(beta.total_refunded(), 70_000);
    assert_eq!(beta.total_released(), 0);
    assert_vault_invariants(&alpha);
    assert_vault_invariants(&beta);
}

#[test]
fn tier1_f3_dispute_ruling_records_adapter_payout_and_refund() {
    let spy = SpySettlementAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f3-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p-f3-6", &mut session, 100_000, 1_000, &spy).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let cfg = default_dispute_cfg(5_000);
    let (undisp, held) = vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_300, &spy)
        .unwrap();
    assert_eq!(undisp, 0);
    assert_eq!(held, 100_000);

    vault.submit_evidence(0, "client", HASH_ABC, 1_400).unwrap();
    vault.submit_evidence(0, "dev", HASH_ALT, 1_500).unwrap();
    vault.submit_ruling(0, "arb1", 6_000, 2_000).unwrap();

    let (d1, c1) = vault
        .acknowledge_or_finalize_ruling(0, "client", 2_010, &spy)
        .unwrap();
    let (d2, c2) = if vault.bucket_status(0).unwrap() != BucketStatus::Settled {
        vault
            .acknowledge_or_finalize_ruling(0, "dev", 2_020, &spy)
            .unwrap()
    } else {
        (0, 0)
    };
    let dev_award = d1 + d2;
    let client_refund = c1 + c2;

    assert!(dev_award >= 60_000);
    assert!(client_refund >= 40_000);
    assert!(!spy.payouts.lock().unwrap().is_empty());
    assert!(!spy.refunds.lock().unwrap().is_empty());
    assert_vault_invariants(&vault);
}

// ============================================================================
// F6: Cost Negotiation State Machine (6 Tests)
// ============================================================================

#[test]
fn tier1_f6_client_propose_dev_accept() {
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
    let mut session = NegotiationSession::propose(
        "neg-1",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        4,
        3_600,
        1_000,
    )
    .unwrap();

    assert_eq!(session.status(), NegotiationStatus::Proposed);
    assert_eq!(session.active_turn(), "dev");
    assert_eq!(session.total_budget(), 100_000);

    let hash = session.current_terms_hash();
    let accepted = session.accept("dev", hash, 1_100).unwrap();
    assert_eq!(accepted, hash);
    assert_eq!(session.status(), NegotiationStatus::Agreed);
    assert!(session.history_len() >= 1);
}

#[test]
fn tier1_f6_dev_propose_client_accept() {
    let ms = vec![make_draft(
        "M0",
        75_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "neg-2",
        "client",
        "dev",
        "dev",
        "USD",
        FundingMode::FullUpfront,
        ms,
        4,
        3_600,
        1_000,
    )
    .unwrap();

    assert_eq!(session.status(), NegotiationStatus::Proposed);
    assert_eq!(session.active_turn(), "client");
    assert_eq!(session.client_id(), "client");
    assert_eq!(session.developer_id(), "dev");
    assert_eq!(session.total_budget(), 75_000);

    let hash = session.current_terms_hash();
    session.accept("client", hash, 1_050).unwrap();
    assert_eq!(session.status(), NegotiationStatus::Agreed);
}

#[test]
fn tier1_f6_multi_round_counter_and_accept() {
    let ms0 = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "neg-3",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms0,
        5,
        3_600,
        1_000,
    )
    .unwrap();
    let h0 = session.current_terms_hash();

    let ms1 = vec![make_draft(
        "M0",
        120_000,
        15_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let h1 = session
        .counter("dev", FundingMode::MilestoneGated, ms1, 3_600, 1_100)
        .unwrap();
    assert_ne!(h1, h0);
    assert_eq!(session.status(), NegotiationStatus::Countered);
    assert_eq!(session.active_turn(), "client");

    let ms2 = vec![make_draft(
        "M0",
        110_000,
        15_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let h2 = session
        .counter("client", FundingMode::FullUpfront, ms2, 3_600, 1_200)
        .unwrap();
    assert_ne!(h2, h1);
    assert_eq!(session.status(), NegotiationStatus::Countered);
    assert_eq!(session.active_turn(), "dev");

    session.accept("dev", h2, 1_300).unwrap();
    assert_eq!(session.status(), NegotiationStatus::Agreed);
    assert_eq!(session.funding_mode(), FundingMode::FullUpfront);
    assert_eq!(session.total_budget(), 110_000);
    assert!(session.round_count() >= 2);
    assert!(session.history_len() >= 3);
}

#[test]
fn tier1_f6_counterparty_rejects_offer() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "neg-4",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        3,
        3_600,
        1_000,
    )
    .unwrap();

    session.reject("dev", 1_200).unwrap();
    assert_eq!(session.status(), NegotiationStatus::Rejected);
    assert_eq!(session.milestones().len(), 1);
}

#[test]
fn tier1_f6_initiator_withdraws_pending_offer() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "neg-5",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        3,
        3_600,
        1_000,
    )
    .unwrap();

    session.withdraw("client", 1_200).unwrap();
    assert_eq!(session.status(), NegotiationStatus::Withdrawn);
    assert_eq!(session.total_budget(), 50_000);
}

#[test]
fn tier1_f6_agreed_transitions_to_locked() {
    let ms = vec![make_draft(
        "M0",
        40_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session_a = agree_session("neg-6a", FundingMode::FullUpfront, ms.clone(), 1_000);
    let h_before = session_a.current_terms_hash();
    session_a.mark_locked(1_300).unwrap();
    assert_eq!(session_a.status(), NegotiationStatus::Locked);
    assert_eq!(session_a.current_terms_hash(), h_before);

    let adapter = InMemoryLedgerAdapter::new();
    let mut session_b = agree_session("neg-6b", FundingMode::FullUpfront, ms, 1_000);
    let _vault =
        EscrowVault::create_from_agreed("p-lock-b", &mut session_b, 40_000, 1_300, &adapter)
            .unwrap();
    assert_eq!(session_b.status(), NegotiationStatus::Locked);
}

// ============================================================================
// F7: Milestone Spec, Exact Allocation & Funding Modes (6 Tests)
// ============================================================================

#[test]
fn tier1_f7_allocate_from_bps_even_split() {
    let alloc = allocate_from_bps(100_000, &[5_000, 3_000, 2_000]).unwrap();
    assert_eq!(alloc, vec![50_000, 30_000, 20_000]);
    assert_eq!(alloc.iter().sum::<Money>(), 100_000);
}

#[test]
fn tier1_f7_allocate_from_bps_prime_remainder_safe() {
    let alloc = allocate_from_bps(10_003, &[3_333, 3_333, 3_334]).unwrap();
    assert_eq!(alloc.len(), 3);
    assert!(alloc.iter().all(|&x| x > 0));
    assert_eq!(alloc.iter().sum::<Money>(), 10_003);
}

#[test]
fn tier1_f7_full_upfront_funds_all_buckets() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            20_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            30_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M2",
            50_000,
            30_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f7-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p7-full", &mut session, 100_000, 1_000, &adapter).unwrap();

    for i in 0..3 {
        assert_eq!(
            vault.bucket_status(i).unwrap(),
            BucketStatus::FundedPendingWork
        );
        vault.start_milestone(i, "dev", 1_100 + i as u64).unwrap();
    }
    assert_eq!(vault.total_deposited(), 100_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f7_milestone_gated_incremental_funding() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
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
            60_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f7-04", FundingMode::MilestoneGated, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p7-gated", &mut session, 40_000, 1_000, &adapter).unwrap();

    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(vault.total_deposited(), 40_000);

    vault
        .fund_milestone(1, 60_000, "client", 2_000, &adapter)
        .unwrap();
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_deposited(), 100_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f7_verification_methods_and_review_window_bounds() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0-Timeout",
            25_000,
            10_000,
            MIN_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1-Hash",
            25_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        ),
        make_draft(
            "M2-Repo",
            50_000,
            30_000,
            MAX_REVIEW_WINDOW_SECS,
            VerificationMethod::RepoCommitCheck,
            None,
        ),
    ];
    let mut session = agree_session("s-f7-05", FundingMode::FullUpfront, ms, 1_000);
    let vault =
        EscrowVault::create_from_agreed("p7-methods", &mut session, 100_000, 1_000, &adapter)
            .unwrap();

    assert_eq!(vault.bucket_count(), 3);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f7_milestone_gated_sequential_fund_work_release() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            25_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            75_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f7-06", FundingMode::MilestoneGated, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p7-seq", &mut session, 0, 1_000, &adapter).unwrap();

    vault
        .fund_milestone(0, 25_000, "client", 1_100, &adapter)
        .unwrap();
    vault.start_milestone(0, "dev", 1_200).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_300).unwrap();
    let p0 = vault
        .approve_and_release(0, "client", 1_400, &adapter)
        .unwrap();
    assert_eq!(p0, 25_000);

    vault
        .fund_milestone(1, 75_000, "client", 1_500, &adapter)
        .unwrap();
    vault.start_milestone(1, "dev", 1_600).unwrap();
    vault.submit_deliverable(1, "dev", HASH_ALT, 1_700).unwrap();
    let p1 = vault
        .approve_and_release(1, "client", 1_800, &adapter)
        .unwrap();
    assert_eq!(p1, 75_000);

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::Released);
    assert_eq!(vault.total_deposited(), 100_000);
    assert_eq!(vault.total_released(), 100_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F8: Escrow Conservation & Anti-Clawback Guards (6 Tests)
// ============================================================================

#[test]
fn tier1_f8_conservation_invariant_every_step() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            45_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            55_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f8-01", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-cons", &mut session, 100_000, 1_000, &adapter).unwrap();
    assert_vault_invariants(&vault);

    vault.start_milestone(0, "dev", 1_100).unwrap();
    assert_vault_invariants(&vault);

    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    assert_vault_invariants(&vault);

    vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();
    assert_vault_invariants(&vault);

    vault.start_milestone(1, "dev", 1_400).unwrap();
    assert_vault_invariants(&vault);

    vault.submit_deliverable(1, "dev", HASH_ALT, 1_500).unwrap();
    assert_vault_invariants(&vault);

    vault
        .approve_and_release(1, "client", 1_600, &adapter)
        .unwrap();
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f8_cancel_unstarted_project_full_refund() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        120_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f8-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-cancel", &mut session, 120_000, 1_000, &adapter)
            .unwrap();

    let refund = vault
        .cancel_unstarted_project("client", 1_500, &adapter)
        .unwrap();
    assert_eq!(refund, 120_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(vault.total_refunded(), 120_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f8_in_progress_one_way_lock_succeeds() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f8-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-lock", &mut session, 50_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_eq!(vault.total_locked(), 50_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f8_approve_releases_exact_bucket_allocation() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            33_333,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            66_667,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f8-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-exact", &mut session, 100_000, 1_000, &adapter)
            .unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    let released = vault
        .approve_and_release(0, "client", 1_500, &adapter)
        .unwrap();

    assert_eq!(released, 33_333);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_released(), 33_333);
    assert_eq!(vault.total_locked(), 66_667);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f8_submit_deliverable_artifact_hash_match() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut session = agree_session("s-f8-05", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-hash", &mut session, 50_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);

    let paid = vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();
    assert_eq!(paid, 50_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f8_full_multi_milestone_drain_to_released() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            10_000,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            20_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M2",
            30_000,
            30_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M3",
            40_000,
            40_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut session = agree_session("s-f8-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p8-drain", &mut session, 100_000, 1_000, &adapter)
            .unwrap();

    for i in 0..4 {
        vault.start_milestone(i, "dev", 1_100 + i as u64).unwrap();
        vault
            .submit_deliverable(i, "dev", HASH_ABC, 1_200 + i as u64)
            .unwrap();
        vault
            .approve_and_release(i, "client", 1_300 + i as u64, &adapter)
            .unwrap();
        assert_eq!(vault.bucket_status(i).unwrap(), BucketStatus::Released);
    }

    assert_eq!(vault.total_released(), 100_000);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_eq!(vault.total_refunded(), 0);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F9: Conflict Resolution & Timeout Matrix (7 Tests)
// ============================================================================

#[test]
fn tier1_f9_stalled_client_auto_release_after_review_window() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-01", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-auto", &mut session, 50_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 5_000).unwrap();
    vault
        .submit_deliverable(0, "dev", HASH_ABC, 10_000)
        .unwrap();

    let released = vault
        .auto_release_expired(0, 10_000 + DEFAULT_REVIEW_WINDOW_SECS, &adapter)
        .unwrap();
    assert_eq!(released, 50_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(vault.total_released(), 50_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_partial_dispute_immediate_undisputed_release() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-part", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(2_000);
    let (undisputed, held) = vault
        .raise_dispute(0, "client", 3_000, 2_000, "arb1", &cfg, 1_100, &adapter)
        .unwrap();

    assert_eq!(undisputed, 70_000);
    assert_eq!(held, 30_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(vault.total_released(), 70_000);
    assert!(vault.total_dispute_hold() >= 30_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_full_dispute_evidence_ruling_finalize() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-full", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_100, &adapter)
        .unwrap();
    vault.submit_evidence(0, "client", HASH_ABC, 1_200).unwrap();
    vault.submit_evidence(0, "dev", HASH_ALT, 1_300).unwrap();
    let t_rule = 2_000;
    vault.submit_ruling(0, "arb1", 6_000, t_rule).unwrap();

    let (d1, c1) = vault
        .acknowledge_or_finalize_ruling(0, "client", t_rule + 10, &adapter)
        .unwrap();
    let (d2, c2) = if vault.bucket_status(0).unwrap() != BucketStatus::Settled {
        vault
            .acknowledge_or_finalize_ruling(0, "dev", t_rule + 20, &adapter)
            .unwrap()
    } else {
        (0, 0)
    };
    let dev_award = d1 + d2;
    let client_refund = c1 + c2;

    assert!(dev_award >= 60_000);
    assert!(client_refund >= 40_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_arbitrator_timeout_escalation_to_fallback() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-esc", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    let t_disp = 1_100;
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, t_disp, &adapter)
        .unwrap();

    let t_past_arb = t_disp + cfg.arbitration_window_secs + 1;
    vault
        .escalate_arbitrator_timeout(0, "dev", "arb2", t_past_arb)
        .unwrap();

    let t_rule = t_past_arb + 100;
    vault.submit_ruling(0, "arb2", 8_000, t_rule).unwrap();

    let (d1, c1) = vault
        .acknowledge_or_finalize_ruling(0, "dev", t_rule + 10, &adapter)
        .unwrap();
    let (d2, c2) = if vault.bucket_status(0).unwrap() != BucketStatus::Settled {
        vault
            .acknowledge_or_finalize_ruling(0, "client", t_rule + 20, &adapter)
            .unwrap()
    } else {
        (0, 0)
    };

    assert!(d1 + d2 >= 80_000);
    assert!(c1 + c2 >= 20_000);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_permissionless_post_signature_deadline_finalize() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-05", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-perm", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_100, &adapter)
        .unwrap();

    let t_rule = 2_000;
    vault.submit_ruling(0, "arb1", 7_500, t_rule).unwrap();

    let (dev_award, client_refund) = vault
        .acknowledge_or_finalize_ruling(0, "dev", t_rule + cfg.signature_window_secs, &adapter)
        .unwrap();

    assert!(dev_award >= 75_000);
    assert!(client_refund >= 25_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_developer_abandonment_refund_after_grace() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        60_000,
        5_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-aband", &mut session, 60_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    let refund = vault
        .claim_abandonment_refund(0, "client", 172_800, 5_000 + 172_800, &adapter)
        .unwrap();

    assert_eq!(refund, 60_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(vault.total_refunded(), 60_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier1_f9_mutual_cancel_splits_funds() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = agree_session("s-f9-07", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p9-mut", &mut session, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault
        .propose_mutual_cancel(0, "client", 3_500, 2_000)
        .unwrap();
    let (dev_amt, client_amt) = vault
        .accept_mutual_cancel(0, "dev", 2_100, &adapter)
        .unwrap();

    assert_eq!(dev_amt, 35_000);
    assert_eq!(client_amt, 65_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(vault.total_released(), 35_000);
    assert_eq!(vault.total_refunded(), 65_000);
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F10: Concurrent Milestone Verification (10+ Projects) (6 Tests)
// ============================================================================

#[test]
fn tier1_f10_sha256_artifact_verifier_match() {
    let verifier = Sha256ArtifactVerifier;
    let report = verifier
        .verify("p10-1", 0, BYTES_ABC, Some(HASH_ABC))
        .expect("matching SHA-256 bytes should verify");
    assert!(report.passed);

    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut sess = agree_session("s-10-1", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p10-1", &mut sess, 50_000, 1_000, adapter.as_ref())
            .unwrap();
    vault.start_milestone(0, "dev", 1_050).unwrap();
    coord.register_project(vault).unwrap();

    let res = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "p10-1".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert_eq!(res.len(), 1);
    let out = res[0].as_ref().unwrap();
    assert!(out.passed);
    assert_eq!(out.new_status, BucketStatus::Released);
    assert_eq!(out.released_amount, 50_000);
}

#[test]
fn tier1_f10_register_and_snapshot_project() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms = vec![make_draft(
        "M0",
        80_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut sess = agree_session("s-10-snap", FundingMode::FullUpfront, ms, 1_000);
    let vault =
        EscrowVault::create_from_agreed("p10-snap", &mut sess, 80_000, 1_000, adapter.as_ref())
            .unwrap();
    coord.register_project(vault).unwrap();

    let snap = coord.get_project_snapshot("p10-snap").unwrap();
    assert_eq!(snap, (80_000, 80_000, 0, 0, 0));
}

#[test]
fn tier1_f10_concurrent_12_projects_verify_and_auto_release() {
    let spy = Arc::new(SpySettlementAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(spy.clone(), clock);

    let mut requests = Vec::new();
    for i in 0..12 {
        let pid = format!("proj-{i:02}");
        let budget = 10_000 + (i as Money) * 1_000;
        let ms = vec![make_draft(
            "M0",
            budget,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        )];
        let mut sess = agree_session(&format!("s-10-{i:02}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, budget, 1_000, spy.as_ref()).unwrap();
        vault.start_milestone(0, "dev", 1_050).unwrap();
        coord.register_project(vault).unwrap();

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 12);

    for (i, res) in outcomes.into_iter().enumerate() {
        let out = res.expect("every project verification should succeed");
        let expected_budget = 10_000 + (i as Money) * 1_000;
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
        assert_eq!(out.released_amount, expected_budget);

        let snap = coord.get_project_snapshot(&format!("proj-{i:02}")).unwrap();
        assert_eq!(snap, (expected_budget, 0, 0, expected_budget, 0));
    }

    assert_eq!(spy.payouts.lock().unwrap().len(), 12);
}

#[test]
fn tier1_f10_slow_project_does_not_block_other_11_projects() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut requests = Vec::new();
    for i in 0..12 {
        let pid = format!("proj-{i:02}");
        let budget = 20_000 + (i as Money) * 500;
        let ms = vec![make_draft(
            "M0",
            budget,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        )];
        let mut sess = agree_session(&format!("s-slow-{i}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, budget, 1_000, adapter.as_ref())
                .unwrap();
        vault.start_milestone(0, "dev", 1_050).unwrap();
        coord.register_project(vault).unwrap();

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
    }

    let slow_verifier = Arc::new(SlowVerifierWrapper {
        slow_project_id: "proj-00".to_string(),
        delay: Duration::from_millis(250),
        inner: Sha256ArtifactVerifier,
    });

    let started = Instant::now();
    let outcomes = coord.verify_batch_concurrent(requests, slow_verifier);
    let wall = started.elapsed();

    assert_eq!(outcomes.len(), 12);
    assert!(
        wall < Duration::from_millis(1_500),
        "concurrent batch took {:?}, indicating serialized blocking",
        wall
    );

    let slow_out = outcomes[0].as_ref().unwrap();
    assert!(slow_out.passed);
    assert!(slow_out.elapsed_micros >= 200_000);

    for i in 1..12 {
        let fast_out = outcomes[i].as_ref().unwrap();
        assert!(fast_out.passed);
        assert!(
            fast_out.elapsed_micros < 150_000,
            "fast project {} took {} us, blocked by slow project",
            i,
            fast_out.elapsed_micros
        );
        let expected_budget = 20_000 + (i as Money) * 500;
        let snap = coord.get_project_snapshot(&format!("proj-{i:02}")).unwrap();
        assert_eq!(snap, (expected_budget, 0, 0, expected_budget, 0));
    }
}

#[test]
fn tier1_f10_mixed_auto_release_and_manual_review_batch() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut requests = Vec::new();
    for i in 0..12 {
        let pid = format!("mix-{i:02}");
        let ms = vec![make_draft(
            "M0",
            30_000,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        )];
        let mut sess = agree_session(&format!("s-mix-{i}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, 30_000, 1_000, adapter.as_ref())
                .unwrap();
        vault.start_milestone(0, "dev", 1_050).unwrap();
        coord.register_project(vault).unwrap();

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: i < 6,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 12);

    for (i, res) in outcomes.into_iter().enumerate() {
        let out = res.unwrap();
        assert!(out.passed);
        let snap = coord.get_project_snapshot(&format!("mix-{i:02}")).unwrap();
        if i < 6 {
            assert_eq!(out.new_status, BucketStatus::Released);
            assert_eq!(out.released_amount, 30_000);
            assert_eq!(snap, (30_000, 0, 0, 30_000, 0));
        } else {
            assert_eq!(out.new_status, BucketStatus::InReview);
            assert_eq!(out.released_amount, 0);
            assert_eq!(snap, (30_000, 30_000, 0, 0, 0));
        }
    }
}

#[test]
fn tier1_f10_multi_milestone_sequential_concurrent_batches() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut batch1 = Vec::new();
    let mut batch2 = Vec::new();

    for i in 0..10 {
        let pid = format!("seq-{i:02}");
        let ms = vec![
            make_draft(
                "M0",
                15_000,
                50_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ArtifactHashMatch,
                Some(HASH_ABC),
            ),
            make_draft(
                "M1",
                25_000,
                60_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ArtifactHashMatch,
                Some(HASH_ABC),
            ),
        ];
        let mut sess = agree_session(&format!("s-seq-{i}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, 40_000, 1_000, adapter.as_ref())
                .unwrap();
        vault.start_milestone(0, "dev", 1_050).unwrap();
        vault.start_milestone(1, "dev", 1_060).unwrap();
        coord.register_project(vault).unwrap();

        batch1.push(VerificationRequest {
            project_id: pid.clone(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
        batch2.push(VerificationRequest {
            project_id: pid,
            milestone_index: 1,
            caller_id: "dev".to_string(),
            deliverable_bytes: BYTES_ABC.to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
    }

    let verifier = Arc::new(Sha256ArtifactVerifier);
    let out1 = coord.verify_batch_concurrent(batch1, verifier.clone());
    assert!(out1
        .iter()
        .all(|r| matches!(r, Ok(o) if o.passed && o.new_status == BucketStatus::Released && o.released_amount == 15_000)));

    let out2 = coord.verify_batch_concurrent(batch2, verifier);
    assert!(out2
        .iter()
        .all(|r| matches!(r, Ok(o) if o.passed && o.new_status == BucketStatus::Released && o.released_amount == 25_000)));

    for i in 0..10 {
        let snap = coord.get_project_snapshot(&format!("seq-{i:02}")).unwrap();
        assert_eq!(snap, (40_000, 0, 0, 40_000, 0));
    }
}

// ============================================================================
// F11: Zero-Cost CLI Simulation (`fairpay-demo`) (5 Tests)
// ============================================================================

#[test]
fn tier1_f11_demo_cli_exits_zero_clean_stderr() {
    let output = run_fairpay_demo(&[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fairpay-demo must exit 0; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("panicked"),
        "stderr contained panic: {stderr}"
    );
    assert!(!stdout.trim().is_empty(), "stdout must not be empty");
}

#[test]
fn tier1_f11_demo_cli_prints_negotiation_and_money_containers() {
    let output = run_fairpay_demo(&[]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();

    assert!(
        stdout.contains("negotiat") || stdout.contains("agree"),
        "stdout missing negotiation summary: {stdout}"
    );
    assert!(
        stdout.contains("escrow") || stdout.contains("vault"),
        "stdout missing escrow/vault container summary: {stdout}"
    );
    assert!(
        stdout.contains("milestone") && (stdout.contains("release") || stdout.contains("payout")),
        "stdout missing milestone release summary: {stdout}"
    );
}

#[test]
fn tier1_f11_demo_cli_prints_12_concurrent_projects() {
    let output = run_fairpay_demo(&[]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();

    assert!(
        stdout.contains("12")
            && (stdout.contains("concurrent")
                || stdout.contains("parallel")
                || stdout.contains("project")),
        "stdout must demonstrate 12 concurrent projects: {stdout}"
    );
}

#[test]
fn tier1_f11_demo_cli_prints_conflict_and_clawback_defense() {
    let output = run_fairpay_demo(&[]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();

    assert!(
        stdout.contains("withdraw") || stdout.contains("clawback") || stdout.contains("block"),
        "stdout missing improper withdrawal guard: {stdout}"
    );
    assert!(
        stdout.contains("dispute") || stdout.contains("conflict") || stdout.contains("ruling"),
        "stdout missing dispute resolution demonstration: {stdout}"
    );
}

#[test]
fn tier1_f11_demo_cli_reports_zero_cost_and_is_repeatable() {
    let out1 = run_fairpay_demo(&[]);
    let out2 = run_fairpay_demo(&[]);
    assert!(out1.status.success());
    assert!(out2.status.success());

    let s1 = String::from_utf8_lossy(&out1.stdout).to_lowercase();
    let s2 = String::from_utf8_lossy(&out2.stdout).to_lowercase();

    for s in [&s1, &s2] {
        assert!(
            s.contains("$0")
                || s.contains("0 gas")
                || s.contains("zero")
                || s.contains("off-chain"),
            "stdout must indicate $0 / off-chain zero-gas execution: {s}"
        );
    }
    assert_eq!(s1.lines().count(), s2.lines().count());
}
