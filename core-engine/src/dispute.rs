//! Conflict safeguards, partial dispute splits, arbitrator timeout escalation,
//! developer abandonment refunds, and bilateral mutual cancellation on `EscrowVault`.

use crate::escrow::{
    BucketStatus, DisputeRecord, EscrowVault, MutualCancelProposal, ReceiptAction,
};
use crate::{
    checked_add_money, CoreError, Money, SettlementAdapter, TimestampSecs, BPS_DENOMINATOR,
};

/// Configuration parameters governing disputes, bonds, and timeout windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisputeConfig {
    pub bond_amount: Money,
    pub evidence_window_secs: u64,
    pub arbitration_window_secs: u64,
    pub signature_window_secs: u64,
    pub abandonment_grace_secs: u64,
}

fn bucket_status_label(status: BucketStatus) -> &'static str {
    match status {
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

/// Overflow-free floor split `(primary, remainder)` for `bps` in `0..=10_000`.
fn split_by_bps_floor(total: Money, bps: u16) -> Result<(Money, Money), CoreError> {
    if u128::from(bps) > BPS_DENOMINATOR {
        return Err(CoreError::BpsTotalInvalid {
            actual: u32::from(bps),
        });
    }
    if bps == 0 {
        return Ok((0, total));
    }
    if u128::from(bps) == BPS_DENOMINATOR {
        return Ok((total, 0));
    }

    let q = total / BPS_DENOMINATOR;
    let r = total % BPS_DENOMINATOR;
    let b = u128::from(bps);
    let primary = q * b + (r * b) / BPS_DENOMINATOR;
    let remainder = total - primary;
    Ok((primary, remainder))
}

/// Overflow-free ceiling split `(disputed, undisputed)` for `disputed_bps` in `1..=10_000`.
/// Guarantees `disputed >= 1` whenever `total >= 1` so `BucketStatus::DisputeHold` always
/// maintains `dispute_hold_amount > 0`.
fn split_by_bps_ceil(total: Money, disputed_bps: u16) -> Result<(Money, Money), CoreError> {
    if disputed_bps == 0 {
        return Err(CoreError::InvalidInput(
            "disputed_bps must be in 1..=10000".to_string(),
        ));
    }
    if u128::from(disputed_bps) > BPS_DENOMINATOR {
        return Err(CoreError::BpsTotalInvalid {
            actual: u32::from(disputed_bps),
        });
    }
    if total == 0 {
        return Err(CoreError::InvalidState {
            expected: "non-zero locked milestone balance".to_string(),
            actual: "0".to_string(),
        });
    }
    if u128::from(disputed_bps) == BPS_DENOMINATOR {
        return Ok((total, 0));
    }

    let q = total / BPS_DENOMINATOR;
    let r = total % BPS_DENOMINATOR;
    let b = u128::from(disputed_bps);
    let rem_prod = r * b;
    let ceil_rem = rem_prod.div_ceil(BPS_DENOMINATOR);
    let disputed = q * b + ceil_rem;
    let undisputed = total - disputed;
    Ok((disputed, undisputed))
}

fn combine_tx_ids(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(a), Some(b)) => Some(format!("{a}+{b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

impl EscrowVault {
    /// Total dispute bond collateral currently held outside milestone principal pools.
    pub fn total_bonds_held(&self) -> Money {
        self.total_bonds_held
    }

    fn ensure_party(&self, caller_id: &str) -> Result<(), CoreError> {
        if caller_id != self.client_id && caller_id != self.developer_id {
            return Err(CoreError::Unauthorized(format!(
                "caller '{caller_id}' is not a party to project '{}'",
                self.project_id
            )));
        }
        Ok(())
    }

    /// Opens a dispute on an `InReview` milestone, locking the disputed portion into
    /// `BucketStatus::DisputeHold`, holding any bond in `total_bonds_held`, and immediately
    /// releasing any undisputed remainder to the developer.
    #[allow(clippy::too_many_arguments)]
    pub fn raise_dispute(
        &mut self,
        index: usize,
        caller_id: &str,
        disputed_bps: u16,
        bond_paid: Money,
        arbitrator_id: &str,
        cfg: &DisputeConfig,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<(Money, Money), CoreError> {
        let locked = {
            let b = self.bucket(index)?;
            self.ensure_party(caller_id)?;
            if arbitrator_id.trim().is_empty()
                || arbitrator_id == self.client_id
                || arbitrator_id == self.developer_id
            {
                return Err(CoreError::InvalidInput(
                    "arbitrator_id must be a non-empty neutral third party".to_string(),
                ));
            }
            match b.status {
                BucketStatus::DisputeHold => return Err(CoreError::DisputeAlreadyOpen(index)),
                s if s.is_terminal() => return Err(CoreError::AlreadySettled(index)),
                BucketStatus::AwaitingFunding => return Err(CoreError::UnfundedMilestone(index)),
                BucketStatus::InReview => {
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
                }
                other => {
                    return Err(CoreError::InvalidState {
                        expected: "InReview".to_string(),
                        actual: bucket_status_label(other).to_string(),
                    });
                }
            }
        };

        let (disputed, undisputed) = split_by_bps_ceil(locked, disputed_bps)?;

        if bond_paid < cfg.bond_amount {
            return Err(CoreError::InsufficientFunding {
                required: cfg.bond_amount,
                provided: bond_paid,
            });
        }
        if bond_paid > cfg.bond_amount {
            return Err(CoreError::AllocationMismatch {
                expected: cfg.bond_amount,
                actual: bond_paid,
            });
        }

        let b_new_released = checked_add_money(
            self.bucket(index)?.released_amount,
            undisputed,
            "bucket.released_amount",
        )?;
        let new_total_dispute_hold = checked_add_money(
            self.total_dispute_hold,
            disputed,
            "vault.total_dispute_hold",
        )?;
        let new_total_released =
            checked_add_money(self.total_released, undisputed, "vault.total_released")?;
        let new_total_bonds_held = checked_add_money(
            self.total_bonds_held,
            cfg.bond_amount,
            "vault.total_bonds_held",
        )?;

        let existing_pending_bond = self.bucket(index)?.pending_dispute_bond.clone();
        let bond_tx = match existing_pending_bond {
            Some((prev_payer, prev_amount, prev_tx))
                if prev_payer == caller_id && prev_amount == cfg.bond_amount =>
            {
                prev_tx
            }
            Some((prev_payer, prev_amount, _)) => {
                if prev_amount > 0 {
                    let _ = adapter.record_refund(
                        &self.project_id,
                        &prev_payer,
                        prev_amount,
                        "dispute_bond_returned",
                    )?;
                }
                self.bucket_mut(index)?.pending_dispute_bond = None;
                if cfg.bond_amount > 0 {
                    let tx =
                        adapter.record_deposit(&self.project_id, caller_id, cfg.bond_amount)?;
                    self.bucket_mut(index)?.pending_dispute_bond =
                        Some((caller_id.to_string(), cfg.bond_amount, Some(tx.clone())));
                    Some(tx)
                } else {
                    None
                }
            }
            None => {
                if cfg.bond_amount > 0 {
                    let tx =
                        adapter.record_deposit(&self.project_id, caller_id, cfg.bond_amount)?;
                    self.bucket_mut(index)?.pending_dispute_bond =
                        Some((caller_id.to_string(), cfg.bond_amount, Some(tx.clone())));
                    Some(tx)
                } else {
                    None
                }
            }
        };

        let payout_tx = if undisputed > 0 {
            Some(adapter.record_payout(
                &self.project_id,
                &self.developer_id,
                undisputed,
                "dispute_undisputed_release",
            )?)
        } else {
            None
        };
        let tx_id = combine_tx_ids(bond_tx, payout_tx);

        let evidence_deadline = now.saturating_add(cfg.evidence_window_secs);
        let arbitration_deadline = now.saturating_add(cfg.arbitration_window_secs);

        {
            let b = self.bucket_mut(index)?;
            b.status = BucketStatus::DisputeHold;
            b.locked_amount = 0;
            b.dispute_hold_amount = disputed;
            b.released_amount = b_new_released;
            b.mutual_cancel = None;
            b.pending_dispute_bond = None;
            b.dispute = Some(DisputeRecord {
                raised_by: caller_id.to_string(),
                arbitrator_id: arbitrator_id.to_string(),
                fallback_arbitrator_id: None,
                disputed_bps,
                undisputed_released: undisputed,
                disputed_amount: disputed,
                bond_amount: cfg.bond_amount,
                bond_payer: caller_id.to_string(),
                evidence_deadline,
                arbitration_deadline,
                signature_window_secs: cfg.signature_window_secs,
                signature_deadline: None,
                client_evidence: None,
                developer_evidence: None,
                ruling_dev_bps: None,
                ruled_at: None,
                client_acknowledged: false,
                developer_acknowledged: false,
                escalated: false,
                payout_settled: false,
                refund_settled: false,
                bond_settled: false,
                payout_tx: None,
                refund_tx: None,
                bond_tx: None,
            });
        }

        self.total_locked -= locked;
        self.total_dispute_hold = new_total_dispute_hold;
        self.total_released = new_total_released;
        self.total_bonds_held = new_total_bonds_held;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::DisputeOpened,
            disputed,
            tx_id,
            format!(
                "milestone {index} dispute opened by '{caller_id}' (disputed_bps={disputed_bps}, held={disputed}, undisputed_released={undisputed})"
            ),
        );
        self.verify_conservation()?;
        Ok((undisputed, disputed))
    }

    /// Submits an evidence digest for an open, unruled dispute within the evidence window.
    pub fn submit_evidence(
        &mut self,
        index: usize,
        caller_id: &str,
        evidence_hash: [u8; 32],
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        let _ = self.bucket(index)?;
        self.ensure_party(caller_id)?;

        let is_client = caller_id == self.client_id;
        {
            let b = self.bucket_mut(index)?;
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::DisputeHold {
                return Err(CoreError::InvalidState {
                    expected: "DisputeHold".to_string(),
                    actual: bucket_status_label(b.status).to_string(),
                });
            }
            let d = b.dispute.as_mut().ok_or_else(|| CoreError::InvalidState {
                expected: "active DisputeRecord".to_string(),
                actual: "missing DisputeRecord".to_string(),
            })?;
            if d.ruling_dev_bps.is_some() {
                return Err(CoreError::InvalidState {
                    expected: "unruled dispute".to_string(),
                    actual: "ruling already submitted".to_string(),
                });
            }
            if now > d.evidence_deadline {
                return Err(CoreError::DeadlinePassed {
                    deadline: d.evidence_deadline,
                    now,
                });
            }
            if is_client {
                d.client_evidence = Some(evidence_hash);
            } else {
                d.developer_evidence = Some(evidence_hash);
            }
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::EvidenceSubmitted,
            0,
            None,
            format!("milestone {index} evidence submitted by '{caller_id}'"),
        );
        self.verify_conservation()
    }

    /// Escalates an unruled dispute to a neutral fallback arbitrator once `arbitration_deadline`
    /// has been reached (`now >= arbitration_deadline`).
    pub fn escalate_arbitrator_timeout(
        &mut self,
        index: usize,
        caller_id: &str,
        fallback_arbitrator_id: &str,
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        let _ = self.bucket(index)?;
        self.ensure_party(caller_id)?;

        let client_id = self.client_id.clone();
        let developer_id = self.developer_id.clone();
        {
            let b = self.bucket_mut(index)?;
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::DisputeHold {
                return Err(CoreError::InvalidState {
                    expected: "DisputeHold".to_string(),
                    actual: bucket_status_label(b.status).to_string(),
                });
            }
            let d = b.dispute.as_mut().ok_or_else(|| CoreError::InvalidState {
                expected: "active DisputeRecord".to_string(),
                actual: "missing DisputeRecord".to_string(),
            })?;
            if d.ruling_dev_bps.is_some() {
                return Err(CoreError::InvalidState {
                    expected: "unruled dispute".to_string(),
                    actual: "ruling already submitted".to_string(),
                });
            }
            if d.escalated {
                return Err(CoreError::InvalidState {
                    expected: "non-escalated dispute".to_string(),
                    actual: "already escalated".to_string(),
                });
            }
            if fallback_arbitrator_id.trim().is_empty()
                || fallback_arbitrator_id == client_id
                || fallback_arbitrator_id == developer_id
                || fallback_arbitrator_id == d.arbitrator_id
            {
                return Err(CoreError::InvalidInput(
                    "fallback_arbitrator_id must be a distinct neutral third party".to_string(),
                ));
            }
            if now < d.arbitration_deadline {
                return Err(CoreError::DeadlineNotReached {
                    deadline: d.arbitration_deadline,
                    now,
                });
            }
            d.fallback_arbitrator_id = Some(fallback_arbitrator_id.to_string());
            d.escalated = true;
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::ArbitratorEscalated,
            0,
            None,
            format!(
                "milestone {index} escalated to fallback arbitrator '{fallback_arbitrator_id}' by '{caller_id}'"
            ),
        );
        self.verify_conservation()
    }

    /// Records the active arbitrator's split ruling (`dev_bps` in `0..=10_000`) over the held
    /// disputed principal and opens the acknowledgement/finalization signature window.
    pub fn submit_ruling(
        &mut self,
        index: usize,
        arbitrator_id: &str,
        dev_bps: u16,
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        {
            let b = self.bucket_mut(index)?;
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::DisputeHold {
                return Err(CoreError::InvalidState {
                    expected: "DisputeHold".to_string(),
                    actual: bucket_status_label(b.status).to_string(),
                });
            }
            let d = b.dispute.as_mut().ok_or_else(|| CoreError::InvalidState {
                expected: "active DisputeRecord".to_string(),
                actual: "missing DisputeRecord".to_string(),
            })?;
            if d.ruling_dev_bps.is_some() {
                return Err(CoreError::InvalidState {
                    expected: "unruled dispute".to_string(),
                    actual: "ruling already submitted".to_string(),
                });
            }
            let active_arbitrator = if d.escalated {
                d.fallback_arbitrator_id.as_deref()
            } else {
                Some(d.arbitrator_id.as_str())
            };
            if active_arbitrator != Some(arbitrator_id) {
                return Err(CoreError::Unauthorized(format!(
                    "caller '{arbitrator_id}' is not the active arbitrator"
                )));
            }
            if u128::from(dev_bps) > BPS_DENOMINATOR {
                return Err(CoreError::BpsTotalInvalid {
                    actual: u32::from(dev_bps),
                });
            }
            d.ruling_dev_bps = Some(dev_bps);
            d.ruled_at = Some(now);
            d.signature_deadline = Some(now.saturating_add(d.signature_window_secs));
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::RulingSubmitted,
            0,
            None,
            format!("milestone {index} ruling submitted by '{arbitrator_id}' (dev_bps={dev_bps})"),
        );
        self.verify_conservation()
    }

    /// Acknowledges a submitted ruling (2-party before `signature_deadline`) or finalizes it
    /// immediately once both parties acknowledge or `now >= signature_deadline` (permissionless).
    /// Returns `(0, 0)` on the first pre-deadline acknowledgement, and `(dev_award, client_refund)`
    /// upon final settlement.
    pub fn acknowledge_or_finalize_ruling(
        &mut self,
        index: usize,
        caller_id: &str,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<(Money, Money), CoreError> {
        let is_client = caller_id == self.client_id;
        let is_dev = caller_id == self.developer_id;
        let (
            held,
            dev_bps,
            bond_amount,
            bond_payer,
            next_client_ack,
            next_dev_ack,
            should_finalize,
            payout_settled,
            refund_settled,
            bond_settled,
            saved_payout_tx,
            saved_refund_tx,
            saved_bond_tx,
        ) = {
            let b = self.bucket(index)?;
            if b.status.is_terminal() {
                return Err(CoreError::AlreadySettled(index));
            }
            if b.status != BucketStatus::DisputeHold {
                return Err(CoreError::InvalidState {
                    expected: "DisputeHold".to_string(),
                    actual: bucket_status_label(b.status).to_string(),
                });
            }
            let held = b.dispute_hold_amount;
            let d = b.dispute.as_ref().ok_or_else(|| CoreError::InvalidState {
                expected: "active DisputeRecord".to_string(),
                actual: "missing DisputeRecord".to_string(),
            })?;
            let dev_bps = d.ruling_dev_bps.ok_or_else(|| CoreError::InvalidState {
                expected: "submitted ruling".to_string(),
                actual: "ruling not submitted".to_string(),
            })?;
            let sig_deadline = d
                .signature_deadline
                .ok_or_else(|| CoreError::InvalidState {
                    expected: "signature_deadline set".to_string(),
                    actual: "signature_deadline missing".to_string(),
                })?;

            let (next_c, next_d, ready) = if now < sig_deadline {
                if !is_client && !is_dev {
                    return Err(CoreError::Unauthorized(format!(
                        "caller '{caller_id}' cannot finalize before signature_deadline {sig_deadline}"
                    )));
                }
                let next_c = d.client_acknowledged || is_client;
                let next_d = d.developer_acknowledged || is_dev;
                (next_c, next_d, next_c && next_d)
            } else {
                (d.client_acknowledged, d.developer_acknowledged, true)
            };

            (
                held,
                dev_bps,
                d.bond_amount,
                d.bond_payer.clone(),
                next_c,
                next_d,
                ready,
                d.payout_settled,
                d.refund_settled,
                d.bond_settled,
                d.payout_tx.clone(),
                d.refund_tx.clone(),
                d.bond_tx.clone(),
            )
        };

        if !should_finalize {
            let d = self.bucket_mut(index)?.dispute.as_mut().ok_or_else(|| {
                CoreError::InvalidState {
                    expected: "active DisputeRecord".to_string(),
                    actual: "missing DisputeRecord".to_string(),
                }
            })?;
            d.client_acknowledged = next_client_ack;
            d.developer_acknowledged = next_dev_ack;
            return Ok((0, 0));
        }

        let (dev_award, client_refund) = split_by_bps_floor(held, dev_bps)?;

        let b_new_released = checked_add_money(
            self.bucket(index)?.released_amount,
            dev_award,
            "bucket.released_amount",
        )?;
        let b_new_refunded = checked_add_money(
            self.bucket(index)?.refunded_amount,
            client_refund,
            "bucket.refunded_amount",
        )?;
        let v_new_released =
            checked_add_money(self.total_released, dev_award, "vault.total_released")?;
        let v_new_refunded =
            checked_add_money(self.total_refunded, client_refund, "vault.total_refunded")?;

        let payout_tx = if dev_award > 0 {
            if !payout_settled {
                let tx = adapter.record_payout(
                    &self.project_id,
                    &self.developer_id,
                    dev_award,
                    "dispute_ruling_payout",
                )?;
                let d = self.bucket_mut(index)?.dispute.as_mut().ok_or_else(|| {
                    CoreError::InvalidState {
                        expected: "active DisputeRecord".to_string(),
                        actual: "missing DisputeRecord".to_string(),
                    }
                })?;
                d.payout_settled = true;
                d.payout_tx = Some(tx.clone());
                Some(tx)
            } else {
                saved_payout_tx
            }
        } else {
            None
        };
        let refund_tx = if client_refund > 0 {
            if !refund_settled {
                let tx = adapter.record_refund(
                    &self.project_id,
                    &self.client_id,
                    client_refund,
                    "dispute_ruling_refund",
                )?;
                let d = self.bucket_mut(index)?.dispute.as_mut().ok_or_else(|| {
                    CoreError::InvalidState {
                        expected: "active DisputeRecord".to_string(),
                        actual: "missing DisputeRecord".to_string(),
                    }
                })?;
                d.refund_settled = true;
                d.refund_tx = Some(tx.clone());
                Some(tx)
            } else {
                saved_refund_tx
            }
        } else {
            None
        };
        let bond_tx = if bond_amount > 0 {
            if !bond_settled {
                let tx = if bond_payer == self.client_id {
                    if u128::from(dev_bps) == BPS_DENOMINATOR {
                        adapter.record_payout(
                            &self.project_id,
                            &self.developer_id,
                            bond_amount,
                            "dispute_bond_forfeited",
                        )?
                    } else {
                        adapter.record_refund(
                            &self.project_id,
                            &self.client_id,
                            bond_amount,
                            "dispute_bond_returned",
                        )?
                    }
                } else if dev_bps == 0 {
                    adapter.record_refund(
                        &self.project_id,
                        &self.client_id,
                        bond_amount,
                        "dispute_bond_forfeited",
                    )?
                } else {
                    adapter.record_payout(
                        &self.project_id,
                        &self.developer_id,
                        bond_amount,
                        "dispute_bond_returned",
                    )?
                };
                let d = self.bucket_mut(index)?.dispute.as_mut().ok_or_else(|| {
                    CoreError::InvalidState {
                        expected: "active DisputeRecord".to_string(),
                        actual: "missing DisputeRecord".to_string(),
                    }
                })?;
                d.bond_settled = true;
                d.bond_tx = Some(tx.clone());
                Some(tx)
            } else {
                saved_bond_tx
            }
        } else {
            None
        };
        let tx_id = combine_tx_ids(combine_tx_ids(payout_tx, refund_tx), bond_tx);

        {
            let b = self.bucket_mut(index)?;
            if let Some(d) = b.dispute.as_mut() {
                d.client_acknowledged = next_client_ack;
                d.developer_acknowledged = next_dev_ack;
            }
            b.dispute_hold_amount = 0;
            b.released_amount = b_new_released;
            b.refunded_amount = b_new_refunded;
            b.status = BucketStatus::Settled;
            b.settled_at = Some(now);
        }

        self.total_dispute_hold -= held;
        self.total_released = v_new_released;
        self.total_refunded = v_new_refunded;
        self.total_bonds_held -= bond_amount;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::DisputeFinalized,
            held,
            tx_id,
            format!(
                "milestone {index} dispute finalized (dev_award={dev_award}, client_refund={client_refund}, bond={bond_amount})"
            ),
        );
        self.verify_conservation()?;
        Ok((dev_award, client_refund))
    }

    /// Allows the client to recover locked funds for a milestone that remains unsubmitted
    /// (`FundedPendingWork | InProgress`) past `deadline_secs + grace_secs`.
    /// Blocked once a deliverable is submitted (`InReview`) or disputed (`DisputeHold`).
    pub fn claim_abandonment_refund(
        &mut self,
        index: usize,
        caller_id: &str,
        grace_secs: u64,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<Money, CoreError> {
        let locked = {
            let b = self.bucket(index)?;
            if caller_id != self.client_id {
                return Err(CoreError::Unauthorized(format!(
                    "only client '{}' can claim abandonment refund",
                    self.client_id
                )));
            }
            match b.status {
                BucketStatus::AwaitingFunding => return Err(CoreError::UnfundedMilestone(index)),
                BucketStatus::Released | BucketStatus::Refunded | BucketStatus::Settled => {
                    return Err(CoreError::AlreadySettled(index));
                }
                BucketStatus::InReview | BucketStatus::DisputeHold => {
                    return Err(CoreError::ImproperWithdrawalBlocked(format!(
                        "milestone {index} is {}; cannot claim abandonment refund after submission or dispute",
                        bucket_status_label(b.status)
                    )));
                }
                BucketStatus::FundedPendingWork | BucketStatus::InProgress => {
                    if b.mutual_cancel
                        .as_ref()
                        .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
                    {
                        return Err(CoreError::InvalidState {
                            expected: "no partially settled mutual cancel".to_string(),
                            actual: "mutual cancel settlement in progress".to_string(),
                        });
                    }
                    let cutoff = b.deadline_secs.saturating_add(grace_secs);
                    if now < cutoff {
                        return Err(CoreError::DeadlineNotReached {
                            deadline: cutoff,
                            now,
                        });
                    }
                    b.locked_amount
                }
            }
        };

        let b_new_refunded = checked_add_money(
            self.bucket(index)?.refunded_amount,
            locked,
            "bucket.refunded_amount",
        )?;
        let v_new_refunded =
            checked_add_money(self.total_refunded, locked, "vault.total_refunded")?;

        let tx_id = adapter.record_refund(
            &self.project_id,
            &self.client_id,
            locked,
            "developer_abandonment_refund",
        )?;

        {
            let b = self.bucket_mut(index)?;
            b.locked_amount = 0;
            b.refunded_amount = b_new_refunded;
            b.status = BucketStatus::Refunded;
            b.settled_at = Some(now);
            b.mutual_cancel = None;
        }

        self.total_locked -= locked;
        self.total_refunded = v_new_refunded;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::AbandonmentRefunded,
            locked,
            Some(tx_id),
            format!("milestone {index} refunded due to developer abandonment"),
        );
        self.verify_conservation()?;
        Ok(locked)
    }

    /// Proposes a bilateral mutual cancellation split (`dev_bps` in `0..=10_000`) on a funded,
    /// non-disputed, non-terminal milestone without altering its active lifecycle state.
    pub fn propose_mutual_cancel(
        &mut self,
        index: usize,
        caller_id: &str,
        dev_bps: u16,
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        let _ = self.bucket(index)?;
        self.ensure_party(caller_id)?;
        if u128::from(dev_bps) > BPS_DENOMINATOR {
            return Err(CoreError::BpsTotalInvalid {
                actual: u32::from(dev_bps),
            });
        }

        {
            let b = self.bucket_mut(index)?;
            match b.status {
                BucketStatus::AwaitingFunding => return Err(CoreError::UnfundedMilestone(index)),
                BucketStatus::DisputeHold => return Err(CoreError::DisputeAlreadyOpen(index)),
                BucketStatus::Released | BucketStatus::Refunded | BucketStatus::Settled => {
                    return Err(CoreError::AlreadySettled(index));
                }
                BucketStatus::FundedPendingWork
                | BucketStatus::InProgress
                | BucketStatus::InReview => {
                    if b.mutual_cancel
                        .as_ref()
                        .is_some_and(|mc| mc.payout_settled || mc.refund_settled)
                    {
                        return Err(CoreError::InvalidState {
                            expected: "no partially settled mutual cancel".to_string(),
                            actual: "mutual cancel settlement in progress".to_string(),
                        });
                    }
                    b.mutual_cancel = Some(MutualCancelProposal {
                        proposer: caller_id.to_string(),
                        dev_bps,
                        proposed_at: now,
                        payout_settled: false,
                        refund_settled: false,
                        payout_tx: None,
                        refund_tx: None,
                    });
                }
            }
        }

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::MutualCancelProposed,
            0,
            None,
            format!(
                "milestone {index} mutual cancel proposed by '{caller_id}' (dev_bps={dev_bps})"
            ),
        );
        self.verify_conservation()
    }

    /// Accepts a pending mutual cancellation proposal from the counterparty, settling the
    /// milestone bucket into `BucketStatus::Settled` and disbursing `(dev_amt, client_amt)`.
    pub fn accept_mutual_cancel(
        &mut self,
        index: usize,
        caller_id: &str,
        now: TimestampSecs,
        adapter: &dyn SettlementAdapter,
    ) -> Result<(Money, Money), CoreError> {
        let (locked, dev_bps, payout_settled, refund_settled, saved_payout_tx, saved_refund_tx) = {
            let b = self.bucket(index)?;
            self.ensure_party(caller_id)?;
            match b.status {
                BucketStatus::AwaitingFunding => return Err(CoreError::UnfundedMilestone(index)),
                BucketStatus::DisputeHold => return Err(CoreError::DisputeAlreadyOpen(index)),
                BucketStatus::Released | BucketStatus::Refunded | BucketStatus::Settled => {
                    return Err(CoreError::AlreadySettled(index));
                }
                BucketStatus::FundedPendingWork
                | BucketStatus::InProgress
                | BucketStatus::InReview => {
                    let prop = b
                        .mutual_cancel
                        .as_ref()
                        .ok_or_else(|| CoreError::InvalidState {
                            expected: "mutual cancel proposal pending".to_string(),
                            actual: "no mutual cancel proposal".to_string(),
                        })?;
                    if !(prop.payout_settled || prop.refund_settled) {
                        if let Some(sub) = b.submitted_at {
                            if prop.proposed_at < sub {
                                return Err(CoreError::InvalidState {
                                    expected:
                                        "mutual cancel proposal created at or after deliverable submission"
                                            .to_string(),
                                    actual: format!(
                                        "stale mutual cancel proposal at {} precedes deliverable submission at {}",
                                        prop.proposed_at, sub
                                    ),
                                });
                            }
                        }
                    }
                    if caller_id == prop.proposer {
                        let expected = if prop.proposer == self.client_id {
                            self.developer_id.clone()
                        } else {
                            self.client_id.clone()
                        };
                        return Err(CoreError::WrongTurn {
                            expected,
                            actual: caller_id.to_string(),
                        });
                    }
                    (
                        b.locked_amount,
                        prop.dev_bps,
                        prop.payout_settled,
                        prop.refund_settled,
                        prop.payout_tx.clone(),
                        prop.refund_tx.clone(),
                    )
                }
            }
        };

        let (dev_amt, client_amt) = split_by_bps_floor(locked, dev_bps)?;

        let b_new_released = checked_add_money(
            self.bucket(index)?.released_amount,
            dev_amt,
            "bucket.released_amount",
        )?;
        let b_new_refunded = checked_add_money(
            self.bucket(index)?.refunded_amount,
            client_amt,
            "bucket.refunded_amount",
        )?;
        let v_new_released =
            checked_add_money(self.total_released, dev_amt, "vault.total_released")?;
        let v_new_refunded =
            checked_add_money(self.total_refunded, client_amt, "vault.total_refunded")?;

        self.refund_pending_dispute_bond(index, adapter)?;

        let payout_tx = if dev_amt > 0 {
            if !payout_settled {
                let tx = adapter.record_payout(
                    &self.project_id,
                    &self.developer_id,
                    dev_amt,
                    "mutual_cancel_payout",
                )?;
                let mc = self
                    .bucket_mut(index)?
                    .mutual_cancel
                    .as_mut()
                    .ok_or_else(|| CoreError::InvalidState {
                        expected: "mutual cancel proposal pending".to_string(),
                        actual: "no mutual cancel proposal".to_string(),
                    })?;
                mc.payout_settled = true;
                mc.payout_tx = Some(tx.clone());
                Some(tx)
            } else {
                saved_payout_tx
            }
        } else {
            None
        };
        let refund_tx = if client_amt > 0 {
            if !refund_settled {
                let tx = adapter.record_refund(
                    &self.project_id,
                    &self.client_id,
                    client_amt,
                    "mutual_cancel_refund",
                )?;
                let mc = self
                    .bucket_mut(index)?
                    .mutual_cancel
                    .as_mut()
                    .ok_or_else(|| CoreError::InvalidState {
                        expected: "mutual cancel proposal pending".to_string(),
                        actual: "no mutual cancel proposal".to_string(),
                    })?;
                mc.refund_settled = true;
                mc.refund_tx = Some(tx.clone());
                Some(tx)
            } else {
                saved_refund_tx
            }
        } else {
            None
        };
        let tx_id = combine_tx_ids(payout_tx, refund_tx);

        {
            let b = self.bucket_mut(index)?;
            b.locked_amount = 0;
            b.released_amount = b_new_released;
            b.refunded_amount = b_new_refunded;
            b.status = BucketStatus::Settled;
            b.settled_at = Some(now);
            b.mutual_cancel = None;
        }

        self.total_locked -= locked;
        self.total_released = v_new_released;
        self.total_refunded = v_new_refunded;

        self.record_receipt(
            now,
            Some(index),
            ReceiptAction::MutualCancelExecuted,
            locked,
            tx_id,
            format!(
                "milestone {index} mutual cancel executed by '{caller_id}' (dev_amt={dev_amt}, client_amt={client_amt})"
            ),
        );
        self.verify_conservation()?;
        Ok((dev_amt, client_amt))
    }
}
