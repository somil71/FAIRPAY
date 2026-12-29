//! Per-project EscrowVault, isolated MilestoneBuckets, strict conservation math,
//! one-way commitment lock, and hash-chained LedgerReceipts.

use crate::negotiation::{NegotiationSession, NegotiationStatus};
use crate::sha256::Sha256Hasher;
use crate::{
    checked_add_money, CoreError, FundingMode, Money, PartyId, ProjectId, SettlementAdapter,
    TimestampSecs, VerificationMethod,
};

/// Lifecycle state of an individual milestone bucket inside an `EscrowVault`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketStatus {
    AwaitingFunding,
    FundedPendingWork,
    InProgress,
    InReview,
    DisputeHold,
    Released,
    Refunded,
    Settled,
}

impl BucketStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Released | Self::Refunded | Self::Settled)
    }

    pub(crate) fn is_unstarted(self) -> bool {
        matches!(self, Self::AwaitingFunding | Self::FundedPendingWork)
    }

    fn as_str(self) -> &'static str {
        match self {
            BucketStatus::AwaitingFunding => "AwaitingFunding",
            BucketStatus::FundedPendingWork => "FundedPendingWork",
            BucketStatus::InProgress => "InProgress",
            BucketStatus::InReview => "InReview",
            BucketStatus::DisputeHold => "DisputeHold",
            BucketStatus::Released => "Released",
            BucketStatus::Refunded => "Refunded",
            BucketStatus::Settled => "Settled",
        }
    }
}

/// Forward-compatible dispute state slot for M2 (`dispute.rs`).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisputeRecord {
    pub(crate) raised_by: PartyId,
    pub(crate) arbitrator_id: PartyId,
    pub(crate) fallback_arbitrator_id: Option<PartyId>,
    pub(crate) disputed_bps: u16,
    pub(crate) undisputed_released: Money,
    pub(crate) disputed_amount: Money,
    pub(crate) bond_amount: Money,
    pub(crate) bond_payer: PartyId,
    pub(crate) evidence_deadline: TimestampSecs,
    pub(crate) arbitration_deadline: TimestampSecs,
    pub(crate) signature_window_secs: u64,
    pub(crate) signature_deadline: Option<TimestampSecs>,
    pub(crate) client_evidence: Option<[u8; 32]>,
    pub(crate) developer_evidence: Option<[u8; 32]>,
    pub(crate) ruling_dev_bps: Option<u16>,
    pub(crate) ruled_at: Option<TimestampSecs>,
    pub(crate) client_acknowledged: bool,
    pub(crate) developer_acknowledged: bool,
    pub(crate) escalated: bool,
    pub(crate) payout_settled: bool,
    pub(crate) refund_settled: bool,
    pub(crate) bond_settled: bool,
    pub(crate) payout_tx: Option<String>,
    pub(crate) refund_tx: Option<String>,
    pub(crate) bond_tx: Option<String>,
}

/// Forward-compatible mutual cancellation proposal slot for M2 (`dispute.rs`).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MutualCancelProposal {
    pub(crate) proposer: PartyId,
    pub(crate) dev_bps: u16,
    pub(crate) proposed_at: TimestampSecs,
    pub(crate) payout_settled: bool,
    pub(crate) refund_settled: bool,
    pub(crate) payout_tx: Option<String>,
    pub(crate) refund_tx: Option<String>,
}

/// Isolated accounting and lifecycle bucket for a single milestone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneBucket {
    pub(crate) index: usize,
    pub(crate) title: String,
    pub(crate) deliverable_spec: String,
    pub(crate) acceptance_criteria: String,
    pub(crate) deadline_secs: TimestampSecs,
    pub(crate) review_window_secs: u64,
    pub(crate) allocated_amount: Money,
    pub(crate) verification_method: VerificationMethod,
    pub(crate) expected_artifact_hash: Option<[u8; 32]>,

    pub(crate) status: BucketStatus,
    pub(crate) locked_amount: Money,
    pub(crate) dispute_hold_amount: Money,
    pub(crate) released_amount: Money,
    pub(crate) refunded_amount: Money,

    pub(crate) funded_at: Option<TimestampSecs>,
    pub(crate) started_at: Option<TimestampSecs>,
    pub(crate) submitted_at: Option<TimestampSecs>,
    pub(crate) review_deadline: Option<TimestampSecs>,
    pub(crate) submitted_artifact_hash: Option<[u8; 32]>,
    pub(crate) settled_at: Option<TimestampSecs>,

    #[allow(dead_code)]
    pub(crate) dispute: Option<DisputeRecord>,
    #[allow(dead_code)]
    pub(crate) mutual_cancel: Option<MutualCancelProposal>,
    #[allow(dead_code)]
    pub(crate) pending_dispute_bond: Option<(PartyId, Money, Option<String>)>,
}

impl MilestoneBucket {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn deliverable_spec(&self) -> &str {
        &self.deliverable_spec
    }

    pub fn acceptance_criteria(&self) -> &str {
        &self.acceptance_criteria
    }

    pub fn deadline_secs(&self) -> TimestampSecs {
        self.deadline_secs
    }

    pub fn review_window_secs(&self) -> u64 {
        self.review_window_secs
    }

    pub fn allocated_amount(&self) -> Money {
        self.allocated_amount
    }

    pub fn verification_method(&self) -> VerificationMethod {
        self.verification_method
    }

    pub fn expected_artifact_hash(&self) -> Option<[u8; 32]> {
        self.expected_artifact_hash
    }

    pub fn status(&self) -> BucketStatus {
        self.status
    }

    pub fn locked_amount(&self) -> Money {
        self.locked_amount
    }

    pub fn dispute_hold_amount(&self) -> Money {
        self.dispute_hold_amount
    }

    pub fn released_amount(&self) -> Money {
        self.released_amount
    }

    pub fn refunded_amount(&self) -> Money {
        self.refunded_amount
    }

    pub fn funded_at(&self) -> Option<TimestampSecs> {
        self.funded_at
    }

    pub fn started_at(&self) -> Option<TimestampSecs> {
        self.started_at
    }

    pub fn submitted_at(&self) -> Option<TimestampSecs> {
        self.submitted_at
    }

    pub fn review_deadline(&self) -> Option<TimestampSecs> {
        self.review_deadline
    }

    pub fn submitted_artifact_hash(&self) -> Option<[u8; 32]> {
        self.submitted_artifact_hash
    }

    pub fn settled_at(&self) -> Option<TimestampSecs> {
        self.settled_at
    }
}

/// Action tag recorded in a hash-chained `LedgerReceipt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ReceiptAction {
    ProjectCreated = 1,
    MilestoneFunded = 2,
    MilestoneStarted = 3,
    DeliverableSubmitted = 4,
    MilestoneReleased = 5,
    AutoReleased = 6,
    ProjectCancelledRefund = 7,
    DisputeOpened = 8,
    EvidenceSubmitted = 9,
    RulingSubmitted = 10,
    ArbitratorEscalated = 11,
    DisputeFinalized = 12,
    AbandonmentRefunded = 13,
    MutualCancelProposed = 14,
    MutualCancelExecuted = 15,
    VerifierAutoReleased = 16,
}

/// Tamper-evident, hash-chained audit entry for every `EscrowVault` state transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerReceipt {
    pub seq: u64,
    pub timestamp: TimestampSecs,
    pub project_id: ProjectId,
    pub milestone_index: Option<usize>,
    pub action: ReceiptAction,
    pub amount: Money,
    pub total_deposited: Money,
    pub total_locked: Money,
    pub total_dispute_hold: Money,
    pub total_released: Money,
    pub total_refunded: Money,
    pub adapter_tx_id: Option<String>,
    pub detail: String,
    pub prev_hash: [u8; 32],
    pub entry_hash: [u8; 32],
}

impl LedgerReceipt {
    pub(crate) fn compute_hash(&self) -> [u8; 32] {
        let mut h = Sha256Hasher::new();
        h.update(b"FAIRPAY_RECEIPT_V1");
        h.update_u64(self.seq);
        h.update_u64(self.timestamp);
        h.update_str(&self.project_id);

        match self.milestone_index {
            None => h.update(&[0u8]),
            Some(idx) => {
                h.update(&[1u8]);
                h.update_u64(idx as u64);
            }
        }

        h.update(&[self.action as u8]);
        h.update_u128(self.amount);
        h.update_u128(self.total_deposited);
        h.update_u128(self.total_locked);
        h.update_u128(self.total_dispute_hold);
        h.update_u128(self.total_released);
        h.update_u128(self.total_refunded);

        match &self.adapter_tx_id {
            None => h.update(&[0u8]),
            Some(tx) => {
                h.update(&[1u8]);
                h.update_str(tx);
            }
        }

        h.update_str(&self.detail);
        h.update(&self.prev_hash);
        h.finalize()
    }
}

/// Isolated per-project escrow vault enforcing conservation and anti-clawback guarantees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscrowVault {
    pub(crate) project_id: ProjectId,
    pub(crate) client_id: PartyId,
    pub(crate) developer_id: PartyId,
    pub(crate) funding_mode: FundingMode,
    pub(crate) total_agreed_budget: Money,
    pub(crate) total_deposited: Money,
    pub(crate) total_locked: Money,
    pub(crate) total_dispute_hold: Money,
    pub(crate) total_released: Money,
    pub(crate) total_refunded: Money,
    #[allow(dead_code)]
    pub(crate) total_bonds_held: Money,
    pub(crate) buckets: Vec<MilestoneBucket>,
    pub(crate) receipts: Vec<LedgerReceipt>,
}

impl EscrowVault {
    /// Creates an isolated `EscrowVault` from an `Agreed` negotiation session.
    ///
    /// For `FundingMode::FullUpfront`, `initial_deposit` must equal `total_budget`.
    /// For `FundingMode::MilestoneGated`, `initial_deposit` must be `0` or an exact prefix
    /// sum `sum(milestones[0..k].allocated_amount)` so no bucket is ever partially funded.
    pub fn create_from_agreed(
        project_id: impl Into<String>,
        session: &mut NegotiationSession,
        initial_deposit: Money,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<Self, CoreError> {
        let project_id = project_id.into();
        if project_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "project_id must not be empty".to_string(),
            ));
        }

        if session.status() != NegotiationStatus::Agreed {
            return Err(CoreError::InvalidState {
                expected: "Agreed".to_string(),
                actual: format!("{:?}", session.status()),
            });
        }
        if now < session.last_action_at() {
            return Err(CoreError::InvalidInput(format!(
                "timestamp {now} cannot precede session last_action_at {}",
                session.last_action_at()
            )));
        }

        let milestones = session.milestones();
        if milestones.is_empty() {
            return Err(CoreError::InvalidInput(
                "cannot create escrow vault with zero milestones".to_string(),
            ));
        }

        let total_agreed_budget = session.total_budget();
        let mut checked_sum: Money = 0;
        for (idx, m) in milestones.iter().enumerate() {
            if m.allocated_amount == 0 {
                return Err(CoreError::InvalidInput(format!(
                    "milestone {idx} allocated_amount must be > 0"
                )));
            }
            if m.deadline_secs <= now {
                return Err(CoreError::DeadlinePassed {
                    deadline: m.deadline_secs,
                    now,
                });
            }
            checked_sum = checked_add_money(checked_sum, m.allocated_amount, "agreed budget")?;
        }
        if checked_sum != total_agreed_budget {
            return Err(CoreError::AllocationMismatch {
                expected: total_agreed_budget,
                actual: checked_sum,
            });
        }

        let funding_mode = session.funding_mode();
        let funded_count = match funding_mode {
            FundingMode::FullUpfront => {
                if initial_deposit < total_agreed_budget {
                    return Err(CoreError::InsufficientFunding {
                        required: total_agreed_budget,
                        provided: initial_deposit,
                    });
                }
                if initial_deposit > total_agreed_budget {
                    return Err(CoreError::AllocationMismatch {
                        expected: total_agreed_budget,
                        actual: initial_deposit,
                    });
                }
                milestones.len()
            }
            FundingMode::MilestoneGated => {
                if initial_deposit == 0 {
                    0
                } else {
                    let mut prefix_sum: Money = 0;
                    let mut matched_count: Option<usize> = None;
                    let mut next_prefix_above: Option<Money> = None;
                    for (idx, m) in milestones.iter().enumerate() {
                        prefix_sum = checked_add_money(prefix_sum, m.allocated_amount, "prefix")?;
                        if initial_deposit == prefix_sum {
                            matched_count = Some(idx + 1);
                            break;
                        }
                        if initial_deposit < prefix_sum && next_prefix_above.is_none() {
                            next_prefix_above = Some(prefix_sum);
                        }
                    }

                    match matched_count {
                        Some(k) => k,
                        None => {
                            let first_req = milestones[0].allocated_amount;
                            if initial_deposit < first_req {
                                return Err(CoreError::InsufficientFunding {
                                    required: first_req,
                                    provided: initial_deposit,
                                });
                            }
                            if initial_deposit > total_agreed_budget {
                                return Err(CoreError::AllocationMismatch {
                                    expected: total_agreed_budget,
                                    actual: initial_deposit,
                                });
                            }
                            return Err(CoreError::AllocationMismatch {
                                expected: next_prefix_above.unwrap_or(total_agreed_budget),
                                actual: initial_deposit,
                            });
                        }
                    }
                }
            }
        };

        let adapter_tx_id = if initial_deposit > 0 {
            Some(adapter.record_deposit(&project_id, session.client_id(), initial_deposit)?)
        } else {
            None
        };

        let client_id = session.client_id().to_string();
        let developer_id = session.developer_id().to_string();
        let buckets: Vec<MilestoneBucket> = milestones
            .iter()
            .enumerate()
            .map(|(idx, m)| {
                let is_funded = idx < funded_count;
                MilestoneBucket {
                    index: idx,
                    title: m.title.clone(),
                    deliverable_spec: m.deliverable_spec.clone(),
                    acceptance_criteria: m.acceptance_criteria.clone(),
                    deadline_secs: m.deadline_secs,
                    review_window_secs: m.review_window_secs,
                    allocated_amount: m.allocated_amount,
                    verification_method: m.verification_method,
                    expected_artifact_hash: m.expected_artifact_hash,
                    status: if is_funded {
                        BucketStatus::FundedPendingWork
                    } else {
                        BucketStatus::AwaitingFunding
                    },
                    locked_amount: if is_funded { m.allocated_amount } else { 0 },
                    dispute_hold_amount: 0,
                    released_amount: 0,
                    refunded_amount: 0,
                    funded_at: if is_funded { Some(now) } else { None },
                    started_at: None,
                    submitted_at: None,
                    review_deadline: None,
                    submitted_artifact_hash: None,
                    settled_at: None,
                    dispute: None,
                    mutual_cancel: None,
                    pending_dispute_bond: None,
                }
            })
            .collect();

        session.mark_locked(now)?;

        let mut vault = Self {
            project_id,
            client_id,
            developer_id,
            funding_mode,
            total_agreed_budget,
            total_deposited: initial_deposit,
            total_locked: initial_deposit,
            total_dispute_hold: 0,
            total_released: 0,
            total_refunded: 0,
            total_bonds_held: 0,
            buckets,
            receipts: Vec::new(),
        };

        vault.record_receipt(
            now,
            None,
            ReceiptAction::ProjectCreated,
            initial_deposit,
            adapter_tx_id,
            format!("vault created with {funded_count} funded milestone(s)"),
        );
        vault.verify_conservation()?;
        Ok(vault)
    }

    pub fn fund_milestone(
        &mut self,
        index: usize,
        amount: Money,
        caller_id: &str,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<(), CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }
        if caller_id != self.client_id {
            return Err(CoreError::Unauthorized(format!(
                "only client '{}' can fund milestones",
                self.client_id
            )));
        }

        let allocated = {
            let b = &self.buckets[index];
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::AwaitingFunding {
                return Err(CoreError::InvalidState {
                    expected: "AwaitingFunding".to_string(),
                    actual: b.status.as_str().to_string(),
                });
            }
            b.allocated_amount
        };

        if amount < allocated {
            return Err(CoreError::InsufficientFunding {
                required: allocated,
                provided: amount,
            });
        }
        if amount > allocated {
            return Err(CoreError::AllocationMismatch {
                expected: allocated,
                actual: amount,
            });
        }

        let tx_id = adapter.record_deposit(&self.project_id, &self.client_id, amount)?;

        let new_deposited = checked_add_money(self.total_deposited, amount, "total_deposited")?;
        let new_locked = checked_add_money(self.total_locked, amount, "total_locked")?;

        let b = &mut self.buckets[index];
        b.status = BucketStatus::FundedPendingWork;
        b.locked_amount = amount;
        b.funded_at = Some(now);
        self.total_deposited = new_deposited;
        self.total_locked = new_locked;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::MilestoneFunded,
            amount,
            Some(tx_id),
            format!("milestone {index} funded"),
        );
        self.verify_conservation()
    }

    pub fn start_milestone(
        &mut self,
        index: usize,
        caller_id: &str,
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }
        if caller_id != self.developer_id {
            return Err(CoreError::Unauthorized(format!(
                "only developer '{}' can start milestones",
                self.developer_id
            )));
        }

        {
            let b = &mut self.buckets[index];
            match b.status {
                BucketStatus::FundedPendingWork => {
                    if b.mutual_cancel
                        .as_ref()
                        .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
                    {
                        return Err(CoreError::InvalidState {
                            expected: "no partially settled mutual cancel".to_string(),
                            actual: "mutual cancel settlement in progress".to_string(),
                        });
                    }
                    b.status = BucketStatus::InProgress;
                    b.started_at = Some(now);
                }
                BucketStatus::AwaitingFunding => {
                    return Err(CoreError::UnfundedMilestone(index));
                }
                s if s.is_terminal() => {
                    return Err(CoreError::AlreadySettled(index));
                }
                other => {
                    return Err(CoreError::InvalidState {
                        expected: "FundedPendingWork".to_string(),
                        actual: other.as_str().to_string(),
                    });
                }
            }
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::MilestoneStarted,
            0,
            None,
            format!("milestone {index} work started"),
        );
        self.verify_conservation()
    }

    pub fn submit_deliverable(
        &mut self,
        index: usize,
        caller_id: &str,
        artifact_hash: [u8; 32],
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }
        if caller_id != self.developer_id {
            return Err(CoreError::Unauthorized(format!(
                "only developer '{}' can submit deliverables",
                self.developer_id
            )));
        }

        {
            let b = &mut self.buckets[index];
            match b.status {
                BucketStatus::InProgress => {
                    if b.mutual_cancel
                        .as_ref()
                        .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
                    {
                        return Err(CoreError::InvalidState {
                            expected: "no partially settled mutual cancel".to_string(),
                            actual: "mutual cancel settlement in progress".to_string(),
                        });
                    }
                    if b.verification_method == VerificationMethod::ArtifactHashMatch {
                        if let Some(expected) = b.expected_artifact_hash {
                            if artifact_hash != expected {
                                return Err(CoreError::VerificationFailed(format!(
                                    "milestone {index} artifact hash does not match expected hash"
                                )));
                            }
                        }
                    }
                    b.status = BucketStatus::InReview;
                    b.submitted_at = Some(now);
                    b.review_deadline = Some(now.saturating_add(b.review_window_secs));
                    b.submitted_artifact_hash = Some(artifact_hash);
                    b.mutual_cancel = None;
                }
                BucketStatus::AwaitingFunding => {
                    return Err(CoreError::UnfundedMilestone(index));
                }
                s if s.is_terminal() => {
                    return Err(CoreError::AlreadySettled(index));
                }
                other => {
                    return Err(CoreError::InvalidState {
                        expected: "InProgress".to_string(),
                        actual: other.as_str().to_string(),
                    });
                }
            }
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::DeliverableSubmitted,
            0,
            None,
            format!("milestone {index} deliverable submitted"),
        );
        self.verify_conservation()
    }

    pub fn approve_and_release(
        &mut self,
        index: usize,
        caller_id: &str,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<Money, CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }
        if caller_id != self.client_id {
            return Err(CoreError::Unauthorized(format!(
                "only client '{}' can approve and release milestones",
                self.client_id
            )));
        }

        let amount = {
            let b = &self.buckets[index];
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::InReview {
                return Err(CoreError::InvalidState {
                    expected: "InReview".to_string(),
                    actual: b.status.as_str().to_string(),
                });
            }
            if b.mutual_cancel
                .as_ref()
                .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
            {
                return Err(CoreError::InvalidState {
                    expected: "no partially settled mutual cancel".to_string(),
                    actual: "mutual cancel settlement in progress".to_string(),
                });
            }
            b.locked_amount
        };

        self.refund_pending_dispute_bond(index, adapter)?;

        let tx_id = adapter.record_payout(
            &self.project_id,
            &self.developer_id,
            amount,
            "milestone_approved",
        )?;

        let b_new_released = checked_add_money(
            self.buckets[index].released_amount,
            amount,
            "bucket.released_amount",
        )?;
        let new_total_released =
            checked_add_money(self.total_released, amount, "vault.total_released")?;

        let b = &mut self.buckets[index];
        b.locked_amount = 0;
        b.released_amount = b_new_released;
        b.status = BucketStatus::Released;
        b.settled_at = Some(now);
        b.mutual_cancel = None;
        self.total_locked -= amount;
        self.total_released = new_total_released;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::MilestoneReleased,
            amount,
            Some(tx_id),
            format!("milestone {index} approved and released"),
        );
        self.verify_conservation()?;
        Ok(amount)
    }

    /// Permissionless payout trigger when the client's review window has elapsed (`now >= review_deadline`).
    pub fn auto_release_expired(
        &mut self,
        index: usize,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<Money, CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }

        let (amount, deadline) = {
            let b = &self.buckets[index];
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::InReview {
                return Err(CoreError::InvalidState {
                    expected: "InReview".to_string(),
                    actual: b.status.as_str().to_string(),
                });
            }
            if b.mutual_cancel
                .as_ref()
                .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
            {
                return Err(CoreError::InvalidState {
                    expected: "no partially settled mutual cancel".to_string(),
                    actual: "mutual cancel settlement in progress".to_string(),
                });
            }
            let deadline = b.review_deadline.ok_or_else(|| CoreError::InvalidState {
                expected: "review_deadline set".to_string(),
                actual: "review_deadline missing".to_string(),
            })?;
            (b.locked_amount, deadline)
        };

        if now < deadline {
            return Err(CoreError::DeadlineNotReached { deadline, now });
        }

        self.refund_pending_dispute_bond(index, adapter)?;

        let tx_id = adapter.record_payout(
            &self.project_id,
            &self.developer_id,
            amount,
            "review_window_expired_auto_release",
        )?;

        let b_new_released = checked_add_money(
            self.buckets[index].released_amount,
            amount,
            "bucket.released_amount",
        )?;
        let new_total_released =
            checked_add_money(self.total_released, amount, "vault.total_released")?;

        let b = &mut self.buckets[index];
        b.locked_amount = 0;
        b.released_amount = b_new_released;
        b.status = BucketStatus::Released;
        b.settled_at = Some(now);
        b.mutual_cancel = None;
        self.total_locked -= amount;
        self.total_released = new_total_released;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::AutoReleased,
            amount,
            Some(tx_id),
            format!("milestone {index} auto-released after review deadline {deadline}"),
        );
        self.verify_conservation()?;
        Ok(amount)
    }

    /// Cancels an unstarted project and refunds any locked funds to the client.
    ///
    /// Enforces a strict one-way commitment lock across all buckets: if ANY milestone
    /// has moved beyond `AwaitingFunding | FundedPendingWork` (for example `InProgress`,
    /// `InReview`, `DisputeHold`, `Released`, or `Settled`), this returns
    /// `CoreError::ImproperWithdrawalBlocked` and moves zero funds.
    pub fn cancel_unstarted_project(
        &mut self,
        caller_id: &str,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<Money, CoreError> {
        if caller_id != self.client_id {
            return Err(CoreError::Unauthorized(format!(
                "only client '{}' can cancel an unstarted project",
                self.client_id
            )));
        }

        let mut all_refunded = true;
        let mut refund_total: Money = 0;

        for b in &self.buckets {
            if b.status != BucketStatus::Refunded {
                all_refunded = false;
            }
            if !b.status.is_unstarted() && b.status != BucketStatus::Refunded {
                return Err(CoreError::ImproperWithdrawalBlocked(format!(
                    "milestone {} is {:?}; cannot cancel project after work started or progressed",
                    b.index, b.status
                )));
            }
            if b.mutual_cancel
                .as_ref()
                .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
            {
                return Err(CoreError::InvalidState {
                    expected: "no partially settled mutual cancel".to_string(),
                    actual: "mutual cancel settlement in progress".to_string(),
                });
            }
            if b.status == BucketStatus::FundedPendingWork {
                refund_total = checked_add_money(refund_total, b.locked_amount, "refund_total")?;
            }
        }

        if all_refunded {
            return Err(CoreError::InvalidState {
                expected: "unstarted project".to_string(),
                actual: "already cancelled (Refunded)".to_string(),
            });
        }

        let tx_id = if refund_total > 0 {
            Some(adapter.record_refund(
                &self.project_id,
                &self.client_id,
                refund_total,
                "unstarted_project_cancelled",
            )?)
        } else {
            None
        };

        let new_total_refunded =
            checked_add_money(self.total_refunded, refund_total, "vault.total_refunded")?;

        for b in &mut self.buckets {
            match b.status {
                BucketStatus::FundedPendingWork => {
                    let amt = b.locked_amount;
                    b.locked_amount = 0;
                    b.refunded_amount = checked_add_money(b.refunded_amount, amt, "bucket.refund")?;
                    b.status = BucketStatus::Refunded;
                    b.settled_at = Some(now);
                    b.mutual_cancel = None;
                }
                BucketStatus::AwaitingFunding => {
                    b.status = BucketStatus::Refunded;
                    b.settled_at = Some(now);
                    b.mutual_cancel = None;
                }
                _ => {}
            }
        }

        self.total_locked -= refund_total;
        self.total_refunded = new_total_refunded;

        self.record_receipt(
            now,
            None,
            ReceiptAction::ProjectCancelledRefund,
            refund_total,
            tx_id,
            "unstarted project cancelled and locked funds refunded",
        );
        self.verify_conservation()?;
        Ok(refund_total)
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn developer_id(&self) -> &str {
        &self.developer_id
    }

    pub fn funding_mode(&self) -> FundingMode {
        self.funding_mode
    }

    pub fn total_agreed_budget(&self) -> Money {
        self.total_agreed_budget
    }

    pub fn total_deposited(&self) -> Money {
        self.total_deposited
    }

    pub fn total_locked(&self) -> Money {
        self.total_locked
    }

    pub fn total_dispute_hold(&self) -> Money {
        self.total_dispute_hold
    }

    pub fn total_released(&self) -> Money {
        self.total_released
    }

    pub fn total_refunded(&self) -> Money {
        self.total_refunded
    }

    pub fn bucket_status(&self, index: usize) -> Result<BucketStatus, CoreError> {
        self.buckets.get(index).map(|b| b.status).ok_or_else(|| {
            CoreError::InvalidInput(format!("milestone index {index} out of bounds"))
        })
    }

    pub fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    pub fn milestones(&self) -> &[MilestoneBucket] {
        &self.buckets
    }

    pub fn receipts(&self) -> &[LedgerReceipt] {
        &self.receipts
    }

    /// Verifies exact per-bucket and vault-level monetary conservation.
    pub fn verify_conservation(&self) -> Result<(), CoreError> {
        let mut sum_agreed: Money = 0;
        let mut sum_locked: Money = 0;
        let mut sum_hold: Money = 0;
        let mut sum_released: Money = 0;
        let mut sum_refunded: Money = 0;

        for b in &self.buckets {
            let bucket_total = checked_add_money(
                checked_add_money(b.locked_amount, b.dispute_hold_amount, "bucket")?,
                checked_add_money(b.released_amount, b.refunded_amount, "bucket")?,
                "bucket",
            )?;

            let valid = match b.status {
                BucketStatus::AwaitingFunding => bucket_total == 0,
                BucketStatus::FundedPendingWork
                | BucketStatus::InProgress
                | BucketStatus::InReview => {
                    b.locked_amount == b.allocated_amount
                        && b.dispute_hold_amount == 0
                        && b.released_amount == 0
                        && b.refunded_amount == 0
                }
                BucketStatus::DisputeHold => {
                    bucket_total == b.allocated_amount
                        && b.locked_amount == 0
                        && b.dispute_hold_amount > 0
                }
                BucketStatus::Released => {
                    b.locked_amount == 0
                        && b.dispute_hold_amount == 0
                        && b.released_amount == b.allocated_amount
                        && b.refunded_amount == 0
                }
                BucketStatus::Refunded => {
                    b.locked_amount == 0
                        && b.dispute_hold_amount == 0
                        && b.released_amount == 0
                        && (b.refunded_amount == b.allocated_amount || b.refunded_amount == 0)
                }
                BucketStatus::Settled => {
                    let settled_sum =
                        checked_add_money(b.released_amount, b.refunded_amount, "settled")?;
                    b.locked_amount == 0
                        && b.dispute_hold_amount == 0
                        && (settled_sum == b.allocated_amount || settled_sum == 0)
                }
            };

            if !valid {
                return Err(CoreError::ConservationViolation(format!(
                    "bucket {} ({:?}) balances invalid: alloc={}, locked={}, hold={}, rel={}, ref={}",
                    b.index,
                    b.status,
                    b.allocated_amount,
                    b.locked_amount,
                    b.dispute_hold_amount,
                    b.released_amount,
                    b.refunded_amount
                )));
            }

            sum_agreed = checked_add_money(sum_agreed, b.allocated_amount, "sum_agreed")?;
            sum_locked = checked_add_money(sum_locked, b.locked_amount, "sum_locked")?;
            sum_hold = checked_add_money(sum_hold, b.dispute_hold_amount, "sum_hold")?;
            sum_released = checked_add_money(sum_released, b.released_amount, "sum_released")?;
            sum_refunded = checked_add_money(sum_refunded, b.refunded_amount, "sum_refunded")?;
        }

        if sum_agreed != self.total_agreed_budget {
            return Err(CoreError::ConservationViolation(format!(
                "bucket agreed sum {sum_agreed} != total_agreed_budget {}",
                self.total_agreed_budget
            )));
        }
        if sum_locked != self.total_locked {
            return Err(CoreError::ConservationViolation(format!(
                "bucket locked sum {sum_locked} != total_locked {}",
                self.total_locked
            )));
        }
        if sum_hold != self.total_dispute_hold {
            return Err(CoreError::ConservationViolation(format!(
                "bucket hold sum {sum_hold} != total_dispute_hold {}",
                self.total_dispute_hold
            )));
        }
        if sum_released != self.total_released {
            return Err(CoreError::ConservationViolation(format!(
                "bucket released sum {sum_released} != total_released {}",
                self.total_released
            )));
        }
        if sum_refunded != self.total_refunded {
            return Err(CoreError::ConservationViolation(format!(
                "bucket refunded sum {sum_refunded} != total_refunded {}",
                self.total_refunded
            )));
        }

        let accounted = checked_add_money(
            checked_add_money(self.total_locked, self.total_dispute_hold, "vault")?,
            checked_add_money(self.total_released, self.total_refunded, "vault")?,
            "vault",
        )?;
        if accounted != self.total_deposited {
            return Err(CoreError::ConservationViolation(format!(
                "accounted {accounted} != total_deposited {}",
                self.total_deposited
            )));
        }
        if self.total_deposited > self.total_agreed_budget {
            return Err(CoreError::ConservationViolation(format!(
                "total_deposited {} > total_agreed_budget {}",
                self.total_deposited, self.total_agreed_budget
            )));
        }

        Ok(())
    }

    pub fn receipts_len(&self) -> usize {
        self.receipts.len()
    }

    /// Verifies the full SHA-256 hash chain and tail balance integrity of `LedgerReceipt` entries.
    pub fn verify_receipt_chain(&self) -> bool {
        if self.receipts.is_empty() {
            return false;
        }

        for (i, r) in self.receipts.iter().enumerate() {
            if r.seq != i as u64 {
                return false;
            }
            if r.project_id != self.project_id {
                return false;
            }
            let expected_prev = if i == 0 {
                [0u8; 32]
            } else {
                self.receipts[i - 1].entry_hash
            };
            if r.prev_hash != expected_prev {
                return false;
            }
            if r.entry_hash != r.compute_hash() {
                return false;
            }
        }

        let last = match self.receipts.last() {
            Some(r) => r,
            None => return false,
        };
        last.total_deposited == self.total_deposited
            && last.total_locked == self.total_locked
            && last.total_dispute_hold == self.total_dispute_hold
            && last.total_released == self.total_released
            && last.total_refunded == self.total_refunded
    }

    #[allow(dead_code)]
    pub(crate) fn bucket(&self, index: usize) -> Result<&MilestoneBucket, CoreError> {
        self.buckets.get(index).ok_or_else(|| {
            CoreError::InvalidInput(format!("milestone index {index} out of bounds"))
        })
    }

    #[allow(dead_code)]
    pub(crate) fn bucket_mut(&mut self, index: usize) -> Result<&mut MilestoneBucket, CoreError> {
        self.buckets.get_mut(index).ok_or_else(|| {
            CoreError::InvalidInput(format!("milestone index {index} out of bounds"))
        })
    }

    pub(crate) fn record_receipt(
        &mut self,
        timestamp: TimestampSecs,
        milestone_index: Option<usize>,
        action: ReceiptAction,
        amount: Money,
        adapter_tx_id: Option<String>,
        detail: impl Into<String>,
    ) {
        let seq = self.receipts.len() as u64;
        let prev_hash = self
            .receipts
            .last()
            .map(|r| r.entry_hash)
            .unwrap_or([0u8; 32]);

        let mut receipt = LedgerReceipt {
            seq,
            timestamp,
            project_id: self.project_id.clone(),
            milestone_index,
            action,
            amount,
            total_deposited: self.total_deposited,
            total_locked: self.total_locked,
            total_dispute_hold: self.total_dispute_hold,
            total_released: self.total_released,
            total_refunded: self.total_refunded,
            adapter_tx_id,
            detail: detail.into(),
            prev_hash,
            entry_hash: [0u8; 32],
        };
        receipt.entry_hash = receipt.compute_hash();
        self.receipts.push(receipt);
    }

    #[allow(dead_code)]
    pub(crate) fn refund_pending_dispute_bond(
        &mut self,
        index: usize,
        adapter: &dyn SettlementAdapter,
    ) -> Result<(), CoreError> {
        let pending = self.bucket(index)?.pending_dispute_bond.clone();
        if let Some((payer, amount, _)) = pending {
            if amount > 0 {
                let _ = adapter.record_refund(
                    &self.project_id,
                    &payer,
                    amount,
                    "dispute_bond_returned",
                )?;
            }
            self.bucket_mut(index)?.pending_dispute_bond = None;
        }
        Ok(())
    }

    /// M2 concurrent verifier hook: auto-releases an `InReview` milestone whose verification
    /// method is automated (`ArtifactHashMatch` or `RepoCommitCheck`).
    #[allow(dead_code)]
    pub(crate) fn verifier_auto_release(
        &mut self,
        index: usize,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
        detail: &str,
    ) -> Result<Money, CoreError> {
        let len = self.buckets.len();
        if index >= len {
            return Err(CoreError::InvalidInput(format!(
                "milestone index {index} out of bounds (count = {len})"
            )));
        }

        let amount = {
            let b = &self.buckets[index];
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::InReview {
                return Err(CoreError::InvalidState {
                    expected: "InReview".to_string(),
                    actual: b.status.as_str().to_string(),
                });
            }
            if b.mutual_cancel
                .as_ref()
                .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
            {
                return Err(CoreError::InvalidState {
                    expected: "no partially settled mutual cancel".to_string(),
                    actual: "mutual cancel settlement in progress".to_string(),
                });
            }
            if b.verification_method == VerificationMethod::ClientApprovalWithTimeout {
                return Err(CoreError::Unauthorized(
                    "ClientApprovalWithTimeout milestones cannot be auto-released by verifier without timeout"
                        .to_string(),
                ));
            }
            b.locked_amount
        };

        self.refund_pending_dispute_bond(index, adapter)?;

        let tx_id = adapter.record_payout(
            &self.project_id,
            &self.developer_id,
            amount,
            "verifier_auto_release",
        )?;

        let b_new_released = checked_add_money(
            self.buckets[index].released_amount,
            amount,
            "bucket.released_amount",
        )?;
        let new_total_released =
            checked_add_money(self.total_released, amount, "vault.total_released")?;

        let b = &mut self.buckets[index];
        b.locked_amount = 0;
        b.released_amount = b_new_released;
        b.status = BucketStatus::Released;
        b.settled_at = Some(now);
        b.mutual_cancel = None;
        self.total_locked -= amount;
        self.total_released = new_total_released;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::VerifierAutoReleased,
            amount,
            Some(tx_id),
            detail,
        );
        self.verify_conservation()?;
        Ok(amount)
    }
}

#[cfg(test)]
mod tests {
    use super::{BucketStatus, EscrowVault, ReceiptAction};
    use crate::negotiation::{MilestoneDraft, NegotiationSession, DEFAULT_REVIEW_WINDOW_SECS};
    use crate::{FundingMode, InMemoryLedgerAdapter, VerificationMethod};

    fn make_agreed_session() -> NegotiationSession {
        let m0 = MilestoneDraft {
            title: "Design".to_string(),
            deliverable_spec: "Spec doc".to_string(),
            acceptance_criteria: "Reviewed".to_string(),
            deadline_secs: 1_000_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 600,
            verification_method: VerificationMethod::ClientApprovalWithTimeout,
            expected_artifact_hash: None,
        };
        let m1 = MilestoneDraft {
            title: "Build".to_string(),
            deliverable_spec: "Binary".to_string(),
            acceptance_criteria: "Passes tests".to_string(),
            deadline_secs: 2_000_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 400,
            verification_method: VerificationMethod::ClientApprovalWithTimeout,
            expected_artifact_hash: None,
        };

        let mut sess = NegotiationSession::propose(
            "sess-tamper",
            "client-1",
            "dev-1",
            "client-1",
            "USD",
            FundingMode::FullUpfront,
            vec![m0, m1],
            3,
            3_600,
            100,
        )
        .unwrap();
        let hash = sess.current_terms_hash();
        sess.accept("dev-1", hash, 200).unwrap();
        sess
    }

    #[test]
    fn escrow_receipt_chain_tamper_detection() {
        let adapter = InMemoryLedgerAdapter::new();
        let mut sess = make_agreed_session();
        let mut vault =
            EscrowVault::create_from_agreed("proj-tamper", &mut sess, 1_000, 300, &adapter)
                .unwrap();
        vault.start_milestone(0, "dev-1", 400).unwrap();
        vault
            .submit_deliverable(0, "dev-1", [7u8; 32], 500)
            .unwrap();
        vault
            .approve_and_release(0, "client-1", 600, &adapter)
            .unwrap();
        assert!(vault.verify_receipt_chain());

        // 1. Mutate amount
        let mut v1 = vault.clone();
        v1.receipts[1].amount = 999;
        assert!(!v1.verify_receipt_chain());

        // 2. Mutate action
        let mut v2 = vault.clone();
        v2.receipts[1].action = ReceiptAction::AutoReleased;
        assert!(!v2.verify_receipt_chain());

        // 3. Mutate prev_hash
        let mut v3 = vault.clone();
        v3.receipts[2].prev_hash[0] ^= 0xff;
        assert!(!v3.verify_receipt_chain());

        // 4. Mutate entry_hash
        let mut v4 = vault.clone();
        v4.receipts[0].entry_hash[0] ^= 0x01;
        assert!(!v4.verify_receipt_chain());

        // 5. Drop middle receipt
        let mut v5 = vault.clone();
        v5.receipts.remove(1);
        assert!(!v5.verify_receipt_chain());

        // 6. Drop tail receipt (tail totals mismatch)
        let mut v6 = vault.clone();
        v6.receipts.pop();
        assert!(!v6.verify_receipt_chain());

        // 7. Empty receipts
        let mut v7 = vault.clone();
        v7.receipts.clear();
        assert!(!v7.verify_receipt_chain());
    }

    #[test]
    fn cancel_unstarted_project_clears_unsettled_mutual_cancel() {
        let adapter = InMemoryLedgerAdapter::new();
        let mut sess = make_agreed_session();
        let mut vault =
            EscrowVault::create_from_agreed("proj-mc-clear", &mut sess, 1_000, 300, &adapter)
                .unwrap();
        vault.propose_mutual_cancel(0, "dev-1", 5_000, 350).unwrap();
        assert!(vault.bucket(0).unwrap().mutual_cancel.is_some());

        let refunded = vault
            .cancel_unstarted_project("client-1", 400, &adapter)
            .unwrap();
        assert_eq!(refunded, 1_000);
        assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
        assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::Refunded);
        assert!(vault.bucket(0).unwrap().mutual_cancel.is_none());
        assert!(vault.bucket(1).unwrap().mutual_cancel.is_none());
        assert!(vault.verify_conservation().is_ok());
        assert!(vault.verify_receipt_chain());
    }
}
