//! Bilateral cost negotiation, structured milestone specification, and zero-dust BPS allocation.

use crate::sha256::Sha256Hasher;
use crate::{
    CoreError, FundingMode, Money, PartyId, TermsHash, TimestampSecs, VerificationMethod,
    BPS_DENOMINATOR,
};

/// Minimum allowed client review window (24 hours).
pub const MIN_REVIEW_WINDOW_SECS: u64 = 86_400;

/// Maximum allowed client review window (14 days).
pub const MAX_REVIEW_WINDOW_SECS: u64 = 1_209_600;

/// Default recommended client review window (48 hours).
pub const DEFAULT_REVIEW_WINDOW_SECS: u64 = 172_800;

/// Structured milestone proposal agreed upon during negotiation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneDraft {
    pub title: String,
    pub deliverable_spec: String,
    pub acceptance_criteria: String,
    pub deadline_secs: TimestampSecs,
    pub review_window_secs: u64,
    pub allocated_amount: Money,
    pub verification_method: VerificationMethod,
    pub expected_artifact_hash: Option<[u8; 32]>,
}

/// Allocates `total_budget` across `bps_splits` (summing to 10,000 bps) with zero dust loss.
///
/// Uses overflow-free decomposition `total_budget = q * 10_000 + r` (valid up to `u128::MAX`)
/// and distributes any integer-division remainder `+1` minor unit per milestone using the
/// Hamilton / largest-remainder method (prioritizing zero-floor slots so achievable `[floor, floor+1]`
/// positive splits succeed, then descending fractional remainder `(r * b_i) % 10_000`, descending
/// `bps_splits[i]`, and ascending index `i`), guaranteeing exact conservation `sum == total_budget`
/// and proportional monotonicity (`b_i <= b_j => alloc_i <= alloc_j`).
pub fn allocate_from_bps(total_budget: Money, bps_splits: &[u16]) -> Result<Vec<Money>, CoreError> {
    if bps_splits.is_empty() {
        return Err(CoreError::InvalidInput(
            "bps_splits must not be empty".to_string(),
        ));
    }
    if bps_splits.len() > BPS_DENOMINATOR as usize {
        return Err(CoreError::InvalidInput(format!(
            "bps_splits length {} exceeds maximum {BPS_DENOMINATOR}",
            bps_splits.len()
        )));
    }
    if total_budget == 0 {
        return Err(CoreError::InvalidInput(
            "total_budget must be > 0".to_string(),
        ));
    }

    for (idx, &bps) in bps_splits.iter().enumerate() {
        if bps == 0 {
            return Err(CoreError::InvalidInput(format!(
                "bps_splits[{idx}] must be > 0"
            )));
        }
    }

    let sum_bps: u32 = bps_splits
        .iter()
        .try_fold(0u32, |acc, &b| acc.checked_add(b as u32))
        .ok_or_else(|| CoreError::InvalidInput("bps_splits sum overflows u32".to_string()))?;
    if sum_bps != BPS_DENOMINATOR as u32 {
        return Err(CoreError::BpsTotalInvalid { actual: sum_bps });
    }

    let q = total_budget / BPS_DENOMINATOR;
    let r = total_budget % BPS_DENOMINATOR;

    let mut allocations = Vec::with_capacity(bps_splits.len());
    let mut remainders_frac = Vec::with_capacity(bps_splits.len());
    let mut floor_sum: Money = 0;

    for &bps in bps_splits {
        let b = bps as u128;
        let rb = r * b;
        let share = q * b + rb / BPS_DENOMINATOR;
        let frac = (rb % BPS_DENOMINATOR) as u32;
        floor_sum += share;
        allocations.push(share);
        remainders_frac.push(frac);
    }

    let remainder = total_budget - floor_sum;
    let mut order: Vec<usize> = (0..bps_splits.len()).collect();
    order.sort_by(|&i, &j| {
        (allocations[j] == 0)
            .cmp(&(allocations[i] == 0))
            .then_with(|| remainders_frac[j].cmp(&remainders_frac[i]))
            .then_with(|| bps_splits[j].cmp(&bps_splits[i]))
            .then_with(|| i.cmp(&j))
    });
    for &idx in order.iter().take(remainder as usize) {
        allocations[idx] += 1;
    }

    for (idx, &alloc) in allocations.iter().enumerate() {
        if alloc == 0 {
            return Err(CoreError::InvalidInput(format!(
                "total_budget {total_budget} is too small to allocate > 0 for bps_splits[{idx}]"
            )));
        }
    }

    let actual: Money = allocations.iter().copied().sum();
    if actual != total_budget {
        return Err(CoreError::AllocationMismatch {
            expected: total_budget,
            actual,
        });
    }

    Ok(allocations)
}

/// Validates a milestone schedule and returns the checked total budget.
pub fn validate_milestones(
    milestones: &[MilestoneDraft],
    now: TimestampSecs,
) -> Result<Money, CoreError> {
    if milestones.is_empty() {
        return Err(CoreError::InvalidInput(
            "milestones must not be empty".to_string(),
        ));
    }

    let mut total: Money = 0;
    let mut prev_deadline: Option<TimestampSecs> = None;

    for (idx, m) in milestones.iter().enumerate() {
        if m.title.trim().is_empty() {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} title must not be empty"
            )));
        }
        if m.deliverable_spec.trim().is_empty() {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} deliverable_spec must not be empty"
            )));
        }
        if m.acceptance_criteria.trim().is_empty() {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} acceptance_criteria must not be empty"
            )));
        }
        if m.allocated_amount == 0 {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} allocated_amount must be > 0"
            )));
        }
        total = total.checked_add(m.allocated_amount).ok_or_else(|| {
            CoreError::InvalidInput("total milestone budget overflows u128".to_string())
        })?;

        if !(MIN_REVIEW_WINDOW_SECS..=MAX_REVIEW_WINDOW_SECS).contains(&m.review_window_secs) {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} review_window_secs ({}) must be in [{MIN_REVIEW_WINDOW_SECS}, {MAX_REVIEW_WINDOW_SECS}]",
                m.review_window_secs
            )));
        }

        if m.deadline_secs <= now {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} deadline_secs ({}) must be strictly greater than now ({now})",
                m.deadline_secs
            )));
        }

        if let Some(prev) = prev_deadline {
            if m.deadline_secs < prev {
                return Err(CoreError::InvalidInput(format!(
                    "milestone {idx} deadline_secs ({}) must be >= previous deadline ({prev})",
                    m.deadline_secs
                )));
            }
        }
        prev_deadline = Some(m.deadline_secs);

        if m.deadline_secs.checked_add(m.review_window_secs).is_none() {
            return Err(CoreError::InvalidInput(format!(
                "milestone {idx} deadline_secs + review_window_secs overflows u64"
            )));
        }
    }

    Ok(total)
}

/// Lifecycle state of a bilateral `NegotiationSession`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiationStatus {
    Proposed,
    Countered,
    Agreed,
    Locked,
    Rejected,
    Withdrawn,
    Expired,
}

impl NegotiationStatus {
    fn as_str(self) -> &'static str {
        match self {
            NegotiationStatus::Proposed => "Proposed",
            NegotiationStatus::Countered => "Countered",
            NegotiationStatus::Agreed => "Agreed",
            NegotiationStatus::Locked => "Locked",
            NegotiationStatus::Rejected => "Rejected",
            NegotiationStatus::Withdrawn => "Withdrawn",
            NegotiationStatus::Expired => "Expired",
        }
    }
}

/// Immutable audit entry capturing each offer or counter-offer revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferRevision {
    pub round: u32,
    pub proposer_id: PartyId,
    pub funding_mode: FundingMode,
    pub milestones: Vec<MilestoneDraft>,
    pub total_budget: Money,
    pub terms_hash: TermsHash,
    pub proposed_at: TimestampSecs,
    pub expires_at: TimestampSecs,
}

/// Bilateral cost and milestone negotiation state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationSession {
    session_id: String,
    client_id: PartyId,
    developer_id: PartyId,
    currency: String,
    status: NegotiationStatus,
    funding_mode: FundingMode,
    milestones: Vec<MilestoneDraft>,
    total_budget: Money,
    current_terms_hash: TermsHash,
    max_rounds: u32,
    round_count: u32,
    active_turn: PartyId,
    offer_ttl_secs: u64,
    expires_at: TimestampSecs,
    last_action_at: TimestampSecs,
    locked_at: Option<TimestampSecs>,
    history: Vec<OfferRevision>,
}

impl NegotiationSession {
    #[allow(clippy::too_many_arguments)]
    pub fn propose(
        session_id: impl Into<String>,
        client_id: impl Into<String>,
        developer_id: impl Into<String>,
        initiator_id: impl Into<String>,
        currency: impl Into<String>,
        funding_mode: FundingMode,
        milestones: Vec<MilestoneDraft>,
        max_rounds: u32,
        offer_ttl_secs: u64,
        now: TimestampSecs,
    ) -> Result<Self, CoreError> {
        let session_id = session_id.into();
        let client_id = client_id.into();
        let developer_id = developer_id.into();
        let initiator_id = initiator_id.into();
        let currency = currency.into();

        if session_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "session_id must not be empty".to_string(),
            ));
        }
        if client_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "client_id must not be empty".to_string(),
            ));
        }
        if developer_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "developer_id must not be empty".to_string(),
            ));
        }
        if initiator_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "initiator_id must not be empty".to_string(),
            ));
        }
        if currency.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "currency must not be empty".to_string(),
            ));
        }
        if client_id == developer_id {
            return Err(CoreError::InvalidInput(
                "client_id and developer_id must be distinct".to_string(),
            ));
        }
        if initiator_id != client_id && initiator_id != developer_id {
            return Err(CoreError::Unauthorized(format!(
                "initiator '{initiator_id}' is not a party to this negotiation"
            )));
        }
        if max_rounds == 0 {
            return Err(CoreError::InvalidInput(
                "max_rounds must be >= 1".to_string(),
            ));
        }
        if offer_ttl_secs == 0 {
            return Err(CoreError::InvalidInput(
                "offer_ttl_secs must be >= 1".to_string(),
            ));
        }

        let expires_at = now.checked_add(offer_ttl_secs).ok_or_else(|| {
            CoreError::InvalidInput("now + offer_ttl_secs overflows u64".to_string())
        })?;

        let total_budget = validate_milestones(&milestones, now)?;
        let current_terms_hash = compute_terms_hash(
            &session_id,
            &client_id,
            &developer_id,
            &currency,
            funding_mode,
            total_budget,
            &milestones,
        );

        let active_turn = if initiator_id == client_id {
            developer_id.clone()
        } else {
            client_id.clone()
        };

        let revision = OfferRevision {
            round: 1,
            proposer_id: initiator_id,
            funding_mode,
            milestones: milestones.clone(),
            total_budget,
            terms_hash: current_terms_hash,
            proposed_at: now,
            expires_at,
        };

        Ok(Self {
            session_id,
            client_id,
            developer_id,
            currency,
            status: NegotiationStatus::Proposed,
            funding_mode,
            milestones,
            total_budget,
            current_terms_hash,
            max_rounds,
            round_count: 1,
            active_turn,
            offer_ttl_secs,
            expires_at,
            last_action_at: now,
            locked_at: None,
            history: vec![revision],
        })
    }

    pub fn counter(
        &mut self,
        caller_id: &str,
        funding_mode: FundingMode,
        milestones: Vec<MilestoneDraft>,
        offer_ttl_secs: u64,
        now: TimestampSecs,
    ) -> Result<TermsHash, CoreError> {
        self.ensure_party_and_active_offer(caller_id, now)?;

        if caller_id != self.active_turn {
            return Err(CoreError::WrongTurn {
                expected: self.active_turn.clone(),
                actual: caller_id.to_string(),
            });
        }

        if self.round_count >= self.max_rounds {
            return Err(CoreError::RoundLimitReached {
                max_rounds: self.max_rounds,
            });
        }

        if offer_ttl_secs == 0 {
            return Err(CoreError::InvalidInput(
                "offer_ttl_secs must be >= 1".to_string(),
            ));
        }

        let expires_at = now.checked_add(offer_ttl_secs).ok_or_else(|| {
            CoreError::InvalidInput("now + offer_ttl_secs overflows u64".to_string())
        })?;

        let total_budget = validate_milestones(&milestones, now)?;
        let terms_hash = compute_terms_hash(
            &self.session_id,
            &self.client_id,
            &self.developer_id,
            &self.currency,
            funding_mode,
            total_budget,
            &milestones,
        );

        let next_round = self.round_count + 1;
        let next_turn = self.counterparty_of(caller_id);

        let revision = OfferRevision {
            round: next_round,
            proposer_id: caller_id.to_string(),
            funding_mode,
            milestones: milestones.clone(),
            total_budget,
            terms_hash,
            proposed_at: now,
            expires_at,
        };

        self.status = NegotiationStatus::Countered;
        self.funding_mode = funding_mode;
        self.milestones = milestones;
        self.total_budget = total_budget;
        self.current_terms_hash = terms_hash;
        self.round_count = next_round;
        self.active_turn = next_turn;
        self.offer_ttl_secs = offer_ttl_secs;
        self.expires_at = expires_at;
        self.last_action_at = now;
        self.history.push(revision);

        Ok(terms_hash)
    }

    pub fn accept(
        &mut self,
        caller_id: &str,
        expected_terms_hash: TermsHash,
        now: TimestampSecs,
    ) -> Result<TermsHash, CoreError> {
        self.ensure_party_and_active_offer(caller_id, now)?;

        if caller_id != self.active_turn {
            return Err(CoreError::WrongTurn {
                expected: self.active_turn.clone(),
                actual: caller_id.to_string(),
            });
        }

        if expected_terms_hash != self.current_terms_hash {
            return Err(CoreError::TermsHashMismatch);
        }

        for m in &self.milestones {
            if m.deadline_secs <= now {
                return Err(CoreError::DeadlinePassed {
                    deadline: m.deadline_secs,
                    now,
                });
            }
        }

        self.status = NegotiationStatus::Agreed;
        self.last_action_at = now;
        Ok(self.current_terms_hash)
    }

    pub fn reject(&mut self, caller_id: &str, now: TimestampSecs) -> Result<(), CoreError> {
        self.ensure_party_and_active_offer(caller_id, now)?;

        if caller_id != self.active_turn {
            return Err(CoreError::WrongTurn {
                expected: self.active_turn.clone(),
                actual: caller_id.to_string(),
            });
        }

        self.status = NegotiationStatus::Rejected;
        self.last_action_at = now;
        Ok(())
    }

    pub fn withdraw(&mut self, caller_id: &str, now: TimestampSecs) -> Result<(), CoreError> {
        self.ensure_party_and_active_offer(caller_id, now)?;

        let current_proposer = self.counterparty_of(&self.active_turn);
        if caller_id != current_proposer {
            return Err(CoreError::WrongTurn {
                expected: current_proposer,
                actual: caller_id.to_string(),
            });
        }

        self.status = NegotiationStatus::Withdrawn;
        self.last_action_at = now;
        Ok(())
    }

    /// Lazily transitions `Proposed` or `Countered` offers to `Expired` when `now >= expires_at`.
    /// `Agreed`, `Locked`, `Rejected`, `Withdrawn`, and `Expired` states are exempt.
    pub fn tick_expiry(&mut self, now: TimestampSecs) -> NegotiationStatus {
        if matches!(
            self.status,
            NegotiationStatus::Proposed | NegotiationStatus::Countered
        ) && now >= self.expires_at
        {
            self.status = NegotiationStatus::Expired;
        }
        self.status
    }

    /// Transitions an `Agreed` session to `Locked` once the `EscrowVault` is created.
    pub fn mark_locked(&mut self, now: TimestampSecs) -> Result<(), CoreError> {
        if self.status != NegotiationStatus::Agreed {
            return Err(CoreError::InvalidState {
                expected: "Agreed".to_string(),
                actual: self.status.as_str().to_string(),
            });
        }
        if now < self.last_action_at {
            return Err(CoreError::InvalidInput(format!(
                "timestamp {now} cannot precede last_action_at {}",
                self.last_action_at
            )));
        }
        self.status = NegotiationStatus::Locked;
        self.locked_at = Some(now);
        self.last_action_at = now;
        Ok(())
    }

    fn ensure_party_and_active_offer(
        &mut self,
        caller_id: &str,
        now: TimestampSecs,
    ) -> Result<(), CoreError> {
        if caller_id != self.client_id && caller_id != self.developer_id {
            return Err(CoreError::Unauthorized(format!(
                "caller '{caller_id}' is not a party to this negotiation"
            )));
        }

        match self.status {
            NegotiationStatus::Expired => return Err(CoreError::OfferExpired),
            NegotiationStatus::Proposed | NegotiationStatus::Countered => {}
            other => {
                return Err(CoreError::InvalidState {
                    expected: "Proposed or Countered".to_string(),
                    actual: other.as_str().to_string(),
                });
            }
        }

        if now < self.last_action_at {
            return Err(CoreError::InvalidInput(format!(
                "timestamp {now} cannot precede last_action_at {}",
                self.last_action_at
            )));
        }

        if now >= self.expires_at {
            self.status = NegotiationStatus::Expired;
            return Err(CoreError::OfferExpired);
        }

        Ok(())
    }

    fn counterparty_of(&self, party_id: &str) -> PartyId {
        if party_id == self.client_id {
            self.developer_id.clone()
        } else {
            self.client_id.clone()
        }
    }

    pub fn status(&self) -> NegotiationStatus {
        self.status
    }

    pub fn current_terms_hash(&self) -> TermsHash {
        self.current_terms_hash
    }

    pub fn round_count(&self) -> u32 {
        self.round_count
    }

    pub fn active_turn(&self) -> &str {
        &self.active_turn
    }

    pub fn total_budget(&self) -> Money {
        self.total_budget
    }

    pub fn milestones(&self) -> &[MilestoneDraft] {
        &self.milestones
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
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

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn currency(&self) -> &str {
        &self.currency
    }

    pub fn max_rounds(&self) -> u32 {
        self.max_rounds
    }

    pub fn offer_ttl_secs(&self) -> u64 {
        self.offer_ttl_secs
    }

    pub fn expires_at(&self) -> TimestampSecs {
        self.expires_at
    }

    pub fn last_action_at(&self) -> TimestampSecs {
        self.last_action_at
    }

    pub fn history(&self) -> &[OfferRevision] {
        &self.history
    }

    #[allow(dead_code)]
    pub(crate) fn locked_at(&self) -> Option<TimestampSecs> {
        self.locked_at
    }
}

/// Computes the canonical, length-prefixed SHA-256 commitment over all negotiated terms.
pub fn compute_terms_hash(
    session_id: &str,
    client_id: &str,
    developer_id: &str,
    currency: &str,
    funding_mode: FundingMode,
    total_budget: Money,
    milestones: &[MilestoneDraft],
) -> TermsHash {
    let mut h = Sha256Hasher::new();
    h.update(b"FAIRPAY_TERMS_V1");
    h.update_str(session_id);
    h.update_str(client_id);
    h.update_str(developer_id);
    h.update_str(currency);

    let mode_tag = match funding_mode {
        FundingMode::FullUpfront => 0u8,
        FundingMode::MilestoneGated => 1u8,
    };
    h.update(&[mode_tag]);
    h.update_u128(total_budget);
    h.update_u64(milestones.len() as u64);

    for m in milestones {
        h.update_str(&m.title);
        h.update_str(&m.deliverable_spec);
        h.update_str(&m.acceptance_criteria);
        h.update_u64(m.deadline_secs);
        h.update_u64(m.review_window_secs);
        h.update_u128(m.allocated_amount);

        let method_tag = match m.verification_method {
            VerificationMethod::ClientApprovalWithTimeout => 0u8,
            VerificationMethod::ArtifactHashMatch => 1u8,
            VerificationMethod::RepoCommitCheck => 2u8,
        };
        h.update(&[method_tag]);

        match m.expected_artifact_hash {
            None => h.update(&[0u8]),
            Some(bytes) => {
                h.update(&[1u8]);
                h.update(&bytes);
            }
        }
    }

    h.finalize()
}
