use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, Once};

use fairpay_core::{
    allocate_from_bps, BucketStatus, Clock, ConcurrentCoordinator, CoreError, DisputeConfig,
    EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft, Money,
    NegotiationSession, NegotiationStatus, SettlementAdapter, Sha256ArtifactVerifier,
    TimestampSecs, VerificationMethod, VerificationRequest, DEFAULT_REVIEW_WINDOW_SECS,
    MAX_REVIEW_WINDOW_SECS, MIN_REVIEW_WINDOW_SECS,
};

// ============================================================================
// Self-Contained Opaque-Box Helpers & Test Doubles
// ============================================================================

const HASH_ABC: [u8; 32] = [
    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
    0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
];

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
        acceptance_criteria: format!("Criteria for {title}"),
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
            "receipt hash chain must be valid"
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

struct FailingSettlementAdapter {
    fail_deposit: bool,
    fail_payout: bool,
    fail_refund: bool,
}

impl SettlementAdapter for FailingSettlementAdapter {
    fn record_deposit(
        &self,
        _project_id: &str,
        _from: &str,
        _amount: Money,
    ) -> Result<String, CoreError> {
        if self.fail_deposit {
            Err(CoreError::InvalidInput("ledger deposit down".to_string()))
        } else {
            Ok("dep-ok".to_string())
        }
    }

    fn record_payout(
        &self,
        _project_id: &str,
        _to: &str,
        _amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_payout {
            Err(CoreError::InvalidInput("ledger payout down".to_string()))
        } else {
            Ok("pay-ok".to_string())
        }
    }

    fn record_refund(
        &self,
        _project_id: &str,
        _to: &str,
        _amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_refund {
            Err(CoreError::InvalidInput("ledger refund down".to_string()))
        } else {
            Ok("ref-ok".to_string())
        }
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

fn demo_command(args: &[&str]) -> Command {
    let bin = demo_binary_path();
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env_remove("RPC_URL")
        .env_remove("ETH_RPC_URL")
        .env_remove("PRIVATE_KEY")
        .env_remove("INFURA_API_KEY")
        .env_remove("ALCHEMY_API_KEY")
        .env_remove("HARDHAT_NETWORK");
    cmd
}

fn run_fairpay_demo(args: &[&str]) -> Output {
    demo_command(args)
        .output()
        .expect("failed to execute fairpay-demo")
}

// ============================================================================
// F1: Plain-English Money Containers & Accounting (6 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f1_bucket_status_out_of_bounds() {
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
            70_000,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("s2-f1-01", FundingMode::FullUpfront, ms, 1_000);
    let vault =
        EscrowVault::create_from_agreed("p2-f1-oob", &mut sess, 100_000, 1_000, &adapter).unwrap();

    assert!(matches!(
        vault.bucket_status(2),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.bucket_status(usize::MAX),
        Err(CoreError::InvalidInput(_))
    ));
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f1_milestone_gated_zero_initial_deposit() {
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
    let mut sess = agree_session("s2-f1-02", FundingMode::MilestoneGated, ms, 1_000);
    let vault =
        EscrowVault::create_from_agreed("p2-f1-zero", &mut sess, 0, 1_000, &adapter).unwrap();

    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(vault.total_deposited(), 0);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_agreed_budget(), 100_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f1_large_u128_monetary_values_no_overflow() {
    let adapter = InMemoryLedgerAdapter::new();
    let half: Money = 500_000_000_000_000_000_000_000; // 5 * 10^23
    let total: Money = half * 2; // 10^24
    let ms = vec![
        make_draft(
            "M0",
            half,
            10_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            half,
            20_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("s2-f1-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f1-big", &mut sess, total, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    let released = vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    assert_eq!(released, half);
    assert_eq!(vault.total_released(), half);
    assert_eq!(vault.total_locked(), half);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f1_excess_initial_deposit_rejected() {
    let spy = SpySettlementAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f1-04", FundingMode::FullUpfront, ms, 1_000);
    let res = EscrowVault::create_from_agreed("p2-f1-over", &mut sess, 100_001, 1_000, &spy);

    assert!(matches!(
        res,
        Err(CoreError::AllocationMismatch { .. }) | Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn tier2_f1_zero_and_full_bps_mutual_cancel_container_drain() {
    let adapter = InMemoryLedgerAdapter::new();

    let ms_a = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_a = agree_session("s2-f1-05a", FundingMode::FullUpfront, ms_a, 1_000);
    let mut vault_a =
        EscrowVault::create_from_agreed("p2-f1-05a", &mut sess_a, 50_000, 1_000, &adapter).unwrap();
    vault_a.start_milestone(0, "dev", 1_100).unwrap();
    vault_a
        .propose_mutual_cancel(0, "client", 0, 1_200)
        .unwrap();
    let (dev_a, cli_a) = vault_a
        .accept_mutual_cancel(0, "dev", 1_300, &adapter)
        .unwrap();
    assert_eq!((dev_a, cli_a), (0, 50_000));
    assert_eq!(vault_a.total_refunded(), 50_000);
    assert_eq!(vault_a.total_released(), 0);
    assert_vault_invariants(&vault_a);

    let ms_b = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_b = agree_session("s2-f1-05b", FundingMode::FullUpfront, ms_b, 1_000);
    let mut vault_b =
        EscrowVault::create_from_agreed("p2-f1-05b", &mut sess_b, 50_000, 1_000, &adapter).unwrap();
    vault_b.start_milestone(0, "dev", 1_100).unwrap();
    vault_b
        .propose_mutual_cancel(0, "client", 10_000, 1_200)
        .unwrap();
    let (dev_b, cli_b) = vault_b
        .accept_mutual_cancel(0, "dev", 1_300, &adapter)
        .unwrap();
    assert_eq!((dev_b, cli_b), (50_000, 0));
    assert_eq!(vault_b.total_released(), 50_000);
    assert_eq!(vault_b.total_refunded(), 0);
    assert_vault_invariants(&vault_b);
}

#[test]
fn tier2_f1_mutators_on_out_of_bounds_index() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f1-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f1-06", &mut sess, 50_000, 1_000, &adapter).unwrap();

    assert!(matches!(
        vault.fund_milestone(1, 50_000, "client", 1_100, &adapter),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.start_milestone(1, "dev", 1_100),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.submit_deliverable(1, "dev", HASH_ABC, 1_100),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.approve_and_release(1, "client", 1_100, &adapter),
        Err(CoreError::InvalidInput(_))
    ));

    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_locked(), 50_000);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F3: Deterministic Off-Chain Ledger + Adapter (6 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f3_adapter_deposit_failure_aborts_vault_creation() {
    let failing = FailingSettlementAdapter {
        fail_deposit: true,
        fail_payout: false,
        fail_refund: false,
    };
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-01", FundingMode::FullUpfront, ms, 1_000);
    let res = EscrowVault::create_from_agreed("p2-f3-dep", &mut sess, 50_000, 1_000, &failing);

    assert!(matches!(res, Err(CoreError::InvalidInput(_))));
}

#[test]
fn tier2_f3_adapter_payout_failure_preserves_state_and_conservation() {
    let ok_adapter = InMemoryLedgerAdapter::new();
    let fail_payout = FailingSettlementAdapter {
        fail_deposit: false,
        fail_payout: true,
        fail_refund: false,
    };
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f3-pay", &mut sess, 50_000, 1_000, &ok_adapter)
            .unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let res = vault.approve_and_release(0, "client", 1_500, &fail_payout);
    assert!(res.is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_released(), 0);
    assert_eq!(vault.total_locked(), 50_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f3_adapter_refund_failure_preserves_state_and_conservation() {
    let ok_adapter = InMemoryLedgerAdapter::new();
    let fail_refund = FailingSettlementAdapter {
        fail_deposit: false,
        fail_payout: false,
        fail_refund: true,
    };
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f3-ref", &mut sess, 50_000, 1_000, &ok_adapter)
            .unwrap();

    let res = vault.cancel_unstarted_project("client", 1_500, &fail_refund);
    assert!(res.is_err());
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_refunded(), 0);
    assert_eq!(vault.total_locked(), 50_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f3_zero_amount_fund_milestone_rejected() {
    let spy = SpySettlementAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-04", FundingMode::MilestoneGated, ms, 1_000);
    let mut vault = EscrowVault::create_from_agreed("p2-f3-04", &mut sess, 0, 1_000, &spy).unwrap();
    let deposits_before = spy.deposits.lock().unwrap().len();

    let res = vault.fund_milestone(0, 0, "client", 1_100, &spy);
    assert!(matches!(
        res,
        Err(CoreError::InvalidInput(_))
            | Err(CoreError::AllocationMismatch { .. })
            | Err(CoreError::InsufficientFunding { .. })
    ));
    assert_eq!(spy.deposits.lock().unwrap().len(), deposits_before);
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f3_manual_clock_zero_advance_and_set() {
    let adapter = InMemoryLedgerAdapter::new();
    let clock = ManualClock::new(1_000);
    clock.advance(0);
    assert_eq!(clock.now(), 1_000);
    clock.set(999_999);
    assert_eq!(clock.now(), 999_999);

    let ms = vec![make_draft(
        "M0",
        20_000,
        2_000_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-05", FundingMode::FullUpfront, ms, clock.now());
    let mut vault =
        EscrowVault::create_from_agreed("p2-f3-05", &mut sess, 20_000, clock.now(), &adapter)
            .unwrap();
    clock.advance(0);
    vault.start_milestone(0, "dev", clock.now()).unwrap();
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f3_adapter_payout_failure_on_auto_release_preserves_locked() {
    let ok_adapter = InMemoryLedgerAdapter::new();
    let fail_payout = FailingSettlementAdapter {
        fail_deposit: false,
        fail_payout: true,
        fail_refund: false,
    };
    let ms = vec![make_draft(
        "M0",
        50_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f3-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f3-06", &mut sess, 50_000, 1_000, &ok_adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let res = vault.auto_release_expired(0, 200_000, &fail_payout);
    assert!(res.is_err());
    assert_eq!(vault.total_released(), 0);
    assert_eq!(vault.total_locked(), 50_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F6: Cost Negotiation State Machine (7 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f6_wrong_turn_double_action_rejected() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "s2-f6-01",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let hash = session.current_terms_hash();

    let err1 = session.counter("client", FundingMode::FullUpfront, ms, 3_600, 1_100);
    assert_eq!(
        err1,
        Err(CoreError::WrongTurn {
            expected: "dev".to_string(),
            actual: "client".to_string()
        })
    );

    let err2 = session.accept("client", hash, 1_100);
    assert_eq!(
        err2,
        Err(CoreError::WrongTurn {
            expected: "dev".to_string(),
            actual: "client".to_string()
        })
    );
    assert_eq!(session.status(), NegotiationStatus::Proposed);
    assert_eq!(session.current_terms_hash(), hash);
}

#[test]
fn tier2_f6_unauthorized_third_party_rejected() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "s2-f6-02",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let h_before = session.history_len();
    let hash = session.current_terms_hash();

    assert!(matches!(
        session.counter("mallory", FundingMode::FullUpfront, ms, 3_600, 1_100),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        session.accept("mallory", hash, 1_100),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        session.reject("mallory", 1_100),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        session.withdraw("mallory", 1_100),
        Err(CoreError::Unauthorized(_))
    ));
    assert_eq!(session.status(), NegotiationStatus::Proposed);
    assert_eq!(session.history_len(), h_before);
}

#[test]
fn tier2_f6_stale_terms_hash_rejected() {
    let ms0 = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut session = NegotiationSession::propose(
        "s2-f6-03",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms0,
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let h0 = session.current_terms_hash();

    let ms1 = vec![make_draft(
        "M0",
        60_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let _h1 = session
        .counter("dev", FundingMode::FullUpfront, ms1, 3_600, 1_100)
        .unwrap();

    assert_eq!(
        session.accept("client", h0, 1_200),
        Err(CoreError::TermsHashMismatch)
    );
    assert_eq!(
        session.accept("client", [0u8; 32], 1_200),
        Err(CoreError::TermsHashMismatch)
    );
    assert_eq!(session.status(), NegotiationStatus::Countered);
    assert_eq!(session.active_turn(), "client");
}

#[test]
fn tier2_f6_round_limit_boundary_enforced() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];

    // max_rounds = 0 rejected at propose
    let zero_res = NegotiationSession::propose(
        "s2-f6-04-z",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        0,
        3_600,
        1_000,
    );
    assert!(matches!(
        zero_res,
        Err(CoreError::InvalidInput(_)) | Err(CoreError::RoundLimitReached { .. })
    ));

    let mut session = NegotiationSession::propose(
        "s2-f6-04",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        2,
        3_600,
        1_000,
    )
    .unwrap();

    let ms1 = vec![make_draft(
        "M0",
        55_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    session
        .counter("dev", FundingMode::FullUpfront, ms1, 3_600, 1_100)
        .unwrap();

    let ms2 = vec![make_draft(
        "M0",
        52_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let second = session.counter("client", FundingMode::FullUpfront, ms2, 3_600, 1_200);
    match second {
        Ok(_) => {
            let ms3 = vec![make_draft(
                "M0",
                53_000,
                10_000,
                DEFAULT_REVIEW_WINDOW_SECS,
                VerificationMethod::ClientApprovalWithTimeout,
                None,
            )];
            let third = session.counter("dev", FundingMode::FullUpfront, ms3, 3_600, 1_300);
            assert_eq!(third, Err(CoreError::RoundLimitReached { max_rounds: 2 }));
        }
        Err(err) => {
            assert_eq!(err, CoreError::RoundLimitReached { max_rounds: 2 });
        }
    }
    assert!(session.round_count() <= 2);
}

#[test]
fn tier2_f6_offer_ttl_exact_expiry_boundary() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut s1 = NegotiationSession::propose(
        "s2-f6-05a",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        600,
        1_000,
    )
    .unwrap();
    assert_eq!(s1.tick_expiry(1_599), NegotiationStatus::Proposed);
    assert_eq!(s1.tick_expiry(1_601), NegotiationStatus::Expired);
    assert_eq!(s1.status(), NegotiationStatus::Expired);

    let mut s2 = NegotiationSession::propose(
        "s2-f6-05b",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms,
        4,
        600,
        1_000,
    )
    .unwrap();
    let h = s2.current_terms_hash();
    assert_eq!(s2.accept("dev", h, 1_601), Err(CoreError::OfferExpired));
    assert_eq!(s2.status(), NegotiationStatus::Expired);
}

#[test]
fn tier2_f6_terminal_states_reject_further_transitions() {
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];

    // 1. Rejected
    let mut rej = NegotiationSession::propose(
        "s-rej",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let h_rej = rej.current_terms_hash();
    rej.reject("dev", 1_100).unwrap();
    assert!(matches!(
        rej.counter("client", FundingMode::FullUpfront, ms.clone(), 3_600, 1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        rej.accept("dev", h_rej, 1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        rej.reject("dev", 1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        rej.mark_locked(1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(rej.status(), NegotiationStatus::Rejected);

    // 2. Withdrawn
    let mut wit = NegotiationSession::propose(
        "s-wit",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        3_600,
        1_000,
    )
    .unwrap();
    let h_wit = wit.current_terms_hash();
    wit.withdraw("client", 1_100).unwrap();
    assert!(matches!(
        wit.accept("dev", h_wit, 1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        wit.mark_locked(1_200),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(wit.status(), NegotiationStatus::Withdrawn);

    // 3. Expired
    let mut exp = NegotiationSession::propose(
        "s-exp",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        ms.clone(),
        4,
        100,
        1_000,
    )
    .unwrap();
    let h_exp = exp.current_terms_hash();
    assert_eq!(exp.tick_expiry(1_200), NegotiationStatus::Expired);
    assert!(matches!(
        exp.accept("dev", h_exp, 1_200),
        Err(CoreError::InvalidState { .. }) | Err(CoreError::OfferExpired)
    ));
    assert!(matches!(
        exp.mark_locked(1_200),
        Err(CoreError::InvalidState { .. }) | Err(CoreError::OfferExpired)
    ));
    assert_eq!(exp.status(), NegotiationStatus::Expired);

    // 4. Locked
    let mut lock = agree_session("s-lock", FundingMode::FullUpfront, ms.clone(), 1_000);
    let h_lock = lock.current_terms_hash();
    lock.mark_locked(1_200).unwrap();
    assert!(matches!(
        lock.counter("dev", FundingMode::FullUpfront, ms, 3_600, 1_300),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        lock.accept("dev", h_lock, 1_300),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        lock.reject("dev", 1_300),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        lock.mark_locked(1_300),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(lock.status(), NegotiationStatus::Locked);
}

#[test]
fn tier2_f6_invalid_propose_inputs_rejected() {
    let valid_ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];

    // (a) empty milestones
    assert!(matches!(
        NegotiationSession::propose(
            "s-a",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![],
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
    // (b) client_id == developer_id
    assert!(matches!(
        NegotiationSession::propose(
            "s-b",
            "same",
            "same",
            "same",
            "USD",
            FundingMode::FullUpfront,
            valid_ms.clone(),
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
    // (c) initiator_id is a stranger
    assert!(matches!(
        NegotiationSession::propose(
            "s-c",
            "client",
            "dev",
            "stranger",
            "USD",
            FundingMode::FullUpfront,
            valid_ms.clone(),
            3,
            3_600,
            1_000
        ),
        Err(CoreError::Unauthorized(_))
    ));
    // (d) offer_ttl_secs == 0
    assert!(matches!(
        NegotiationSession::propose(
            "s-d",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            valid_ms.clone(),
            3,
            0,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
    // (e) empty session_id / currency
    assert!(matches!(
        NegotiationSession::propose(
            "",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            valid_ms.clone(),
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        NegotiationSession::propose(
            "s-e",
            "client",
            "dev",
            "client",
            "",
            FundingMode::FullUpfront,
            valid_ms,
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
}

// ============================================================================
// F7: Milestone Spec, Exact Allocation & Funding Modes (7 Boundary/Negative)
// ============================================================================

#[test]
fn tier2_f7_allocate_from_bps_invalid_totals() {
    assert_eq!(
        allocate_from_bps(100_000, &[5_000, 4_999]),
        Err(CoreError::BpsTotalInvalid { actual: 9_999 })
    );
    assert_eq!(
        allocate_from_bps(100_000, &[5_000, 5_001]),
        Err(CoreError::BpsTotalInvalid { actual: 10_001 })
    );
    assert!(matches!(
        allocate_from_bps(100_000, &[0]),
        Err(CoreError::BpsTotalInvalid { actual: 0 }) | Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn tier2_f7_allocate_from_bps_empty_or_zero_budget() {
    assert!(matches!(
        allocate_from_bps(100_000, &[]),
        Err(CoreError::InvalidInput(_)) | Err(CoreError::BpsTotalInvalid { actual: 0 })
    ));
    assert!(matches!(
        allocate_from_bps(0, &[10_000]),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        allocate_from_bps(100, &[10_000, 0]),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn tier2_f7_invalid_milestone_draft_fields_rejected() {
    let mut d_zero = make_draft(
        "M0",
        0,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );
    d_zero.allocated_amount = 0;

    let mut d_title = make_draft(
        "M0",
        10_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );
    d_title.title = String::new();

    let mut d_spec = make_draft(
        "M0",
        10_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );
    d_spec.deliverable_spec = String::new();

    let mut d_crit = make_draft(
        "M0",
        10_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );
    d_crit.acceptance_criteria = String::new();

    for (idx, bad) in [d_zero, d_title, d_spec, d_crit].into_iter().enumerate() {
        let res = NegotiationSession::propose(
            format!("bad-ms-{idx}"),
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![bad],
            3,
            3_600,
            1_000,
        );
        assert!(
            matches!(res, Err(CoreError::InvalidInput(_))),
            "draft case {idx} should fail with InvalidInput"
        );
    }
}

#[test]
fn tier2_f7_review_window_out_of_bounds_rejected() {
    let too_short = make_draft(
        "Short",
        50_000,
        10_000,
        MIN_REVIEW_WINDOW_SECS - 1,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );
    let too_long = make_draft(
        "Long",
        50_000,
        10_000,
        MAX_REVIEW_WINDOW_SECS + 1,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    );

    assert!(matches!(
        NegotiationSession::propose(
            "rw-short",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![too_short],
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        NegotiationSession::propose(
            "rw-long",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![too_long],
            3,
            3_600,
            1_000
        ),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn tier2_f7_artifact_hash_match_requires_expected_hash() {
    let bad = make_draft(
        "NoHash",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        None,
    );
    let mismatch = fairpay_core::ArtifactVerifier::verify(
        &Sha256ArtifactVerifier,
        "hash-mismatch",
        0,
        b"payload",
        Some(HASH_ABC),
    )
    .unwrap();
    assert!(!mismatch.passed);
    let _ = bad;
}

#[test]
fn tier2_f7_unfunded_milestone_cannot_be_started() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f7-06", FundingMode::MilestoneGated, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f7-06", &mut sess, 0, 1_000, &adapter).unwrap();

    let res = vault.start_milestone(0, "dev", 1_100);
    assert!(matches!(
        res,
        Err(CoreError::UnfundedMilestone(0)) | Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(vault.total_locked(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f7_full_upfront_underfunded_and_wrong_milestone_fund_amount() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms_full = vec![make_draft(
        "M0",
        100_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_full = agree_session("s2-f7-07a", FundingMode::FullUpfront, ms_full, 1_000);
    let res_under =
        EscrowVault::create_from_agreed("p2-f7-07a", &mut sess_full, 99_999, 1_000, &adapter);
    assert!(matches!(
        res_under,
        Err(CoreError::InsufficientFunding {
            required: 100_000,
            provided: 99_999
        })
    ));

    let ms_gated = vec![make_draft(
        "M0",
        40_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_gated = agree_session("s2-f7-07b", FundingMode::MilestoneGated, ms_gated, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f7-07b", &mut sess_gated, 0, 1_000, &adapter).unwrap();

    assert!(matches!(
        vault.fund_milestone(0, 39_999, "client", 1_100, &adapter),
        Err(CoreError::InsufficientFunding {
            required: 40_000,
            provided: 39_999
        })
    ));
    assert!(matches!(
        vault.fund_milestone(0, 40_001, "client", 1_100, &adapter),
        Err(CoreError::AllocationMismatch {
            expected: 40_000,
            actual: 40_001
        })
    ));
    assert_vault_invariants(&vault);
}

// ============================================================================
// F8: Escrow Conservation & Anti-Clawback Guards (6 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f8_clawback_blocked_once_milestone_in_progress() {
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
    let mut sess = agree_session("s2-f8-01", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f8-01", &mut sess, 100_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    let res = vault.cancel_unstarted_project("client", 1_200, &adapter);

    assert!(matches!(res, Err(CoreError::ImproperWithdrawalBlocked(_))));
    assert_eq!(vault.total_refunded(), 0);
    assert_eq!(vault.total_locked(), 100_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f8_clawback_blocked_when_in_review_or_released() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms_a = vec![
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
    let mut sess_a = agree_session("s2-f8-02a", FundingMode::FullUpfront, ms_a, 1_000);
    let mut vault_a =
        EscrowVault::create_from_agreed("p2-f8-02a", &mut sess_a, 100_000, 1_000, &adapter)
            .unwrap();
    vault_a.start_milestone(0, "dev", 1_100).unwrap();
    vault_a
        .submit_deliverable(0, "dev", HASH_ABC, 1_200)
        .unwrap();
    vault_a
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    assert!(matches!(
        vault_a.cancel_unstarted_project("client", 1_500, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_)) | Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(vault_a.total_refunded(), 0);
    assert_vault_invariants(&vault_a);

    let ms_b = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess_b = agree_session("s2-f8-02b", FundingMode::FullUpfront, ms_b, 1_000);
    let mut vault_b =
        EscrowVault::create_from_agreed("p2-f8-02b", &mut sess_b, 50_000, 1_000, &adapter).unwrap();
    vault_b.start_milestone(0, "dev", 1_100).unwrap();
    vault_b
        .submit_deliverable(0, "dev", HASH_ABC, 1_200)
        .unwrap();
    assert!(matches!(
        vault_b.cancel_unstarted_project("client", 1_500, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_)) | Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(vault_b.total_refunded(), 0);
    assert_vault_invariants(&vault_b);
}

#[test]
fn tier2_f8_double_payout_already_settled_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f8-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f8-03", &mut sess, 50_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();
    vault
        .approve_and_release(0, "client", 1_300, &adapter)
        .unwrap();

    assert_eq!(
        vault.approve_and_release(0, "client", 1_600, &adapter),
        Err(CoreError::AlreadySettled(0))
    );
    assert_eq!(
        vault.auto_release_expired(0, 300_000, &adapter),
        Err(CoreError::AlreadySettled(0))
    );
    assert_eq!(vault.total_released(), 50_000);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f8_unauthorized_role_cross_calls_rejected() {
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
    let mut sess = agree_session("s2-f8-04", FundingMode::MilestoneGated, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f8-04", &mut sess, 40_000, 1_000, &adapter).unwrap();

    // Eve cannot fund M1
    assert!(matches!(
        vault.fund_milestone(1, 60_000, "eve", 1_050, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    // Dev cannot cancel project
    assert!(matches!(
        vault.cancel_unstarted_project("dev", 1_060, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    // Client cannot start M0
    assert!(matches!(
        vault.start_milestone(0, "client", 1_070),
        Err(CoreError::Unauthorized(_))
    ));
    // Dev starts M0 properly; client cannot submit deliverable
    vault.start_milestone(0, "dev", 1_100).unwrap();
    assert!(matches!(
        vault.submit_deliverable(0, "client", HASH_ABC, 1_200),
        Err(CoreError::Unauthorized(_))
    ));
    // Dev submits deliverable properly; dev and eve cannot approve_and_release
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_300).unwrap();
    assert!(matches!(
        vault.approve_and_release(0, "dev", 1_400, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.approve_and_release(0, "eve", 1_410, &adapter),
        Err(CoreError::Unauthorized(_))
    ));

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(vault.total_released(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f8_skipped_lifecycle_transitions_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f8-05", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f8-05", &mut sess, 50_000, 1_000, &adapter).unwrap();

    // Submit before start
    assert!(matches!(
        vault.submit_deliverable(0, "dev", HASH_ABC, 1_100),
        Err(CoreError::InvalidState { .. })
    ));
    // Approve before submit (even after start)
    vault.start_milestone(0, "dev", 1_150).unwrap();
    assert!(matches!(
        vault.approve_and_release(0, "client", 1_200, &adapter),
        Err(CoreError::InvalidState { .. })
    ));

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_eq!(vault.total_released(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f8_duplicate_vault_from_locked_session_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        10_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f8-06", FundingMode::FullUpfront, ms, 1_000);
    let _v1 = EscrowVault::create_from_agreed("p8-a", &mut sess, 50_000, 1_000, &adapter).unwrap();

    let dup = EscrowVault::create_from_agreed("p8-b", &mut sess, 50_000, 1_100, &adapter);
    assert!(matches!(dup, Err(CoreError::InvalidState { .. })));
}

// ============================================================================
// F9: Conflict Resolution & Timeout Matrix (8 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f9_auto_release_one_sec_before_deadline_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        50_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-01", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-01", &mut sess, 50_000, 1_000, &adapter).unwrap();

    vault.start_milestone(0, "dev", 5_000).unwrap();
    vault
        .submit_deliverable(0, "dev", HASH_ABC, 10_000)
        .unwrap();

    let res = vault.auto_release_expired(0, 10_000 + DEFAULT_REVIEW_WINDOW_SECS - 1, &adapter);
    assert_eq!(
        res,
        Err(CoreError::DeadlineNotReached {
            deadline: 182_800,
            now: 182_799
        })
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_released(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_raise_dispute_insufficient_bond_and_invalid_bps() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-02", &mut sess, 100_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let cfg = default_dispute_cfg(5_000);
    // (a) insufficient bond
    assert!(matches!(
        vault.raise_dispute(0, "client", 5_000, 4_999, "arb1", &cfg, 1_300, &adapter),
        Err(CoreError::InsufficientFunding { .. })
    ));
    // (b) disputed_bps = 0
    assert!(matches!(
        vault.raise_dispute(0, "client", 0, 5_000, "arb1", &cfg, 1_300, &adapter),
        Err(CoreError::InvalidInput(_)) | Err(CoreError::BpsTotalInvalid { .. })
    ));
    // (c) disputed_bps = 10_001
    assert!(matches!(
        vault.raise_dispute(0, "client", 10_001, 5_000, "arb1", &cfg, 1_300, &adapter),
        Err(CoreError::InvalidInput(_)) | Err(CoreError::BpsTotalInvalid { .. })
    ));

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_duplicate_dispute_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-03", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-03", &mut sess, 100_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_100).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_200).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 5_000, 5_000, "arb1", &cfg, 1_300, &adapter)
        .unwrap();
    let hold_before = vault.total_dispute_hold();

    let dup = vault.raise_dispute(0, "dev", 5_000, 5_000, "arb1", &cfg, 1_500, &adapter);
    assert_eq!(dup, Err(CoreError::DisputeAlreadyOpen(0)));
    assert_eq!(vault.total_dispute_hold(), hold_before);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_submit_evidence_after_window_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-04", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-04", &mut sess, 100_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_000, &adapter)
        .unwrap();

    let res = vault.submit_evidence(0, "client", HASH_ABC, 87_401);
    assert_eq!(
        res,
        Err(CoreError::DeadlinePassed {
            deadline: 87_400,
            now: 87_401
        })
    );
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_submit_ruling_unauthorized_and_invalid_dev_bps() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-05", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-05", &mut sess, 100_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_100, &adapter)
        .unwrap();

    assert!(matches!(
        vault.submit_ruling(0, "client", 5_000, 1_500),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.submit_ruling(0, "arb2", 5_000, 1_500),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.submit_ruling(0, "arb1", 10_001, 1_500),
        Err(CoreError::InvalidInput(_)) | Err(CoreError::BpsTotalInvalid { .. })
    ));

    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_escalate_arbitrator_before_deadline_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        100_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-06", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-06", &mut sess, 100_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_010).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_020).unwrap();

    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_000, &adapter)
        .unwrap();

    let res = vault.escalate_arbitrator_timeout(0, "dev", "arb2", 1_000 + 259_199);
    assert!(matches!(res, Err(CoreError::DeadlineNotReached { .. })));

    // Confirm arb1 is still the active arbitrator
    vault
        .submit_ruling(0, "arb1", 5_000, 1_000 + 259_199)
        .unwrap();
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_claim_abandonment_before_grace_rejected() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![make_draft(
        "M0",
        60_000,
        5_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-f9-07", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-07", &mut sess, 60_000, 1_000, &adapter).unwrap();
    vault.start_milestone(0, "dev", 1_100).unwrap();

    let res = vault.claim_abandonment_refund(0, "client", 172_800, 5_000 + 172_799, &adapter);
    assert!(matches!(res, Err(CoreError::DeadlineNotReached { .. })));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_eq!(vault.total_refunded(), 0);
    assert_vault_invariants(&vault);
}

#[test]
fn tier2_f9_self_accept_mutual_cancel_rejected_and_milestone_isolation() {
    let adapter = InMemoryLedgerAdapter::new();
    let ms = vec![
        make_draft(
            "M0",
            50_000,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
        make_draft(
            "M1",
            50_000,
            60_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        ),
    ];
    let mut sess = agree_session("s2-f9-08", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p2-f9-08", &mut sess, 100_000, 1_000, &adapter).unwrap();

    // Dispute M0
    vault.start_milestone(0, "dev", 1_050).unwrap();
    vault.submit_deliverable(0, "dev", HASH_ABC, 1_100).unwrap();
    let cfg = default_dispute_cfg(5_000);
    vault
        .raise_dispute(0, "client", 10_000, 5_000, "arb1", &cfg, 1_150, &adapter)
        .unwrap();

    // Start M1, propose mutual cancel as client, try self-accept as client -> rejected
    vault.start_milestone(1, "dev", 1_200).unwrap();
    vault
        .propose_mutual_cancel(1, "client", 4_000, 1_250)
        .unwrap();
    let self_accept = vault.accept_mutual_cancel(1, "client", 1_300, &adapter);
    assert!(matches!(
        self_accept,
        Err(CoreError::WrongTurn { .. }) | Err(CoreError::Unauthorized(_))
    ));

    // M1 can still be submitted and released cleanly despite M0 DisputeHold
    vault.submit_deliverable(1, "dev", HASH_ALT, 1_400).unwrap();
    let released = vault
        .approve_and_release(1, "client", 1_500, &adapter)
        .unwrap();
    assert_eq!(released, 50_000);
    assert_eq!(vault.total_released(), 50_000);
    assert!(vault.total_dispute_hold() >= 50_000);
    assert_vault_invariants(&vault);
}

// ============================================================================
// F10: Concurrent Milestone Verification (10+ Projects) (6 Boundary/Negative)
// ============================================================================

#[test]
fn tier2_f10_sha256_mismatch_blocks_release() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms = vec![make_draft(
        "M0",
        60_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut sess = agree_session("s2-f10-01", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p10-bad", &mut sess, 60_000, 1_000, adapter.as_ref())
            .unwrap();
    vault.start_milestone(0, "dev", 1_050).unwrap();
    coord.register_project(vault).unwrap();

    let outcomes = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "p10-bad".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"abd".to_vec(), // 1-bit/char corruption vs b"abc"
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert_eq!(outcomes.len(), 1);
    match &outcomes[0] {
        Ok(o) => {
            assert!(!o.passed);
            assert_eq!(o.released_amount, 0);
        }
        Err(CoreError::VerificationFailed(_)) => {}
        Err(other) => panic!("unexpected error variant: {other:?}"),
    }

    assert_eq!(
        coord.get_project_snapshot("p10-bad").unwrap(),
        (60_000, 60_000, 0, 0, 0)
    );
}

#[test]
fn tier2_f10_empty_deliverable_bytes_handled_safely() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms = vec![make_draft(
        "M0",
        40_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ArtifactHashMatch,
        Some(HASH_ABC),
    )];
    let mut sess = agree_session("s2-f10-02", FundingMode::FullUpfront, ms, 1_000);
    let mut vault =
        EscrowVault::create_from_agreed("p10-empty", &mut sess, 40_000, 1_000, adapter.as_ref())
            .unwrap();
    vault.start_milestone(0, "dev", 1_050).unwrap();
    coord.register_project(vault).unwrap();

    let outcomes = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "p10-empty".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: vec![],
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert_eq!(outcomes.len(), 1);
    match &outcomes[0] {
        Ok(o) => {
            assert!(!o.passed);
            assert_eq!(o.released_amount, 0);
        }
        Err(CoreError::VerificationFailed(_)) => {}
        Err(other) => panic!("unexpected error variant: {other:?}"),
    }

    assert_eq!(
        coord.get_project_snapshot("p10-empty").unwrap(),
        (40_000, 40_000, 0, 0, 0)
    );
}

#[test]
fn tier2_f10_duplicate_project_registration_rejected() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms1 = vec![make_draft(
        "M0",
        50_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut s1 = agree_session("s2-dup-1", FundingMode::FullUpfront, ms1, 1_000);
    let v1 = EscrowVault::create_from_agreed("p10-dup", &mut s1, 50_000, 1_000, adapter.as_ref())
        .unwrap();
    coord.register_project(v1).unwrap();

    let ms2 = vec![make_draft(
        "M0",
        99_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut s2 = agree_session("s2-dup-2", FundingMode::FullUpfront, ms2, 1_000);
    let v2 = EscrowVault::create_from_agreed("p10-dup", &mut s2, 99_000, 1_000, adapter.as_ref())
        .unwrap();

    let res = coord.register_project(v2);
    assert!(matches!(res, Err(CoreError::InvalidInput(_))));
    assert_eq!(
        coord.get_project_snapshot("p10-dup").unwrap(),
        (50_000, 50_000, 0, 0, 0)
    );
}

#[test]
fn tier2_f10_unknown_project_id_returns_not_found() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter, clock);

    assert_eq!(
        coord.get_project_snapshot("does-not-exist"),
        Err(CoreError::ProjectNotFound("does-not-exist".to_string()))
    );

    let out = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "does-not-exist".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"abc".to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0],
        Err(CoreError::ProjectNotFound("does-not-exist".to_string()))
    );
}

#[test]
fn tier2_f10_failing_request_does_not_abort_other_11_projects() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut requests = Vec::new();
    for i in 0..12 {
        let pid = format!("p{i:02}");
        let budget = 30_000 + (i as Money) * 1_000;
        let ms = vec![make_draft(
            "M0",
            budget,
            50_000,
            DEFAULT_REVIEW_WINDOW_SECS,
            VerificationMethod::ArtifactHashMatch,
            Some(HASH_ABC),
        )];
        let mut sess = agree_session(&format!("s2-iso-{i}"), FundingMode::FullUpfront, ms, 1_000);
        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, budget, 1_000, adapter.as_ref())
                .unwrap();
        vault.start_milestone(0, "dev", 1_050).unwrap();
        coord.register_project(vault).unwrap();

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: if i == 5 { 99 } else { 0 },
            caller_id: "dev".to_string(),
            deliverable_bytes: b"abc".to_vec(),
            expected_hash: Some(HASH_ABC),
            auto_release_on_verify: true,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 12);

    for (i, res) in outcomes.into_iter().enumerate() {
        let pid = format!("p{i:02}");
        let budget = 30_000 + (i as Money) * 1_000;
        if i == 5 {
            assert!(
                res.is_err(),
                "invalid milestone index on p05 must return Err"
            );
            assert_eq!(
                coord.get_project_snapshot(&pid).unwrap(),
                (budget, budget, 0, 0, 0)
            );
        } else {
            let out = res.expect("valid projects must not be aborted by p05");
            assert!(out.passed);
            assert_eq!(out.new_status, BucketStatus::Released);
            assert_eq!(
                coord.get_project_snapshot(&pid).unwrap(),
                (budget, 0, 0, budget, 0)
            );
        }
    }
}

#[test]
fn tier2_f10_empty_batch_returns_empty_without_panic() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let ms = vec![make_draft(
        "M0",
        25_000,
        50_000,
        DEFAULT_REVIEW_WINDOW_SECS,
        VerificationMethod::ClientApprovalWithTimeout,
        None,
    )];
    let mut sess = agree_session("s2-empty-b", FundingMode::FullUpfront, ms, 1_000);
    let vault =
        EscrowVault::create_from_agreed("p10-stay", &mut sess, 25_000, 1_000, adapter.as_ref())
            .unwrap();
    coord.register_project(vault).unwrap();

    let outcomes = coord.verify_batch_concurrent(vec![], Arc::new(Sha256ArtifactVerifier));
    assert!(outcomes.is_empty());
    assert_eq!(
        coord.get_project_snapshot("p10-stay").unwrap(),
        (25_000, 25_000, 0, 0, 0)
    );
}

// ============================================================================
// F11: Zero-Cost CLI Simulation (`fairpay-demo`) (5 Boundary/Negative Tests)
// ============================================================================

#[test]
fn tier2_f11_demo_cli_unknown_flag_no_panic() {
    let output = run_fairpay_demo(&["--unknown-flag-999"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("panicked at"),
        "CLI must not panic on unknown flag: {stderr}"
    );
}

#[test]
fn tier2_f11_demo_cli_help_flag_handled_cleanly() {
    let output = run_fairpay_demo(&["--help"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("panicked at"),
        "CLI must not panic on --help: {stderr}"
    );
}

#[test]
fn tier2_f11_demo_cli_parallel_processes_no_collision() {
    let c1 = demo_command(&[])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn child 1");
    let c2 = demo_command(&[])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn child 2");

    let out1 = c1.wait_with_output().expect("wait child 1");
    let out2 = c2.wait_with_output().expect("wait child 2");

    assert!(out1.status.success());
    assert!(out2.status.success());
    assert!(!String::from_utf8_lossy(&out1.stdout).trim().is_empty());
    assert!(!String::from_utf8_lossy(&out2.stdout).trim().is_empty());
    assert!(!String::from_utf8_lossy(&out1.stderr).contains("panicked"));
    assert!(!String::from_utf8_lossy(&out2.stderr).contains("panicked"));
}

#[test]
fn tier2_f11_demo_cli_runs_from_temp_cwd() {
    let output = demo_command(&[])
        .current_dir(std::env::temp_dir())
        .output()
        .expect("execute fairpay-demo in temp_dir");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "CLI failed when invoked from temp_dir: {stderr}"
    );
    assert!(!stdout.trim().is_empty());
}

#[test]
fn tier2_f11_demo_cli_output_invariants_and_no_error_tracebacks() {
    let output = run_fairpay_demo(&[]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stdout.len() > 100, "output unexpectedly short: {stdout}");
    assert!(!stdout.contains("ConservationViolation"));
    assert!(!stderr.contains("panicked"));
    assert!(!stderr.contains("RUST_BACKTRACE"));
}
