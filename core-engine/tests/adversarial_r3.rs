use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fairpay_core::{
    ArtifactVerifier, BucketStatus, ConcurrentCoordinator, CoreError, DisputeConfig, EscrowVault,
    FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft, Money, NegotiationSession,
    SettlementAdapter, Sha256ArtifactVerifier, VerificationMethod, VerificationRequest,
    DEFAULT_REVIEW_WINDOW_SECS,
};

fn default_cfg(bond_amount: Money) -> DisputeConfig {
    DisputeConfig {
        bond_amount,
        evidence_window_secs: 86_400,
        arbitration_window_secs: 259_200,
        signature_window_secs: 86_400,
        abandonment_grace_secs: 172_800,
    }
}

fn make_draft(title: &str, amount: Money, deadline: u64) -> MilestoneDraft {
    MilestoneDraft {
        title: title.to_string(),
        deliverable_spec: format!("{title} spec"),
        acceptance_criteria: format!("{title} criteria"),
        deadline_secs: deadline,
        review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
        allocated_amount: amount,
        verification_method: VerificationMethod::ClientApprovalWithTimeout,
        expected_artifact_hash: None,
    }
}

fn create_vault(
    project_id: &str,
    amounts: &[Money],
    deadlines: &[u64],
    now: u64,
    adapter: &dyn SettlementAdapter,
) -> EscrowVault {
    let drafts: Vec<MilestoneDraft> = amounts
        .iter()
        .zip(deadlines.iter())
        .enumerate()
        .map(|(i, (&amt, &dl))| make_draft(&format!("M{i}"), amt, dl))
        .collect();
    let total: Money = amounts.iter().copied().sum();
    let mut sess = NegotiationSession::propose(
        format!("sess-{project_id}"),
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        drafts,
        3,
        3_600,
        now,
    )
    .unwrap();
    let hash = sess.current_terms_hash();
    sess.accept("dev", hash, now).unwrap();
    EscrowVault::create_from_agreed(project_id, &mut sess, total, now, adapter).unwrap()
}

struct ToggleFailAdapter {
    fail_deposit: AtomicBool,
    fail_payout: AtomicBool,
    fail_refund: AtomicBool,
    calls: Mutex<Vec<(&'static str, Money)>>,
}

impl ToggleFailAdapter {
    fn new() -> Self {
        Self {
            fail_deposit: AtomicBool::new(false),
            fail_payout: AtomicBool::new(false),
            fail_refund: AtomicBool::new(false),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl SettlementAdapter for ToggleFailAdapter {
    fn record_deposit(
        &self,
        project_id: &str,
        _from: &str,
        amount: Money,
    ) -> Result<String, CoreError> {
        if self.fail_deposit.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidState {
                expected: "adapter healthy".into(),
                actual: "injected deposit failure".into(),
            });
        }
        self.calls.lock().unwrap().push(("deposit", amount));
        Ok(format!("dep:{project_id}:{amount}"))
    }

    fn record_payout(
        &self,
        project_id: &str,
        _to: &str,
        amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_payout.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidState {
                expected: "adapter healthy".into(),
                actual: "injected payout failure".into(),
            });
        }
        self.calls.lock().unwrap().push(("payout", amount));
        Ok(format!("pay:{project_id}:{amount}"))
    }

    fn record_refund(
        &self,
        project_id: &str,
        _to: &str,
        amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_refund.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidState {
                expected: "adapter healthy".into(),
                actual: "injected refund failure".into(),
            });
        }
        self.calls.lock().unwrap().push(("refund", amount));
        Ok(format!("ref:{project_id}:{amount}"))
    }
}

// 1. Clawback & Unsubmitted Drain Guards
#[test]
fn r3_clawback_and_unsubmitted_drain_guards() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(5_000);
    let mut vault = create_vault(
        "p-clawback",
        &[100_000, 100_000],
        &[5_000, 6_000],
        100,
        &adapter,
    );

    // Raise dispute blocked on FundedPendingWork
    assert!(matches!(
        vault.raise_dispute(0, "dev", 1, 5_000, "arb1", &cfg, 200, &adapter),
        Err(CoreError::InvalidState { .. })
    ));

    // Start M0 -> InProgress
    vault.start_milestone(0, "dev", 300).unwrap();

    // Unilateral cancel blocked once started
    assert!(matches!(
        vault.cancel_unstarted_project("client", 400, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));

    // Prevent pre-deliverable InProgress instant-drain via disputed_bps = 1
    assert!(matches!(
        vault.raise_dispute(0, "dev", 1, 5_000, "arb1", &cfg, 400, &adapter),
        Err(CoreError::InvalidState { .. })
    ));

    // Submit deliverable -> InReview; abandonment refund is now permanently blocked
    vault.submit_deliverable(0, "dev", [1u8; 32], 500).unwrap();
    assert!(matches!(
        vault.claim_abandonment_refund(0, "client", 172_800, 1_000_000, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));

    // Open dispute -> DisputeHold; abandonment refund remains blocked
    vault
        .raise_dispute(0, "client", 5_000, 5_000, "arb1", &cfg, 600, &adapter)
        .unwrap();
    assert!(matches!(
        vault.claim_abandonment_refund(0, "client", 172_800, 1_000_000, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));

    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 2. Partial Dispute Conservation & Extreme Boundaries
#[test]
fn r3_partial_dispute_ceiling_split_and_u128_max_boundaries() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(10);

    // Extreme minimum: allocated = 1, disputed_bps = 1 -> disputed = 1, undisputed = 0
    let mut v_one = create_vault("p-one", &[1], &[10_000], 100, &adapter);
    v_one.start_milestone(0, "dev", 200).unwrap();
    v_one.submit_deliverable(0, "dev", [2u8; 32], 300).unwrap();
    let (undisp, held) = v_one
        .raise_dispute(0, "client", 1, 10, "arb1", &cfg, 400, &adapter)
        .unwrap();
    assert_eq!((undisp, held), (0, 1));
    assert_eq!(v_one.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(v_one.total_dispute_hold(), 1);
    assert_eq!(v_one.total_bonds_held(), 10);
    assert!(v_one.verify_conservation().is_ok());

    // Extreme maximum: u128::MAX budget split cleanly without overflow
    let mut v_max = create_vault("p-max", &[u128::MAX], &[10_000], 100, &adapter);
    v_max.start_milestone(0, "dev", 200).unwrap();
    v_max.submit_deliverable(0, "dev", [3u8; 32], 300).unwrap();
    let (undisp_max, held_max) = v_max
        .raise_dispute(0, "client", 3_333, 10, "arb1", &cfg, 400, &adapter)
        .unwrap();
    assert_eq!(undisp_max.checked_add(held_max), Some(u128::MAX));
    assert!(held_max > 0);
    assert!(v_max.verify_conservation().is_ok());

    // Invalid disputed_bps & duplicate raise_dispute
    assert!(matches!(
        v_max.raise_dispute(0, "dev", 5_000, 10, "arb1", &cfg, 410, &adapter),
        Err(CoreError::DisputeAlreadyOpen(0))
    ));

    let mut v_bad_bps = create_vault("p-badbps", &[1_000], &[10_000], 100, &adapter);
    v_bad_bps.start_milestone(0, "dev", 200).unwrap();
    v_bad_bps
        .submit_deliverable(0, "dev", [4u8; 32], 300)
        .unwrap();
    assert!(matches!(
        v_bad_bps.raise_dispute(0, "client", 0, 10, "arb1", &cfg, 400, &adapter),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        v_bad_bps.raise_dispute(0, "client", 10_001, 10, "arb1", &cfg, 400, &adapter),
        Err(CoreError::BpsTotalInvalid { actual: 10_001 })
    ));
}

// 3. Bond Enforcement & Forfeiture
#[test]
fn r3_bond_enforcement_return_and_forfeiture() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(2_000);
    let mut vault = create_vault(
        "p-bond",
        &[100_000, 100_000],
        &[10_000, 20_000],
        100,
        &adapter,
    );
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [5u8; 32], 200).unwrap();

    // Underpaid & overpaid bond rejected
    assert!(matches!(
        vault.raise_dispute(0, "client", 5_000, 1_999, "arb1", &cfg, 300, &adapter),
        Err(CoreError::InsufficientFunding {
            required: 2_000,
            provided: 1_999
        })
    ));
    assert!(matches!(
        vault.raise_dispute(0, "client", 5_000, 2_001, "arb1", &cfg, 300, &adapter),
        Err(CoreError::AllocationMismatch {
            expected: 2_000,
            actual: 2_001
        })
    ));

    // Client raises dispute with exact bond; arbitrator awards 100% of disputed to dev (client forfeits bond)
    vault
        .raise_dispute(0, "client", 10_000, 2_000, "arb1", &cfg, 300, &adapter)
        .unwrap();
    assert_eq!(vault.total_bonds_held(), 2_000);
    vault.submit_ruling(0, "arb1", 10_000, 400).unwrap();
    vault
        .acknowledge_or_finalize_ruling(0, "anyone", 400 + cfg.signature_window_secs, &adapter)
        .unwrap();
    assert_eq!(vault.total_bonds_held(), 0);
    let recs = adapter.records_for_project("p-bond");
    assert!(recs
        .iter()
        .any(|r| r.reason == "dispute_bond_forfeited" && r.party_id == "dev"));

    // Zero-bond config works without zero-amount adapter errors
    let zero_cfg = default_cfg(0);
    vault.start_milestone(1, "dev", 500).unwrap();
    vault.submit_deliverable(1, "dev", [6u8; 32], 600).unwrap();
    vault
        .raise_dispute(1, "dev", 5_000, 0, "arb1", &zero_cfg, 700, &adapter)
        .unwrap();
    assert_eq!(vault.total_bonds_held(), 0);
    vault.submit_ruling(1, "arb1", 5_000, 800).unwrap();
    let (d_aw, c_ref) = vault
        .acknowledge_or_finalize_ruling(1, "anyone", 800 + zero_cfg.signature_window_secs, &adapter)
        .unwrap();
    assert_eq!((d_aw, c_ref), (25_000, 25_000));
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 4. Evidence, Escalation & Ruling Windows
#[test]
fn r3_evidence_escalation_and_ruling_window_boundaries() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);
    let mut vault = create_vault("p-win", &[50_000], &[10_000], 100, &adapter);
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [7u8; 32], 200).unwrap();
    vault
        .raise_dispute(0, "client", 10_000, 1_000, "arb1", &cfg, 1_000, &adapter)
        .unwrap();

    // Exact evidence deadline is inclusive
    vault
        .submit_evidence(0, "client", [8u8; 32], 1_000 + cfg.evidence_window_secs)
        .unwrap();
    // 1 second past evidence deadline rejected
    assert_eq!(
        vault.submit_evidence(0, "dev", [9u8; 32], 1_000 + cfg.evidence_window_secs + 1),
        Err(CoreError::DeadlinePassed {
            deadline: 1_000 + cfg.evidence_window_secs,
            now: 1_000 + cfg.evidence_window_secs + 1
        })
    );

    // Escalation 1 second before arbitration deadline rejected
    assert_eq!(
        vault.escalate_arbitrator_timeout(
            0,
            "dev",
            "arb2",
            1_000 + cfg.arbitration_window_secs - 1
        ),
        Err(CoreError::DeadlineNotReached {
            deadline: 1_000 + cfg.arbitration_window_secs,
            now: 1_000 + cfg.arbitration_window_secs - 1
        })
    );

    // Invalid fallback arbitrator rejected
    assert!(matches!(
        vault.escalate_arbitrator_timeout(0, "dev", "arb1", 1_000 + cfg.arbitration_window_secs),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.escalate_arbitrator_timeout(0, "dev", "client", 1_000 + cfg.arbitration_window_secs),
        Err(CoreError::InvalidInput(_))
    ));

    // Exact arbitration deadline escalation succeeds
    vault
        .escalate_arbitrator_timeout(0, "dev", "arb2", 1_000 + cfg.arbitration_window_secs)
        .unwrap();

    // Double escalation rejected
    assert!(matches!(
        vault.escalate_arbitrator_timeout(
            0,
            "client",
            "arb3",
            1_000 + cfg.arbitration_window_secs + 10
        ),
        Err(CoreError::InvalidState { .. })
    ));

    // Primary arbitrator barred post-escalation; fallback succeeds
    assert!(matches!(
        vault.submit_ruling(0, "arb1", 5_000, 1_000 + cfg.arbitration_window_secs + 20),
        Err(CoreError::Unauthorized(_))
    ));
    vault
        .submit_ruling(0, "arb2", 7_000, 1_000 + cfg.arbitration_window_secs + 30)
        .unwrap();

    // Evidence blocked once ruling is submitted
    assert!(matches!(
        vault.submit_evidence(0, "client", [10u8; 32], 1_000 + 10),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(vault.verify_conservation().is_ok());
}

// 5. Acknowledge / Permissionless Finalize, Replay & Adapter Failure Atomicity
#[test]
fn r3_ack_finalize_replay_and_adapter_atomicity() {
    let adapter = ToggleFailAdapter::new();
    let cfg = default_cfg(1_000);
    let mut vault = create_vault("p-ack", &[100_000], &[10_000], 100, &adapter);
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [11u8; 32], 200).unwrap();
    vault
        .raise_dispute(0, "client", 10_000, 1_000, "arb1", &cfg, 300, &adapter)
        .unwrap();
    vault.submit_ruling(0, "arb1", 6_000, 400).unwrap();

    // Stranger cannot finalize before signature_deadline
    assert!(matches!(
        vault.acknowledge_or_finalize_ruling(0, "stranger", 500, &adapter),
        Err(CoreError::Unauthorized(_))
    ));

    // First party ack does not settle; self double-ack does not settle
    assert_eq!(
        vault
            .acknowledge_or_finalize_ruling(0, "client", 500, &adapter)
            .unwrap(),
        (0, 0)
    );
    assert_eq!(
        vault
            .acknowledge_or_finalize_ruling(0, "client", 510, &adapter)
            .unwrap(),
        (0, 0)
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);

    // Inject payout failure on second ack -> state must remain untouched in DisputeHold
    adapter.fail_payout.store(true, Ordering::SeqCst);
    assert!(vault
        .acknowledge_or_finalize_ruling(0, "dev", 520, &adapter)
        .is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(vault.total_dispute_hold(), 100_000);
    assert_eq!(vault.total_bonds_held(), 1_000);
    assert!(vault.verify_conservation().is_ok());

    // Recover adapter and finalize via second ack
    adapter.fail_payout.store(false, Ordering::SeqCst);
    let (d, c) = vault
        .acknowledge_or_finalize_ruling(0, "dev", 530, &adapter)
        .unwrap();
    assert_eq!((d, c), (60_000, 40_000));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);

    // Replay rejected with AlreadySettled
    assert_eq!(
        vault.acknowledge_or_finalize_ruling(0, "anyone", 999_999, &adapter),
        Err(CoreError::AlreadySettled(0))
    );
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 6. Abandonment Refund & M1 Caveat 2 Interaction
#[test]
fn r3_abandonment_refund_and_unstarted_cancel_interaction() {
    let adapter = InMemoryLedgerAdapter::new();
    let mut vault = create_vault("p-aban", &[40_000, 60_000], &[5_000, 10_000], 100, &adapter);
    vault.start_milestone(0, "dev", 200).unwrap();

    // 1 second before cutoff rejected
    assert_eq!(
        vault.claim_abandonment_refund(0, "client", 1_000, 5_999, &adapter),
        Err(CoreError::DeadlineNotReached {
            deadline: 6_000,
            now: 5_999
        })
    );
    // Non-client rejected
    assert!(matches!(
        vault.claim_abandonment_refund(0, "dev", 1_000, 6_000, &adapter),
        Err(CoreError::Unauthorized(_))
    ));

    // Exact cutoff succeeds for M0 while leaving M1 untouched
    let refunded = vault
        .claim_abandonment_refund(0, "client", 1_000, 6_000, &adapter)
        .unwrap();
    assert_eq!(refunded, 40_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );

    // M1 still FundedPendingWork -> cancel_unstarted_project refunds only M1
    let rem = vault
        .cancel_unstarted_project("client", 6_100, &adapter)
        .unwrap();
    assert_eq!(rem, 60_000);
    assert_eq!(vault.total_refunded(), 100_000);
    assert!(vault.verify_conservation().is_ok());

    // Variant where M1 was started -> cancel_unstarted_project MUST be blocked
    let mut vault2 = create_vault(
        "p-aban2",
        &[40_000, 60_000],
        &[5_000, 10_000],
        100,
        &adapter,
    );
    vault2.start_milestone(0, "dev", 200).unwrap();
    vault2.start_milestone(1, "dev", 210).unwrap();
    vault2
        .claim_abandonment_refund(0, "client", 1_000, 6_000, &adapter)
        .unwrap();
    assert!(matches!(
        vault2.cancel_unstarted_project("client", 6_100, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));
    assert!(vault2.verify_conservation().is_ok());
}

// 7. Mutual Cancel Boundaries & Adapter Atomicity
#[test]
fn r3_mutual_cancel_boundaries_and_atomicity() {
    let adapter = ToggleFailAdapter::new();
    let mut vault = create_vault("p-mc", &[50_000, 50_000], &[10_000, 20_000], 100, &adapter);

    // Invalid bps rejected
    assert!(matches!(
        vault.propose_mutual_cancel(0, "client", 10_001, 200),
        Err(CoreError::BpsTotalInvalid { actual: 10_001 })
    ));

    // Stranger & self-accept rejected
    vault.propose_mutual_cancel(0, "dev", 0, 200).unwrap();
    assert!(matches!(
        vault.accept_mutual_cancel(0, "stranger", 210, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.accept_mutual_cancel(0, "dev", 210, &adapter),
        Err(CoreError::WrongTurn { .. })
    ));

    // Adapter failure on refund keeps bucket untouched
    adapter.fail_refund.store(true, Ordering::SeqCst);
    assert!(vault
        .accept_mutual_cancel(0, "client", 220, &adapter)
        .is_err());
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    adapter.fail_refund.store(false, Ordering::SeqCst);

    // Accept dev_bps = 0 -> (0, 50_000)
    assert_eq!(
        vault
            .accept_mutual_cancel(0, "client", 230, &adapter)
            .unwrap(),
        (0, 50_000)
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);

    // M1: propose mutual cancel, then normal submit + approve_and_release clears path; stale accept fails
    vault.start_milestone(1, "dev", 300).unwrap();
    vault
        .propose_mutual_cancel(1, "client", 5_000, 310)
        .unwrap();
    vault.submit_deliverable(1, "dev", [12u8; 32], 320).unwrap();
    assert_eq!(
        vault
            .approve_and_release(1, "client", 330, &adapter)
            .unwrap(),
        50_000
    );
    assert_eq!(
        vault.accept_mutual_cancel(1, "dev", 340, &adapter),
        Err(CoreError::AlreadySettled(1))
    );
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 8. Cross-Milestone Isolation & Receipt Chain Integrity
#[test]
fn r3_four_milestone_mixed_resolution_isolation() {
    let adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);
    let mut vault = create_vault(
        "p-mix4",
        &[10_000, 20_000, 30_000, 40_000],
        &[5_000, 6_000, 7_000, 8_000],
        100,
        &adapter,
    );

    // M0: normal release
    vault.start_milestone(0, "dev", 200).unwrap();
    vault.submit_deliverable(0, "dev", [1u8; 32], 300).unwrap();
    assert_eq!(
        vault
            .approve_and_release(0, "client", 400, &adapter)
            .unwrap(),
        10_000
    );
    assert!(vault.verify_conservation().is_ok());

    // M1: partial dispute (50% disputed -> ruled 50/50)
    vault.start_milestone(1, "dev", 500).unwrap();
    vault.submit_deliverable(1, "dev", [2u8; 32], 600).unwrap();
    let (u1, h1) = vault
        .raise_dispute(1, "client", 5_000, 1_000, "arb", &cfg, 700, &adapter)
        .unwrap();
    assert_eq!((u1, h1), (10_000, 10_000));
    vault.submit_ruling(1, "arb", 5_000, 800).unwrap();
    vault
        .acknowledge_or_finalize_ruling(1, "anyone", 800 + cfg.signature_window_secs, &adapter)
        .unwrap();
    assert!(vault.verify_conservation().is_ok());

    // M2: abandonment refund
    vault.start_milestone(2, "dev", 900).unwrap();
    assert_eq!(
        vault
            .claim_abandonment_refund(2, "client", 1_000, 8_000, &adapter)
            .unwrap(),
        30_000
    );
    assert!(vault.verify_conservation().is_ok());

    // M3: mutual cancel 75% dev / 25% client
    vault.start_milestone(3, "dev", 8_100).unwrap();
    vault.propose_mutual_cancel(3, "dev", 7_500, 8_200).unwrap();
    assert_eq!(
        vault
            .accept_mutual_cancel(3, "client", 8_300, &adapter)
            .unwrap(),
        (30_000, 10_000)
    );

    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_dispute_hold(), 0);
    assert_eq!(vault.total_bonds_held(), 0);
    assert_eq!(vault.total_released(), 55_000);
    assert_eq!(vault.total_refunded(), 45_000);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedAdapterCall {
    kind: &'static str,
    party: String,
    amount: Money,
    reason: String,
}

struct NthFailAdapter {
    attempt_seq: AtomicUsize,
    fail_on_attempt: Mutex<Option<usize>>,
    calls: Mutex<Vec<RecordedAdapterCall>>,
}

impl NthFailAdapter {
    fn fail_on(n: usize) -> Self {
        Self {
            attempt_seq: AtomicUsize::new(0),
            fail_on_attempt: Mutex::new(Some(n)),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn clear_failure(&self) {
        *self.fail_on_attempt.lock().unwrap() = None;
    }

    fn set_fail_on(&self, n: usize) {
        *self.fail_on_attempt.lock().unwrap() = Some(n);
    }

    fn calls(&self) -> Vec<RecordedAdapterCall> {
        self.calls.lock().unwrap().clone()
    }

    fn sum_kind(&self, kind: &'static str) -> Money {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| c.amount)
            .sum()
    }

    fn maybe_fail(&self, op: &'static str) -> Result<(), CoreError> {
        let seq = self.attempt_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if *self.fail_on_attempt.lock().unwrap() == Some(seq) {
            return Err(CoreError::InvalidState {
                expected: "adapter healthy".into(),
                actual: format!("injected failure on {op} call #{seq}"),
            });
        }
        Ok(())
    }
}

impl SettlementAdapter for NthFailAdapter {
    fn record_deposit(
        &self,
        project_id: &str,
        from: &str,
        amount: Money,
    ) -> Result<String, CoreError> {
        self.maybe_fail("deposit")?;
        let mut calls = self.calls.lock().unwrap();
        let idx = calls.len() + 1;
        calls.push(RecordedAdapterCall {
            kind: "deposit",
            party: from.to_string(),
            amount,
            reason: "deposit".to_string(),
        });
        Ok(format!("dep:{project_id}:{idx}"))
    }

    fn record_payout(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.maybe_fail("payout")?;
        let mut calls = self.calls.lock().unwrap();
        let idx = calls.len() + 1;
        calls.push(RecordedAdapterCall {
            kind: "payout",
            party: to.to_string(),
            amount,
            reason: reason.to_string(),
        });
        Ok(format!("pay:{project_id}:{idx}"))
    }

    fn record_refund(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.maybe_fail("refund")?;
        let mut calls = self.calls.lock().unwrap();
        let idx = calls.len() + 1;
        calls.push(RecordedAdapterCall {
            kind: "refund",
            party: to.to_string(),
            amount,
            reason: reason.to_string(),
        });
        Ok(format!("ref:{project_id}:{idx}"))
    }
}

// 9. Regression: acknowledge_or_finalize_ruling fail on Call 2 & Call 3 + retry -> exact 1x payout/refund/bond
#[test]
fn r3_regression_ack_finalize_fail_call2_and_call3_no_double_settlement() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);

    // Case A: fail on Call 2 (client_refund after dev_award succeeded)
    let mut vault2 = create_vault("p-fail2", &[10_000], &[10_000], 100, &setup_adapter);
    vault2.start_milestone(0, "dev", 150).unwrap();
    vault2.submit_deliverable(0, "dev", [1u8; 32], 200).unwrap();
    vault2
        .raise_dispute(
            0,
            "client",
            10_000,
            1_000,
            "arb1",
            &cfg,
            300,
            &setup_adapter,
        )
        .unwrap();
    vault2.submit_ruling(0, "arb1", 6_000, 400).unwrap();
    assert_eq!(
        vault2
            .acknowledge_or_finalize_ruling(0, "client", 450, &setup_adapter)
            .unwrap(),
        (0, 0)
    );

    let nth2 = NthFailAdapter::fail_on(2);
    assert!(vault2
        .acknowledge_or_finalize_ruling(0, "dev", 460, &nth2)
        .is_err());
    assert_eq!(vault2.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(nth2.sum_kind("payout"), 6_000);
    assert_eq!(nth2.sum_kind("refund"), 0);

    // Pre-deadline retry by client must NOT finalize because dev's finalizing call failed
    assert_eq!(
        vault2
            .acknowledge_or_finalize_ruling(0, "client", 470, &nth2)
            .unwrap(),
        (0, 0)
    );

    // Dev retries -> Call 1 (dev_award=6000) skipped, Call 2 (refund=4000) & Call 3 (bond=1000) execute once
    let res2 = vault2
        .acknowledge_or_finalize_ruling(0, "dev", 480, &nth2)
        .unwrap();
    assert_eq!(res2, (6_000, 4_000));
    assert_eq!(vault2.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth2.sum_kind("payout"), 6_000);
    assert_eq!(nth2.sum_kind("refund"), 5_000);
    assert_eq!(nth2.calls().len(), 3);
    assert!(vault2.verify_conservation().is_ok());
    assert!(vault2.verify_receipt_chain());

    // Case B: fail on Call 3 (bond return after dev_award & client_refund succeeded)
    let mut vault3 = create_vault("p-fail3", &[10_000], &[10_000], 100, &setup_adapter);
    vault3.start_milestone(0, "dev", 150).unwrap();
    vault3.submit_deliverable(0, "dev", [2u8; 32], 200).unwrap();
    vault3
        .raise_dispute(
            0,
            "client",
            10_000,
            1_000,
            "arb1",
            &cfg,
            300,
            &setup_adapter,
        )
        .unwrap();
    vault3.submit_ruling(0, "arb1", 6_000, 400).unwrap();
    assert_eq!(
        vault3
            .acknowledge_or_finalize_ruling(0, "client", 450, &setup_adapter)
            .unwrap(),
        (0, 0)
    );

    let nth3 = NthFailAdapter::fail_on(3);
    assert!(vault3
        .acknowledge_or_finalize_ruling(0, "dev", 460, &nth3)
        .is_err());
    assert_eq!(vault3.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(nth3.sum_kind("payout"), 6_000);
    assert_eq!(nth3.sum_kind("refund"), 4_000);

    // Retry post-deadline (permissionless) -> only Call 3 (bond_returned=1000) executes
    let res3 = vault3
        .acknowledge_or_finalize_ruling(0, "anyone", 400 + cfg.signature_window_secs, &nth3)
        .unwrap();
    assert_eq!(res3, (6_000, 4_000));
    assert_eq!(vault3.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth3.sum_kind("payout"), 6_000);
    assert_eq!(nth3.sum_kind("refund"), 5_000);
    assert_eq!(nth3.calls().len(), 3);
    assert!(vault3.verify_conservation().is_ok());
    assert!(vault3.verify_receipt_chain());
}

// 10. Regression: bond-forfeit fail on Call 2 + retry -> exact 1x principal + 1x bond forfeit
#[test]
fn r3_regression_ack_finalize_bond_forfeit_fail_call2_no_double_payout() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(2_000);
    let mut vault = create_vault("p-forfeit", &[10_000], &[10_000], 100, &setup_adapter);
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [3u8; 32], 200).unwrap();
    vault
        .raise_dispute(
            0,
            "client",
            10_000,
            2_000,
            "arb1",
            &cfg,
            300,
            &setup_adapter,
        )
        .unwrap();
    vault.submit_ruling(0, "arb1", 10_000, 400).unwrap();

    let nth = NthFailAdapter::fail_on(2);
    assert!(vault
        .acknowledge_or_finalize_ruling(0, "anyone", 400 + cfg.signature_window_secs, &nth)
        .is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(nth.sum_kind("payout"), 10_000);

    let res = vault
        .acknowledge_or_finalize_ruling(0, "anyone", 400 + cfg.signature_window_secs, &nth)
        .unwrap();
    assert_eq!(res, (10_000, 0));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(vault.total_bonds_held(), 0);
    assert_eq!(nth.sum_kind("payout"), 12_000);
    assert_eq!(nth.sum_kind("refund"), 0);
    assert_eq!(nth.calls().len(), 2);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 11. Regression: Call-1 failure in acknowledge_or_finalize_ruling does NOT leak acknowledgement flag
#[test]
fn r3_regression_ack_finalize_call1_failure_does_not_leak_ack() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);
    let mut vault = create_vault("p-ack-leak", &[10_000], &[10_000], 100, &setup_adapter);
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [4u8; 32], 200).unwrap();
    vault
        .raise_dispute(
            0,
            "client",
            10_000,
            1_000,
            "arb1",
            &cfg,
            300,
            &setup_adapter,
        )
        .unwrap();
    vault.submit_ruling(0, "arb1", 6_000, 400).unwrap();

    // First party (client) acknowledges before signature_deadline
    assert_eq!(
        vault
            .acknowledge_or_finalize_ruling(0, "client", 450, &setup_adapter)
            .unwrap(),
        (0, 0)
    );

    // Second party (dev) acknowledges while Call 1 fails -> Err
    let nth = NthFailAdapter::fail_on(1);
    assert!(vault
        .acknowledge_or_finalize_ruling(0, "dev", 460, &nth)
        .is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);

    // Client re-calling before signature_deadline MUST still return Ok((0, 0)) without finalizing
    nth.clear_failure();
    assert_eq!(
        vault
            .acknowledge_or_finalize_ruling(0, "client", 470, &nth)
            .unwrap(),
        (0, 0)
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert!(nth.calls().is_empty());

    // Dev re-calling succeeds and settles once
    let res = vault
        .acknowledge_or_finalize_ruling(0, "dev", 480, &nth)
        .unwrap();
    assert_eq!(res, (6_000, 4_000));
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.sum_kind("refund"), 5_000);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 12. Regression: accept_mutual_cancel fail on Call 2 + retry -> exact 1x payout & 1x refund
#[test]
fn r3_regression_mutual_cancel_fail_call2_no_double_payout() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let mut vault = create_vault("p-mc-f2", &[10_000], &[10_000], 100, &setup_adapter);
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.propose_mutual_cancel(0, "dev", 6_000, 200).unwrap();

    let nth = NthFailAdapter::fail_on(2);
    assert!(vault.accept_mutual_cancel(0, "client", 250, &nth).is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.sum_kind("refund"), 0);

    // Overwriting partially settled mutual cancel must be blocked
    assert!(matches!(
        vault.propose_mutual_cancel(0, "client", 1_000, 260),
        Err(CoreError::InvalidState { .. })
    ));

    // Retry accept_mutual_cancel -> Call 1 skipped, Call 2 refund runs once
    let res = vault.accept_mutual_cancel(0, "client", 270, &nth).unwrap();
    assert_eq!(res, (6_000, 4_000));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.sum_kind("refund"), 4_000);
    assert_eq!(nth.calls().len(), 2);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 13. Regression: raise_dispute fail on Call 2 + retry -> exact 1x bond deposit & 1x undisputed payout
#[test]
fn r3_regression_raise_dispute_fail_call2_no_double_bond_deposit() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);
    let mut vault = create_vault(
        "p-rd-f2",
        &[10_000, 10_000],
        &[10_000, 20_000],
        100,
        &setup_adapter,
    );

    // Milestone 0: raise_dispute Call 1 (deposit=1000) succeeds, Call 2 (payout=6000) fails, retry succeeds
    vault.start_milestone(0, "dev", 150).unwrap();
    vault.submit_deliverable(0, "dev", [5u8; 32], 200).unwrap();
    let nth = NthFailAdapter::fail_on(2);
    assert!(vault
        .raise_dispute(0, "client", 4_000, 1_000, "arb1", &cfg, 300, &nth)
        .is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(nth.sum_kind("deposit"), 1_000);
    assert_eq!(nth.sum_kind("payout"), 0);
    assert!(vault.verify_conservation().is_ok());

    let (undisp, held) = vault
        .raise_dispute(0, "client", 4_000, 1_000, "arb1", &cfg, 310, &nth)
        .unwrap();
    assert_eq!((undisp, held), (6_000, 4_000));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::DisputeHold);
    assert_eq!(vault.total_bonds_held(), 1_000);
    assert_eq!(nth.sum_kind("deposit"), 1_000);
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.calls().len(), 2);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());

    // Milestone 1: raise_dispute Call 2 fails, then client chooses approve_and_release instead of retry -> pending bond refunded cleanly
    vault.start_milestone(1, "dev", 400).unwrap();
    vault.submit_deliverable(1, "dev", [6u8; 32], 450).unwrap();
    let nth1 = NthFailAdapter::fail_on(2);
    assert!(vault
        .raise_dispute(1, "client", 4_000, 1_000, "arb1", &cfg, 500, &nth1)
        .is_err());
    assert_eq!(nth1.sum_kind("deposit"), 1_000);

    // If approve_and_release fails on payout (call #4 overall), pending bond refund (call #3) must not repeat on retry
    nth1.set_fail_on(4);
    assert!(vault.approve_and_release(1, "client", 510, &nth1).is_err());
    assert_eq!(nth1.sum_kind("refund"), 1_000);
    nth1.clear_failure();
    let rel = vault.approve_and_release(1, "client", 520, &nth1).unwrap();
    assert_eq!(rel, 10_000);
    assert_eq!(nth1.sum_kind("deposit"), 1_000);
    assert_eq!(nth1.sum_kind("refund"), 1_000);
    assert_eq!(nth1.sum_kind("payout"), 10_000);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 14. Regression: stale pre-submit_deliverable mutual_cancel rejected in InReview, same-timestamp in InReview allowed
#[test]
fn r3_regression_stale_mutual_cancel_rejected_after_submit_deliverable() {
    let adapter = InMemoryLedgerAdapter::new();
    let mut vault = create_vault(
        "p-stale-mc",
        &[10_000, 10_000],
        &[10_000, 20_000],
        100,
        &adapter,
    );

    // Milestone 0: proposal created BEFORE submit_deliverable is stale and must be rejected in InReview
    vault.start_milestone(0, "dev", 200).unwrap();
    vault.propose_mutual_cancel(0, "dev", 0, 250).unwrap();
    vault.submit_deliverable(0, "dev", [7u8; 32], 300).unwrap();
    assert!(matches!(
        vault.accept_mutual_cancel(0, "client", 350, &adapter),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_locked(), 20_000);

    // Fresh proposal created in InReview at proposed_at == submitted_at (same timestamp) succeeds
    vault.propose_mutual_cancel(0, "dev", 8_000, 300).unwrap();
    assert_eq!(
        vault
            .accept_mutual_cancel(0, "client", 360, &adapter)
            .unwrap(),
        (8_000, 2_000)
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);

    // Milestone 1: proposal created strictly after submit_deliverable (proposed_at > submitted_at) succeeds
    vault.start_milestone(1, "dev", 400).unwrap();
    vault.submit_deliverable(1, "dev", [8u8; 32], 450).unwrap();
    vault
        .propose_mutual_cancel(1, "client", 7_000, 500)
        .unwrap();
    assert_eq!(
        vault.accept_mutual_cancel(1, "dev", 550, &adapter).unwrap(),
        (7_000, 3_000)
    );
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 15. Regression: cancel_unstarted_project blocked with 0 adapter refund calls during partial mutual_cancel
#[test]
fn r3_regression_cancel_unstarted_project_blocked_during_partial_mutual_cancel() {
    let setup_adapter = InMemoryLedgerAdapter::new();

    // Case A: single FundedPendingWork bucket with partial mutual_cancel
    let mut vault = create_vault("p-mc-cancel-1", &[10_000], &[10_000], 100, &setup_adapter);
    vault.propose_mutual_cancel(0, "dev", 6_000, 200).unwrap();

    let nth = NthFailAdapter::fail_on(2);
    assert!(vault.accept_mutual_cancel(0, "client", 220, &nth).is_err());
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.sum_kind("refund"), 0);
    assert_eq!(nth.calls().len(), 1);

    assert!(matches!(
        vault.cancel_unstarted_project("client", 230, &nth),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(nth.sum_kind("refund"), 0);
    assert_eq!(nth.calls().len(), 1);
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_locked(), 10_000);

    // Retry accept_mutual_cancel -> completes cleanly with exact 1x disbursement
    let res = vault.accept_mutual_cancel(0, "client", 240, &nth).unwrap();
    assert_eq!(res, (6_000, 4_000));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth.sum_kind("payout"), 6_000);
    assert_eq!(nth.sum_kind("refund"), 4_000);
    assert_eq!(nth.calls().len(), 2);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());

    // Case B: multi-bucket project where bucket 0 has partial mutual_cancel and bucket 1 is clean
    let mut vault_multi = create_vault(
        "p-mc-cancel-2",
        &[10_000, 5_000],
        &[10_000, 20_000],
        100,
        &setup_adapter,
    );
    vault_multi
        .propose_mutual_cancel(0, "dev", 6_000, 200)
        .unwrap();
    let nth_multi = NthFailAdapter::fail_on(2);
    assert!(vault_multi
        .accept_mutual_cancel(0, "client", 220, &nth_multi)
        .is_err());
    assert_eq!(nth_multi.calls().len(), 1);

    assert!(matches!(
        vault_multi.cancel_unstarted_project("client", 230, &nth_multi),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(nth_multi.sum_kind("refund"), 0);
    assert_eq!(nth_multi.calls().len(), 1);
    assert_eq!(
        vault_multi.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );

    let res_multi = vault_multi
        .accept_mutual_cancel(0, "client", 240, &nth_multi)
        .unwrap();
    assert_eq!(res_multi, (6_000, 4_000));
    assert_eq!(vault_multi.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(
        vault_multi.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault_multi.total_locked(), 5_000);
    assert_eq!(vault_multi.total_released(), 6_000);
    assert_eq!(vault_multi.total_refunded(), 4_000);
    assert_eq!(nth_multi.sum_kind("payout"), 6_000);
    assert_eq!(nth_multi.sum_kind("refund"), 4_000);
    assert_eq!(nth_multi.calls().len(), 2);
    assert!(vault_multi.verify_conservation().is_ok());
    assert!(vault_multi.verify_receipt_chain());
}

// 16. Regression: start_milestone and submit_deliverable (direct + ConcurrentCoordinator) blocked during partial mutual_cancel
#[test]
fn r3_regression_start_and_submit_blocked_during_partial_mutual_cancel() {
    let setup_adapter = InMemoryLedgerAdapter::new();

    // Case A: start_milestone from FundedPendingWork rejected during partial mutual_cancel
    let mut vault_start = create_vault("p-mc-start", &[10_000], &[10_000], 100, &setup_adapter);
    vault_start
        .propose_mutual_cancel(0, "dev", 6_000, 200)
        .unwrap();
    let nth_start = NthFailAdapter::fail_on(2);
    assert!(vault_start
        .accept_mutual_cancel(0, "client", 220, &nth_start)
        .is_err());

    assert!(matches!(
        vault_start.start_milestone(0, "dev", 230),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        vault_start.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );

    let res_start = vault_start
        .accept_mutual_cancel(0, "client", 240, &nth_start)
        .unwrap();
    assert_eq!(res_start, (6_000, 4_000));
    assert_eq!(vault_start.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth_start.sum_kind("payout"), 6_000);
    assert_eq!(nth_start.sum_kind("refund"), 4_000);
    assert_eq!(nth_start.calls().len(), 2);
    assert!(vault_start.verify_conservation().is_ok());
    assert!(vault_start.verify_receipt_chain());

    // Case B: direct submit_deliverable from InProgress rejected during partial mutual_cancel
    let mut vault_sub = create_vault("p-mc-sub", &[10_000], &[10_000], 100, &setup_adapter);
    vault_sub.start_milestone(0, "dev", 150).unwrap();
    vault_sub
        .propose_mutual_cancel(0, "dev", 6_000, 200)
        .unwrap();
    let nth_sub = NthFailAdapter::fail_on(2);
    assert!(vault_sub
        .accept_mutual_cancel(0, "client", 220, &nth_sub)
        .is_err());

    assert!(matches!(
        vault_sub.submit_deliverable(0, "dev", [9u8; 32], 300),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        vault_sub.bucket_status(0).unwrap(),
        BucketStatus::InProgress
    );

    let res_sub = vault_sub
        .accept_mutual_cancel(0, "client", 310, &nth_sub)
        .unwrap();
    assert_eq!(res_sub, (6_000, 4_000));
    assert_eq!(vault_sub.bucket_status(0).unwrap(), BucketStatus::Settled);
    assert_eq!(nth_sub.sum_kind("payout"), 6_000);
    assert_eq!(nth_sub.sum_kind("refund"), 4_000);
    assert_eq!(nth_sub.calls().len(), 2);
    assert!(vault_sub.verify_conservation().is_ok());
    assert!(vault_sub.verify_receipt_chain());

    // Case C: ConcurrentCoordinator::verify_batch_concurrent (auto_release_on_verify = false) rejected during partial mutual_cancel
    let mut vault_conc = create_vault("p-mc-conc", &[10_000], &[10_000], 100, &setup_adapter);
    vault_conc.start_milestone(0, "dev", 150).unwrap();
    vault_conc
        .propose_mutual_cancel(0, "dev", 6_000, 200)
        .unwrap();
    let nth_conc = NthFailAdapter::fail_on(2);
    assert!(vault_conc
        .accept_mutual_cancel(0, "client", 220, &nth_conc)
        .is_err());

    let coord = ConcurrentCoordinator::new(
        Arc::new(InMemoryLedgerAdapter::new()),
        Arc::new(ManualClock::new(300)),
    );
    coord.register_project(vault_conc).unwrap();
    let outcomes = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "p-mc-conc".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: b"deliverable-payload".to_vec(),
            expected_hash: None,
            auto_release_on_verify: false,
        }],
        Arc::new(Sha256ArtifactVerifier),
    );
    assert_eq!(outcomes.len(), 1);
    assert!(matches!(outcomes[0], Err(CoreError::InvalidState { .. })));
    assert_eq!(
        coord.get_project_snapshot("p-mc-conc").unwrap(),
        (10_000, 10_000, 0, 0, 0)
    );
    assert!(coord.verify_all_projects_integrity().is_ok());
}

// 17. Regression: same-timestamp pre-submission mutual_cancel cleared on submit_deliverable, while same-timestamp InReview mutual_cancel succeeds
#[test]
fn r3_regression_same_timestamp_pre_submit_mutual_cancel_cleared() {
    let adapter = InMemoryLedgerAdapter::new();
    let mut vault = create_vault(
        "p-same-ts-mc",
        &[10_000, 10_000],
        &[10_000, 20_000],
        100,
        &adapter,
    );

    // M0: propose_mutual_cancel -> submit_deliverable at exact same timestamp t=300 clears stale proposal
    vault.start_milestone(0, "dev", 200).unwrap();
    vault.propose_mutual_cancel(0, "dev", 0, 300).unwrap();
    vault.submit_deliverable(0, "dev", [10u8; 32], 300).unwrap();
    assert!(matches!(
        vault.accept_mutual_cancel(0, "client", 300, &adapter),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_locked(), 20_000);

    // M0: InReview propose_mutual_cancel -> accept_mutual_cancel at same timestamp t=300 succeeds
    vault.propose_mutual_cancel(0, "dev", 8_000, 300).unwrap();
    assert_eq!(
        vault
            .accept_mutual_cancel(0, "client", 300, &adapter)
            .unwrap(),
        (8_000, 2_000)
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Settled);

    // M1: same-timestamp pre-submission proposal cleared; subsequent approve_and_release settles normally
    vault.start_milestone(1, "dev", 350).unwrap();
    vault
        .propose_mutual_cancel(1, "client", 1_000, 400)
        .unwrap();
    vault.submit_deliverable(1, "dev", [11u8; 32], 400).unwrap();
    assert!(matches!(
        vault.accept_mutual_cancel(1, "dev", 400, &adapter),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        vault
            .approve_and_release(1, "client", 410, &adapter)
            .unwrap(),
        10_000
    );
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// 18. Regression: ConcurrentCoordinator verifier_auto_release payout failure preserves pending_dispute_bond checkpoint (ArtifactHashMatch + RepoCommitCheck)
#[test]
fn r3_regression_verifier_auto_release_pending_bond_fail_call2_no_double_refund() {
    let setup_adapter = InMemoryLedgerAdapter::new();
    let cfg = default_cfg(1_000);

    for (idx, method) in [
        VerificationMethod::ArtifactHashMatch,
        VerificationMethod::RepoCommitCheck,
    ]
    .into_iter()
    .enumerate()
    {
        let pid = format!("p-verifier-bond-{idx}");
        let payload = format!("deliverable-payload-{idx}").into_bytes();
        let expected_hash = Sha256ArtifactVerifier
            .verify(&pid, 0, &payload, None)
            .unwrap()
            .computed_hash;

        let drafts = vec![MilestoneDraft {
            title: "M0".to_string(),
            deliverable_spec: "M0 spec".to_string(),
            acceptance_criteria: "M0 criteria".to_string(),
            deadline_secs: 50_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 10_000,
            verification_method: method,
            expected_artifact_hash: Some(expected_hash),
        }];
        let mut sess = NegotiationSession::propose(
            format!("sess-{pid}"),
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            drafts,
            3,
            3_600,
            100,
        )
        .unwrap();
        let th = sess.current_terms_hash();
        sess.accept("dev", th, 100).unwrap();

        let mut vault =
            EscrowVault::create_from_agreed(&pid, &mut sess, 10_000, 100, &setup_adapter).unwrap();
        vault.start_milestone(0, "dev", 150).unwrap();
        vault
            .submit_deliverable(0, "dev", expected_hash, 200)
            .unwrap();

        // Fail raise_dispute on Call 2 (undisputed payout) after Call 1 (bond deposit) succeeds
        let adapter = Arc::new(NthFailAdapter::fail_on(2));
        assert!(vault
            .raise_dispute(
                0,
                "client",
                5_000,
                1_000,
                "arb1",
                &cfg,
                250,
                adapter.as_ref()
            )
            .is_err());
        assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
        assert_eq!(adapter.sum_kind("deposit"), 1_000);
        assert_eq!(adapter.sum_kind("payout"), 0);

        let coord = ConcurrentCoordinator::new(adapter.clone(), Arc::new(ManualClock::new(300)));
        coord.register_project(vault).unwrap();

        // Attempt 1: refund_pending_dispute_bond succeeds (call #3), record_payout fails (call #4)
        adapter.set_fail_on(4);
        let first_outcomes = coord.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: pid.clone(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.clone(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert_eq!(first_outcomes.len(), 1);
        assert!(first_outcomes[0].is_err());
        assert_eq!(
            coord.get_project_snapshot(&pid).unwrap(),
            (10_000, 10_000, 0, 0, 0)
        );
        assert!(coord.verify_all_projects_integrity().is_ok());

        // Bond was already refunded 1x; principal has not been paid out yet
        assert_eq!(adapter.sum_kind("refund"), 1_000);
        assert_eq!(adapter.sum_kind("payout"), 0);

        // Attempt 2: retry after payout adapter recovers -> exact 1x bond refund, exact 1x principal payout
        adapter.clear_failure();
        let retry_outcomes = coord.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: pid.clone(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload,
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert_eq!(retry_outcomes.len(), 1);
        let outcome = retry_outcomes[0].as_ref().unwrap();
        assert!(outcome.passed);
        assert_eq!(outcome.new_status, BucketStatus::Released);
        assert_eq!(outcome.released_amount, 10_000);
        assert_eq!(
            coord.get_project_snapshot(&pid).unwrap(),
            (10_000, 0, 0, 10_000, 0)
        );
        assert!(coord.verify_all_projects_integrity().is_ok());

        let calls = adapter.calls();
        let bond_refund_count = calls
            .iter()
            .filter(|c| c.kind == "refund" && c.reason == "dispute_bond_returned")
            .count();
        let payout_count = calls
            .iter()
            .filter(|c| c.kind == "payout" && c.reason == "verifier_auto_release")
            .count();
        assert_eq!(bond_refund_count, 1);
        assert_eq!(payout_count, 1);
        assert_eq!(adapter.sum_kind("deposit"), 1_000);
        assert_eq!(adapter.sum_kind("refund"), 1_000);
        assert_eq!(adapter.sum_kind("payout"), 10_000);
        assert_eq!(calls.len(), 3);
    }
}
