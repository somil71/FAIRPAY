use fairpay_core::{
    allocate_from_bps, BucketStatus, Clock, CoreError, EscrowVault, FundingMode,
    InMemoryLedgerAdapter, ManualClock, MilestoneDraft, Money, NegotiationSession,
    NegotiationStatus, ReceiptAction, SettlementAdapter, VerificationMethod,
    DEFAULT_REVIEW_WINDOW_SECS, MAX_REVIEW_WINDOW_SECS, MIN_REVIEW_WINDOW_SECS,
};
use std::sync::atomic::{AtomicBool, Ordering};

struct FailingAdapter {
    fail_deposit: AtomicBool,
    fail_payout: AtomicBool,
    fail_refund: AtomicBool,
}

impl FailingAdapter {
    fn new(fail_deposit: bool, fail_payout: bool, fail_refund: bool) -> Self {
        Self {
            fail_deposit: AtomicBool::new(fail_deposit),
            fail_payout: AtomicBool::new(fail_payout),
            fail_refund: AtomicBool::new(fail_refund),
        }
    }
}

impl SettlementAdapter for FailingAdapter {
    fn record_deposit(
        &self,
        _project_id: &str,
        _from: &str,
        _amount: Money,
    ) -> Result<String, CoreError> {
        if self.fail_deposit.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidInput("simulated deposit failure".into()));
        }
        Ok("ok:dep".into())
    }

    fn record_payout(
        &self,
        _project_id: &str,
        _to: &str,
        _amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_payout.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidInput("simulated payout failure".into()));
        }
        Ok("ok:pay".into())
    }

    fn record_refund(
        &self,
        _project_id: &str,
        _to: &str,
        _amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_refund.load(Ordering::SeqCst) {
            return Err(CoreError::InvalidInput("simulated refund failure".into()));
        }
        Ok("ok:ref".into())
    }
}

fn draft(title: &str, deadline_secs: u64, allocated_amount: Money) -> MilestoneDraft {
    MilestoneDraft {
        title: title.to_string(),
        deliverable_spec: format!("{title} spec"),
        acceptance_criteria: format!("{title} acceptance"),
        deadline_secs,
        review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
        allocated_amount,
        verification_method: VerificationMethod::ClientApprovalWithTimeout,
        expected_artifact_hash: None,
    }
}

fn agreed_session(funding_mode: FundingMode, amounts: &[Money], now: u64) -> NegotiationSession {
    let drafts: Vec<MilestoneDraft> = amounts
        .iter()
        .enumerate()
        .map(|(i, &amt)| {
            draft(
                &format!("Milestone {i}"),
                now + 10_000 * (i as u64 + 1),
                amt,
            )
        })
        .collect();
    let mut sess = NegotiationSession::propose(
        "sess-1",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USDC",
        funding_mode,
        drafts,
        3,
        3_600,
        now,
    )
    .unwrap();
    let h = sess.current_terms_hash();
    sess.accept("bob-dev", h, now).unwrap();
    sess
}

// ---------------------------------------------------------------------------
// R2: BPS Allocation Tests
// ---------------------------------------------------------------------------

#[test]
fn bps_even_and_zero_dust_odd_splits() {
    assert_eq!(allocate_from_bps(100, &[5000, 5000]).unwrap(), vec![50, 50]);

    let odd = allocate_from_bps(100, &[3333, 3333, 3334]).unwrap();
    assert_eq!(odd, vec![33, 33, 34]);
    assert_eq!(odd.iter().sum::<Money>(), 100);

    let odd_big = allocate_from_bps(1_000_003, &[3333, 3333, 3334]).unwrap();
    assert_eq!(odd_big.iter().sum::<Money>(), 1_000_003);

    // 100 milestones of 100 bps each on 199: Hamilton ties break by index -> 99x2 + 1x1
    let splits = vec![100u16; 100];
    let allocs = allocate_from_bps(199, &splits).unwrap();
    assert_eq!(allocs.len(), 100);
    assert_eq!(allocs[0], 2);
    assert_eq!(allocs[98], 2);
    assert_eq!(allocs[99], 1);
    assert_eq!(allocs.iter().sum::<Money>(), 199);

    assert_eq!(allocate_from_bps(777, &[10_000]).unwrap(), vec![777]);
}

#[test]
fn bps_overflow_free_u128_max_boundary() {
    let max_even = allocate_from_bps(u128::MAX, &[5000, 5000]).unwrap();
    assert_eq!(max_even[0] + max_even[1], u128::MAX);

    let max_odd = allocate_from_bps(u128::MAX, &[3333, 3333, 3334]).unwrap();
    assert!(max_odd[0] <= max_odd[2] && max_odd[1] <= max_odd[2]);
    let total = max_odd[0]
        .checked_add(max_odd[1])
        .unwrap()
        .checked_add(max_odd[2])
        .unwrap();
    assert_eq!(total, u128::MAX);

    let max_skewed = allocate_from_bps(u128::MAX, &[9_999, 1]).unwrap();
    assert_eq!(max_skewed[0].checked_add(max_skewed[1]).unwrap(), u128::MAX);
}

#[test]
fn bps_hamilton_monotonicity_small_budgets_and_oversized_slice_rejection() {
    // Proportional monotonicity: smaller bps never receives more than larger bps
    assert_eq!(
        allocate_from_bps(10, &[3333, 3333, 3334]).unwrap(),
        vec![3, 3, 4]
    );
    // Achievable [floor, floor+1] positive splits for skewed ratios
    assert_eq!(
        allocate_from_bps(9_999, &[9_999, 1]).unwrap(),
        vec![9_998, 1]
    );
    assert_eq!(allocate_from_bps(10, &[9_999, 1]).unwrap(), vec![9, 1]);
    assert_eq!(allocate_from_bps(2, &[9_999, 1]).unwrap(), vec![1, 1]);
    // Unachievable positive split when budget < slot count
    assert!(matches!(
        allocate_from_bps(1, &[9_999, 1]),
        Err(CoreError::InvalidInput(_))
    ));

    // Oversized slices (> 10_000 elements) rejected cleanly without u32 overflow or panic
    let over_10k = vec![1u16; 10_001];
    assert!(matches!(
        allocate_from_bps(100_000, &over_10k),
        Err(CoreError::InvalidInput(_))
    ));
    let huge_u16_max = vec![u16::MAX; 70_000];
    assert!(matches!(
        allocate_from_bps(100_000, &huge_u16_max),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn bps_invalid_inputs_and_totals_rejected() {
    assert!(matches!(
        allocate_from_bps(100, &[]),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        allocate_from_bps(0, &[10_000]),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        allocate_from_bps(100, &[10_000, 0]),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(
        allocate_from_bps(100, &[5000, 4000]),
        Err(CoreError::BpsTotalInvalid { actual: 9000 })
    );
    assert_eq!(
        allocate_from_bps(100, &[6000, 5000]),
        Err(CoreError::BpsTotalInvalid { actual: 11000 })
    );
    // Tiny budget where floor + remainder leaves a 0-unit bucket
    assert!(matches!(
        allocate_from_bps(1, &[5000, 5000]),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        allocate_from_bps(1, &[9999, 1]),
        Err(CoreError::InvalidInput(_))
    ));
}

// ---------------------------------------------------------------------------
// R2: Negotiation Validation & State Machine Tests
// ---------------------------------------------------------------------------

#[test]
fn negotiation_milestone_draft_validation_boundaries() {
    let now = 1_000;

    // Empty milestones
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Whitespace title / spec / criteria
    let mut bad_title = draft("   ", now + 100, 100);
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![bad_title.clone()],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
    bad_title.title = "OK".into();
    bad_title.deliverable_spec = "\t ".into();
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![bad_title.clone()],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
    bad_title.deliverable_spec = "OK".into();
    bad_title.acceptance_criteria = "".into();
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![bad_title],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Zero allocated amount
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", now + 100, 0)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Total u128 overflow
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", now + 100, u128::MAX), draft("M2", now + 200, 1)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Review window bounds: 86_399 err, 86_400 ok, 1_209_600 ok, 1_209_601 err
    let mut rw_low = draft("M1", now + 100, 100);
    rw_low.review_window_secs = MIN_REVIEW_WINDOW_SECS - 1;
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![rw_low],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    let mut rw_min = draft("M1", now + 100, 100);
    rw_min.review_window_secs = MIN_REVIEW_WINDOW_SECS;
    assert!(NegotiationSession::propose(
        "s",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        vec![rw_min],
        2,
        100,
        now
    )
    .is_ok());

    let mut rw_max = draft("M1", now + 100, 100);
    rw_max.review_window_secs = MAX_REVIEW_WINDOW_SECS;
    assert!(NegotiationSession::propose(
        "s",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        vec![rw_max],
        2,
        100,
        now
    )
    .is_ok());

    let mut rw_high = draft("M1", now + 100, 100);
    rw_high.review_window_secs = MAX_REVIEW_WINDOW_SECS + 1;
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![rw_high],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Deadline <= now
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", now, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Non-monotonic deadline rejected, equal parallel deadline allowed
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", now + 500, 100), draft("M2", now + 400, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(NegotiationSession::propose(
        "s",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", now + 500, 100), draft("M2", now + 500, 100)],
        2,
        100,
        now
    )
    .is_ok());

    // deadline + review_window overflow
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", u64::MAX - 10, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn negotiation_happy_path_propose_counter_accept_lock() {
    let clock = ManualClock::new(1_000);
    let m1 = vec![draft("Phase 1", 10_000, 500), draft("Phase 2", 20_000, 500)];
    let mut sess = NegotiationSession::propose(
        "sess-happy",
        "client-a",
        "dev-b",
        "client-a",
        "USD",
        FundingMode::FullUpfront,
        m1,
        4,
        3_600,
        clock.now(),
    )
    .unwrap();

    assert_eq!(sess.status(), NegotiationStatus::Proposed);
    assert_eq!(sess.round_count(), 1);
    assert_eq!(sess.history_len(), 1);
    assert_eq!(sess.active_turn(), "dev-b");
    assert_eq!(sess.total_budget(), 1_000);
    let h1 = sess.current_terms_hash();

    clock.advance(600);
    let m2 = vec![draft("Phase 1", 10_000, 700), draft("Phase 2", 20_000, 500)];
    let h2 = sess
        .counter("dev-b", FundingMode::MilestoneGated, m2, 3_600, clock.now())
        .unwrap();
    assert_ne!(h1, h2);
    assert_eq!(sess.status(), NegotiationStatus::Countered);
    assert_eq!(sess.round_count(), 2);
    assert_eq!(sess.active_turn(), "client-a");
    assert_eq!(sess.total_budget(), 1_200);

    clock.advance(300);
    let m3 = vec![draft("Phase 1", 10_000, 600), draft("Phase 2", 20_000, 500)];
    let h3 = sess
        .counter(
            "client-a",
            FundingMode::MilestoneGated,
            m3,
            3_600,
            clock.now(),
        )
        .unwrap();
    assert_ne!(h2, h3);
    assert_eq!(sess.round_count(), 3);
    assert_eq!(sess.history_len(), 3);
    assert_eq!(sess.active_turn(), "dev-b");

    clock.advance(100);
    let agreed_hash = sess.accept("dev-b", h3, clock.now()).unwrap();
    assert_eq!(agreed_hash, h3);
    assert_eq!(sess.status(), NegotiationStatus::Agreed);

    // Developer-initiated single-round immediate accept
    let mut dev_init = NegotiationSession::propose(
        "sess-dev",
        "client-a",
        "dev-b",
        "dev-b",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("Solo", 10_000, 500)],
        1,
        1_000,
        clock.now(),
    )
    .unwrap();
    assert_eq!(dev_init.active_turn(), "client-a");
    let dh = dev_init.current_terms_hash();
    dev_init.accept("client-a", dh, clock.now() + 1).unwrap();
    assert_eq!(dev_init.status(), NegotiationStatus::Agreed);
    assert_eq!(dev_init.round_count(), 1);
    dev_init.mark_locked(clock.now() + 2).unwrap();
    assert_eq!(dev_init.status(), NegotiationStatus::Locked);
}

#[test]
fn negotiation_wrong_turn_and_unauthorized_precedence() {
    let now = 1_000;
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "same",
            "same",
            "same",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        NegotiationSession::propose(
            "",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "outsider",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 100)],
            2,
            100,
            now
        ),
        Err(CoreError::Unauthorized(_))
    ));

    let mut sess = NegotiationSession::propose(
        "s",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 100)],
        3,
        100,
        now,
    )
    .unwrap();
    let h = sess.current_terms_hash();

    // Outsider fails with Unauthorized even AFTER expires_at, and must NOT mutate status to Expired
    assert!(matches!(
        sess.accept("mallory", h, now + 1_000),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        sess.reject("mallory", now + 1_000),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        sess.withdraw("mallory", now + 1_000),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        sess.counter(
            "mallory",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 200)],
            100,
            now + 1_000
        ),
        Err(CoreError::Unauthorized(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Proposed);

    // Proposer cannot self-accept, self-reject, or counter on offeree's turn
    assert_eq!(
        sess.accept("client", h, now + 10),
        Err(CoreError::WrongTurn {
            expected: "dev".into(),
            actual: "client".into()
        })
    );
    assert_eq!(
        sess.reject("client", now + 10),
        Err(CoreError::WrongTurn {
            expected: "dev".into(),
            actual: "client".into()
        })
    );
    assert_eq!(
        sess.counter(
            "client",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 200)],
            100,
            now + 10
        ),
        Err(CoreError::WrongTurn {
            expected: "dev".into(),
            actual: "client".into()
        })
    );

    // Offeree cannot withdraw (must reject instead)
    assert_eq!(
        sess.withdraw("dev", now + 10),
        Err(CoreError::WrongTurn {
            expected: "client".into(),
            actual: "dev".into()
        })
    );
}

#[test]
fn negotiation_round_limit_enforced() {
    let now = 1_000;
    let mut sess_1 = NegotiationSession::propose(
        "s1",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 100)],
        1,
        1_000,
        now,
    )
    .unwrap();
    assert_eq!(
        sess_1.counter(
            "dev",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 200)],
            1_000,
            now + 10
        ),
        Err(CoreError::RoundLimitReached { max_rounds: 1 })
    );

    let mut sess_3 = NegotiationSession::propose(
        "s3",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 100)],
        3,
        1_000,
        now,
    )
    .unwrap();
    sess_3
        .counter(
            "dev",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 200)],
            1_000,
            now + 10,
        )
        .unwrap();
    sess_3
        .counter(
            "client",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 150)],
            1_000,
            now + 20,
        )
        .unwrap();
    assert_eq!(
        sess_3.counter(
            "dev",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 175)],
            1_000,
            now + 30
        ),
        Err(CoreError::RoundLimitReached { max_rounds: 3 })
    );
}

#[test]
fn negotiation_ttl_expiry_boundary_and_agreed_exempt() {
    let now = 1_000;
    let mut sess = NegotiationSession::propose(
        "s-exp",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 10_000, 100)],
        3,
        500,
        now,
    )
    .unwrap();
    let expires = sess.expires_at();
    assert_eq!(expires, 1_500);

    // At expires_at - 1: still Proposed
    assert_eq!(sess.tick_expiry(expires - 1), NegotiationStatus::Proposed);
    // At expires_at: transitions to Expired
    assert_eq!(sess.tick_expiry(expires), NegotiationStatus::Expired);
    let h = sess.current_terms_hash();
    assert_eq!(sess.accept("dev", h, expires), Err(CoreError::OfferExpired));
    assert!(matches!(
        sess.mark_locked(expires),
        Err(CoreError::InvalidState { .. })
    ));

    // Agreed session is exempt from tick_expiry and can mark_locked after expires_at
    let mut agreed = agreed_session(FundingMode::FullUpfront, &[100], now);
    let past_exp = agreed.expires_at() + 99_999;
    assert_eq!(agreed.tick_expiry(past_exp), NegotiationStatus::Agreed);
    assert!(agreed.mark_locked(past_exp).is_ok());
    assert_eq!(agreed.status(), NegotiationStatus::Locked);
}

#[test]
fn negotiation_terminal_states_are_absorbing() {
    let now = 1_000;
    // Rejected
    let mut rejected = NegotiationSession::propose(
        "s-rej",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 100)],
        3,
        1_000,
        now,
    )
    .unwrap();
    let rh = rejected.current_terms_hash();
    rejected.reject("dev", now + 10).unwrap();
    assert_eq!(rejected.status(), NegotiationStatus::Rejected);
    assert!(matches!(
        rejected.accept("dev", rh, now + 20),
        Err(CoreError::InvalidState { .. })
    ));
    assert!(matches!(
        rejected.withdraw("client", now + 20),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        rejected.tick_expiry(now + 10_000),
        NegotiationStatus::Rejected
    );

    // Withdrawn
    let mut withdrawn = NegotiationSession::propose(
        "s-wd",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 100)],
        3,
        1_000,
        now,
    )
    .unwrap();
    withdrawn.withdraw("client", now + 10).unwrap();
    assert_eq!(withdrawn.status(), NegotiationStatus::Withdrawn);
    assert!(matches!(
        withdrawn.reject("dev", now + 20),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(
        withdrawn.tick_expiry(now + 10_000),
        NegotiationStatus::Withdrawn
    );
}

#[test]
fn negotiation_terms_hash_sensitivity_and_tamper_rejection() {
    let now = 1_000;
    let base_m = vec![draft("Alpha", 5_000, 500), draft("Beta", 10_000, 500)];

    let s_base = NegotiationSession::propose(
        "s-hash",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        base_m.clone(),
        2,
        1_000,
        now,
    )
    .unwrap();
    let s_same = NegotiationSession::propose(
        "s-hash",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        base_m.clone(),
        2,
        1_000,
        now,
    )
    .unwrap();
    assert_eq!(s_base.current_terms_hash(), s_same.current_terms_hash());

    // Mutate funding mode
    let s_mode = NegotiationSession::propose(
        "s-hash",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::MilestoneGated,
        base_m.clone(),
        2,
        1_000,
        now,
    )
    .unwrap();
    assert_ne!(s_base.current_terms_hash(), s_mode.current_terms_hash());

    // Mutate None vs Some([0u8; 32])
    let mut with_zero_hash = base_m.clone();
    with_zero_hash[0].expected_artifact_hash = Some([0u8; 32]);
    let s_zh = NegotiationSession::propose(
        "s-hash",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        with_zero_hash,
        2,
        1_000,
        now,
    )
    .unwrap();
    assert_ne!(s_base.current_terms_hash(), s_zh.current_terms_hash());

    // Concatenation boundary: ("ab", "c") vs ("a", "bc") in title/spec
    let mut m_ab_c = vec![draft("ab", 5_000, 500)];
    m_ab_c[0].deliverable_spec = "c".into();
    let mut m_a_bc = vec![draft("a", 5_000, 500)];
    m_a_bc[0].deliverable_spec = "bc".into();
    let s_ab_c = NegotiationSession::propose(
        "s",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        m_ab_c,
        2,
        1_000,
        now,
    )
    .unwrap();
    let s_a_bc = NegotiationSession::propose(
        "s",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        m_a_bc,
        2,
        1_000,
        now,
    )
    .unwrap();
    assert_ne!(s_ab_c.current_terms_hash(), s_a_bc.current_terms_hash());

    // Tampered hash on accept must return TermsHashMismatch without mutating status
    let mut sess = s_base;
    let mut bad_hash = sess.current_terms_hash();
    bad_hash[0] ^= 0xff;
    assert_eq!(
        sess.accept("dev", bad_hash, now + 5),
        Err(CoreError::TermsHashMismatch)
    );
    assert_eq!(sess.status(), NegotiationStatus::Proposed);
}

// ---------------------------------------------------------------------------
// R1/R2/R3: EscrowVault Lifecycle, Conservation & Anti-Clawback Tests
// ---------------------------------------------------------------------------

#[test]
fn escrow_create_requires_agreed_and_is_atomic_on_bad_deposit_or_adapter_failure() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;

    // Proposed session rejected
    let mut proposed = NegotiationSession::propose(
        "s-prop",
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 500)],
        2,
        1_000,
        now,
    )
    .unwrap();
    assert!(matches!(
        EscrowVault::create_from_agreed("p1", &mut proposed, 500, now + 10, &adapter),
        Err(CoreError::InvalidState { .. })
    ));
    assert_eq!(proposed.status(), NegotiationStatus::Proposed);

    // Bad deposit on Agreed session leaves session Agreed
    let mut agreed = agreed_session(FundingMode::FullUpfront, &[600, 400], now);
    assert_eq!(
        EscrowVault::create_from_agreed("p1", &mut agreed, 999, now + 20, &adapter),
        Err(CoreError::InsufficientFunding {
            required: 1_000,
            provided: 999
        })
    );
    assert_eq!(agreed.status(), NegotiationStatus::Agreed);

    assert_eq!(
        EscrowVault::create_from_agreed("p1", &mut agreed, 1_001, now + 20, &adapter),
        Err(CoreError::AllocationMismatch {
            expected: 1_000,
            actual: 1_001
        })
    );
    assert_eq!(agreed.status(), NegotiationStatus::Agreed);
    assert_eq!(adapter.total_records(), 0);

    // Simulated adapter failure leaves session Agreed
    let fail_adapter = FailingAdapter::new(true, false, false);
    assert!(
        EscrowVault::create_from_agreed("p1", &mut agreed, 1_000, now + 20, &fail_adapter).is_err()
    );
    assert_eq!(agreed.status(), NegotiationStatus::Agreed);
}

#[test]
fn escrow_full_upfront_lifecycle_and_conservation() {
    let adapter = InMemoryLedgerAdapter::new();
    let clock = ManualClock::new(1_000);
    let mut sess = agreed_session(FundingMode::FullUpfront, &[600, 400], clock.now());

    let mut vault =
        EscrowVault::create_from_agreed("proj-full", &mut sess, 1_000, clock.now(), &adapter)
            .unwrap();
    assert_eq!(sess.status(), NegotiationStatus::Locked);
    assert_eq!(vault.bucket_count(), 2);
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());

    // Milestone 0: start -> submit -> approve
    clock.advance(100);
    vault.start_milestone(0, "bob-dev", clock.now()).unwrap();
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);

    clock.advance(200);
    vault
        .submit_deliverable(0, "bob-dev", [0xAA; 32], clock.now())
        .unwrap();
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);

    clock.advance(50);
    let released0 = vault
        .approve_and_release(0, "alice-client", clock.now(), &adapter)
        .unwrap();
    assert_eq!(released0, 600);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert_eq!(vault.total_locked(), 400);
    assert_eq!(vault.total_released(), 600);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());

    // Milestone 1: start -> submit -> approve
    vault.start_milestone(1, "bob-dev", clock.now()).unwrap();
    vault
        .submit_deliverable(1, "bob-dev", [0xBB; 32], clock.now())
        .unwrap();
    let released1 = vault
        .approve_and_release(1, "alice-client", clock.now(), &adapter)
        .unwrap();
    assert_eq!(released1, 400);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_released(), 1_000);
    assert_eq!(adapter.project_totals("proj-full"), (1_000, 1_000, 0));
    assert_eq!(adapter.gas_cost_paid(), 0);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

#[test]
fn escrow_milestone_gated_zero_and_prefix_funding() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;

    // 1. Initial deposit = 0 -> all AwaitingFunding
    let mut s0 = agreed_session(FundingMode::MilestoneGated, &[300, 500, 200], now);
    let mut v0 = EscrowVault::create_from_agreed("pg-0", &mut s0, 0, now + 1, &adapter).unwrap();
    assert_eq!(v0.total_deposited(), 0);
    assert_eq!(v0.bucket_status(0).unwrap(), BucketStatus::AwaitingFunding);
    assert_eq!(v0.bucket_status(1).unwrap(), BucketStatus::AwaitingFunding);
    assert_eq!(v0.bucket_status(2).unwrap(), BucketStatus::AwaitingFunding);
    assert!(v0.verify_conservation().is_ok());

    v0.fund_milestone(0, 300, "alice-client", now + 2, &adapter)
        .unwrap();
    assert_eq!(
        v0.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(v0.total_deposited(), 300);

    // 2. Prefix P_2 = 300 + 500 = 800 -> [0, 1] funded, [2] awaiting
    let mut s2 = agreed_session(FundingMode::MilestoneGated, &[300, 500, 200], now);
    let v2 = EscrowVault::create_from_agreed("pg-2", &mut s2, 800, now + 1, &adapter).unwrap();
    assert_eq!(
        v2.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(
        v2.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(v2.bucket_status(2).unwrap(), BucketStatus::AwaitingFunding);
    assert_eq!(v2.total_locked(), 800);
    assert!(v2.verify_conservation().is_ok());

    // 3. Non-prefix partial deposit (e.g., 400 between 300 and 800) rejected atomically
    let mut s_bad = agreed_session(FundingMode::MilestoneGated, &[300, 500, 200], now);
    assert_eq!(
        EscrowVault::create_from_agreed("pg-bad", &mut s_bad, 400, now + 1, &adapter),
        Err(CoreError::AllocationMismatch {
            expected: 800,
            actual: 400
        })
    );
    assert_eq!(s_bad.status(), NegotiationStatus::Agreed);
}

#[test]
fn escrow_unfunded_start_and_submit_blocked() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;
    let mut sess = agreed_session(FundingMode::MilestoneGated, &[300, 700], now);
    let mut vault =
        EscrowVault::create_from_agreed("p-unfunded", &mut sess, 300, now + 1, &adapter).unwrap();

    // Milestone 1 is AwaitingFunding
    assert_eq!(
        vault.start_milestone(1, "bob-dev", now + 2),
        Err(CoreError::UnfundedMilestone(1))
    );
    assert_eq!(
        vault.submit_deliverable(1, "bob-dev", [1u8; 32], now + 3),
        Err(CoreError::UnfundedMilestone(1))
    );
}

#[test]
fn escrow_fund_milestone_exact_amount_and_auth() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;
    let mut sess = agreed_session(FundingMode::MilestoneGated, &[300, 700], now);
    let mut vault =
        EscrowVault::create_from_agreed("p-fund", &mut sess, 0, now + 1, &adapter).unwrap();

    assert!(matches!(
        vault.fund_milestone(0, 300, "bob-dev", now + 2, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    assert_eq!(
        vault.fund_milestone(0, 299, "alice-client", now + 2, &adapter),
        Err(CoreError::InsufficientFunding {
            required: 300,
            provided: 299
        })
    );
    assert_eq!(
        vault.fund_milestone(0, 301, "alice-client", now + 2, &adapter),
        Err(CoreError::AllocationMismatch {
            expected: 300,
            actual: 301
        })
    );
    vault
        .fund_milestone(0, 300, "alice-client", now + 2, &adapter)
        .unwrap();
    // Double fund fails
    assert!(matches!(
        vault.fund_milestone(0, 300, "alice-client", now + 3, &adapter),
        Err(CoreError::InvalidState { .. })
    ));
}

#[test]
fn escrow_artifact_hash_match_enforced_on_submit() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;
    let expected_hash = [0x42u8; 32];
    let wrong_hash = [0x99u8; 32];

    let mut m0 = draft("Hashed deliverable", now + 50_000, 500);
    m0.verification_method = VerificationMethod::ArtifactHashMatch;
    m0.expected_artifact_hash = Some(expected_hash);

    let mut sess = NegotiationSession::propose(
        "s-hash-match",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USD",
        FundingMode::FullUpfront,
        vec![m0],
        2,
        3_600,
        now,
    )
    .unwrap();
    let th = sess.current_terms_hash();
    sess.accept("bob-dev", th, now + 5).unwrap();

    let mut vault =
        EscrowVault::create_from_agreed("p-hash", &mut sess, 500, now + 10, &adapter).unwrap();
    vault.start_milestone(0, "bob-dev", now + 20).unwrap();

    // Wrong hash rejected without transitioning state
    assert!(matches!(
        vault.submit_deliverable(0, "bob-dev", wrong_hash, now + 30),
        Err(CoreError::VerificationFailed(_))
    ));
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);

    // Matching hash transitions to InReview
    vault
        .submit_deliverable(0, "bob-dev", expected_hash, now + 35)
        .unwrap();
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
}

#[test]
fn escrow_auto_release_before_and_at_deadline_and_double_release_blocked() {
    let adapter = InMemoryLedgerAdapter::new();
    let clock = ManualClock::new(1_000);
    let mut sess = agreed_session(FundingMode::FullUpfront, &[1_000], clock.now());
    let mut vault =
        EscrowVault::create_from_agreed("p-auto", &mut sess, 1_000, clock.now(), &adapter).unwrap();

    vault.start_milestone(0, "bob-dev", clock.now()).unwrap();
    let submit_ts = clock.now();
    vault
        .submit_deliverable(0, "bob-dev", [1u8; 32], submit_ts)
        .unwrap();

    let deadline = submit_ts + DEFAULT_REVIEW_WINDOW_SECS;
    assert_eq!(
        vault.auto_release_expired(0, deadline - 1, &adapter),
        Err(CoreError::DeadlineNotReached {
            deadline,
            now: deadline - 1
        })
    );
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);

    // Permissionless auto-release at exact deadline
    let released = vault.auto_release_expired(0, deadline, &adapter).unwrap();
    assert_eq!(released, 1_000);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
    assert!(vault.verify_conservation().is_ok());

    // Double release blocked by AlreadySettled(0)
    assert_eq!(
        vault.auto_release_expired(0, deadline + 10, &adapter),
        Err(CoreError::AlreadySettled(0))
    );
    assert_eq!(
        vault.approve_and_release(0, "alice-client", deadline + 10, &adapter),
        Err(CoreError::AlreadySettled(0))
    );
}

#[test]
fn escrow_cancel_unstarted_project_allowed_only_before_any_work_starts() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;
    let mut sess = agreed_session(FundingMode::MilestoneGated, &[400, 600], now);
    let mut vault =
        EscrowVault::create_from_agreed("p-cancel", &mut sess, 400, now + 1, &adapter).unwrap();

    // Non-client cannot cancel
    assert!(matches!(
        vault.cancel_unstarted_project("bob-dev", now + 2, &adapter),
        Err(CoreError::Unauthorized(_))
    ));

    // Mix of FundedPendingWork(400) + AwaitingFunding(600) can cancel cleanly
    let refunded = vault
        .cancel_unstarted_project("alice-client", now + 3, &adapter)
        .unwrap();
    assert_eq!(refunded, 400);
    assert_eq!(vault.total_locked(), 0);
    assert_eq!(vault.total_refunded(), 400);
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(vault.bucket_status(1).unwrap(), BucketStatus::Refunded);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
    assert_eq!(adapter.project_totals("p-cancel"), (400, 0, 400));

    // Second cancel fails without mutating anything
    assert!(matches!(
        vault.cancel_unstarted_project("alice-client", now + 4, &adapter),
        Err(CoreError::InvalidState { .. })
    ));

    // All-AwaitingFunding cancel refunds 0 without calling adapter.record_refund(0)
    let mut s_zero = agreed_session(FundingMode::MilestoneGated, &[400, 600], now);
    let mut v_zero =
        EscrowVault::create_from_agreed("p-cancel-0", &mut s_zero, 0, now + 1, &adapter).unwrap();
    let refunded_zero = v_zero
        .cancel_unstarted_project("alice-client", now + 2, &adapter)
        .unwrap();
    assert_eq!(refunded_zero, 0);
    assert_eq!(v_zero.bucket_status(0).unwrap(), BucketStatus::Refunded);
    assert_eq!(v_zero.bucket_status(1).unwrap(), BucketStatus::Refunded);
    assert_eq!(
        v_zero.receipts().last().unwrap().action,
        ReceiptAction::ProjectCancelledRefund
    );
}

#[test]
fn escrow_cancel_blocked_after_in_progress_in_review_or_released() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;

    // Case 1: Milestone 0 InProgress, Milestone 1 FundedPendingWork -> blocked
    let mut s1 = agreed_session(FundingMode::FullUpfront, &[500, 500], now);
    let mut v1 =
        EscrowVault::create_from_agreed("p-block-1", &mut s1, 1_000, now + 1, &adapter).unwrap();
    v1.start_milestone(0, "bob-dev", now + 2).unwrap();

    assert!(matches!(
        v1.cancel_unstarted_project("alice-client", now + 3, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));
    assert_eq!(v1.total_locked(), 1_000);
    assert_eq!(v1.total_refunded(), 0);
    assert_eq!(v1.bucket_status(0).unwrap(), BucketStatus::InProgress);
    assert_eq!(
        v1.bucket_status(1).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(adapter.project_totals("p-block-1"), (1_000, 0, 0));

    // Case 2: Milestone 0 InReview -> blocked
    v1.submit_deliverable(0, "bob-dev", [3u8; 32], now + 4)
        .unwrap();
    assert!(matches!(
        v1.cancel_unstarted_project("alice-client", now + 5, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));

    // Case 3: Milestone 0 Released, Milestone 1 FundedPendingWork -> blocked
    v1.approve_and_release(0, "alice-client", now + 6, &adapter)
        .unwrap();
    assert!(matches!(
        v1.cancel_unstarted_project("alice-client", now + 7, &adapter),
        Err(CoreError::ImproperWithdrawalBlocked(_))
    ));
    assert_eq!(v1.total_released(), 500);
    assert_eq!(v1.total_locked(), 500);
    assert_eq!(v1.total_refunded(), 0);
    assert!(v1.verify_conservation().is_ok());
    assert!(v1.verify_receipt_chain());
}

#[test]
fn escrow_adapter_failures_do_not_mutate_vault_state() {
    let ok_adapter = InMemoryLedgerAdapter::new();
    let fail_adapter = FailingAdapter::new(true, true, true);
    let now = 1_000;

    let mut sess = agreed_session(FundingMode::MilestoneGated, &[400, 600], now);
    let mut vault =
        EscrowVault::create_from_agreed("p-fail", &mut sess, 400, now + 1, &ok_adapter).unwrap();

    // Failing deposit during fund_milestone leaves bucket AwaitingFunding
    assert!(vault
        .fund_milestone(1, 600, "alice-client", now + 2, &fail_adapter)
        .is_err());
    assert_eq!(
        vault.bucket_status(1).unwrap(),
        BucketStatus::AwaitingFunding
    );
    assert_eq!(vault.total_deposited(), 400);

    // Failing refund during cancel_unstarted_project leaves bucket FundedPendingWork
    assert!(vault
        .cancel_unstarted_project("alice-client", now + 3, &fail_adapter)
        .is_err());
    assert_eq!(
        vault.bucket_status(0).unwrap(),
        BucketStatus::FundedPendingWork
    );
    assert_eq!(vault.total_refunded(), 0);

    // Failing payout during approve_and_release leaves bucket InReview
    vault.start_milestone(0, "bob-dev", now + 4).unwrap();
    vault
        .submit_deliverable(0, "bob-dev", [9u8; 32], now + 5)
        .unwrap();
    assert!(vault
        .approve_and_release(0, "alice-client", now + 6, &fail_adapter)
        .is_err());
    assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
    assert_eq!(vault.total_released(), 0);
    assert_eq!(vault.total_locked(), 400);
    assert!(vault.verify_conservation().is_ok());
    assert!(vault.verify_receipt_chain());
}

// ---------------------------------------------------------------------------
// Regression & Boundary Hardening Tests (M1 Remediation)
// ---------------------------------------------------------------------------

#[test]
fn stale_milestone_deadline_rejected_on_accept_and_create_vault() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;

    // 1. Stale deadline on NegotiationSession::accept (while offer TTL is still active)
    let mut sess_stale_accept = NegotiationSession::propose(
        "s-stale-accept",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USDC",
        FundingMode::FullUpfront,
        vec![draft("M1", 1_500, 400), draft("M2", 5_000, 600)],
        3,
        5_000,
        now,
    )
    .unwrap();
    let h = sess_stale_accept.current_terms_hash();

    // At exact deadline (now == 1_500): rejected with DeadlinePassed, status unchanged
    assert_eq!(
        sess_stale_accept.accept("bob-dev", h, 1_500),
        Err(CoreError::DeadlinePassed {
            deadline: 1_500,
            now: 1_500,
        })
    );
    assert_eq!(sess_stale_accept.status(), NegotiationStatus::Proposed);

    // Past deadline (now == 2_000 < expires_at == 6_000): rejected with DeadlinePassed, status unchanged
    assert_eq!(
        sess_stale_accept.accept("bob-dev", h, 2_000),
        Err(CoreError::DeadlinePassed {
            deadline: 1_500,
            now: 2_000,
        })
    );
    assert_eq!(sess_stale_accept.status(), NegotiationStatus::Proposed);

    // 2. Agreed before deadline, but create_from_agreed called at/after deadline
    let mut sess_stale_vault = NegotiationSession::propose(
        "s-stale-vault",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USDC",
        FundingMode::FullUpfront,
        vec![draft("M1", 1_500, 400), draft("M2", 5_000, 600)],
        3,
        5_000,
        now,
    )
    .unwrap();
    let hv = sess_stale_vault.current_terms_hash();
    sess_stale_vault.accept("bob-dev", hv, 1_200).unwrap();
    assert_eq!(sess_stale_vault.status(), NegotiationStatus::Agreed);

    assert_eq!(
        EscrowVault::create_from_agreed(
            "p-stale-eq",
            &mut sess_stale_vault,
            1_000,
            1_500,
            &adapter
        ),
        Err(CoreError::DeadlinePassed {
            deadline: 1_500,
            now: 1_500,
        })
    );
    assert_eq!(
        EscrowVault::create_from_agreed(
            "p-stale-past",
            &mut sess_stale_vault,
            1_000,
            2_000,
            &adapter
        ),
        Err(CoreError::DeadlinePassed {
            deadline: 1_500,
            now: 2_000,
        })
    );
    assert_eq!(sess_stale_vault.status(), NegotiationStatus::Agreed);
    assert_eq!(adapter.total_records(), 0);
}

#[test]
fn negotiation_backwards_timestamp_rejected_without_mutation() {
    let adapter = InMemoryLedgerAdapter::new();
    let mut sess = NegotiationSession::propose(
        "s-mono",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USDC",
        FundingMode::FullUpfront,
        vec![draft("M1", 5_000, 500)],
        4,
        2_000,
        1_000,
    )
    .unwrap();
    assert_eq!(sess.last_action_at(), 1_000);
    let h1 = sess.current_terms_hash();

    // Backwards counter rejected without mutation
    assert!(matches!(
        sess.counter(
            "bob-dev",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 600)],
            2_000,
            999,
        ),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Proposed);
    assert_eq!(sess.round_count(), 1);
    assert_eq!(sess.history_len(), 1);
    assert_eq!(sess.active_turn(), "bob-dev");
    assert_eq!(sess.last_action_at(), 1_000);

    // Backwards accept, reject, withdraw rejected without mutation
    assert!(matches!(
        sess.accept("bob-dev", h1, 500),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        sess.reject("bob-dev", 500),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        sess.withdraw("alice-client", 500),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Proposed);

    // Forward counter advances last_action_at
    let h2 = sess
        .counter(
            "bob-dev",
            FundingMode::FullUpfront,
            vec![draft("M1", 5_000, 600)],
            2_000,
            1_200,
        )
        .unwrap();
    assert_eq!(sess.last_action_at(), 1_200);

    // Backwards accept relative to latest counter (1_100 < 1_200) rejected
    assert!(matches!(
        sess.accept("alice-client", h2, 1_100),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Countered);

    // Same-timestamp accept (1_200 == last_action_at) succeeds
    sess.accept("alice-client", h2, 1_200).unwrap();
    assert_eq!(sess.status(), NegotiationStatus::Agreed);

    // Backwards create_from_agreed / mark_locked rejected atomically before adapter deposit
    assert!(matches!(
        EscrowVault::create_from_agreed("p-back", &mut sess, 600, 1_199, &adapter),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Agreed);
    assert_eq!(adapter.total_records(), 0);

    assert!(matches!(
        sess.mark_locked(1_199),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(sess.status(), NegotiationStatus::Agreed);
}

#[test]
fn negotiation_propose_counter_negative_input_boundaries() {
    let now = 1_000;
    let valid_m = vec![draft("M1", 5_000, 100)];

    // max_rounds == 0
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            valid_m.clone(),
            0,
            100,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // offer_ttl_secs == 0
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            valid_m.clone(),
            2,
            0,
            now
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // now + offer_ttl_secs overflow
    assert!(matches!(
        NegotiationSession::propose(
            "s",
            "c",
            "d",
            "c",
            "USD",
            FundingMode::FullUpfront,
            vec![draft("M1", u64::MAX, 100)],
            2,
            10,
            u64::MAX - 5
        ),
        Err(CoreError::InvalidInput(_))
    ));

    // Empty / whitespace party & currency IDs
    for (c, d, init, cur) in [
        (" ", "d", " ", "USD"),
        ("c", "", "c", "USD"),
        ("c", "d", " ", "USD"),
        ("c", "d", "c", "   "),
    ] {
        assert!(matches!(
            NegotiationSession::propose(
                "s",
                c,
                d,
                init,
                cur,
                FundingMode::FullUpfront,
                valid_m.clone(),
                2,
                100,
                now
            ),
            Err(CoreError::InvalidInput(_))
        ));
    }

    // Counter with offer_ttl_secs == 0 and overflow
    let mut sess = NegotiationSession::propose(
        "s-cnt",
        "c",
        "d",
        "c",
        "USD",
        FundingMode::FullUpfront,
        valid_m.clone(),
        3,
        u64::MAX - now - 5,
        now,
    )
    .unwrap();
    assert!(matches!(
        sess.counter("d", FundingMode::FullUpfront, valid_m.clone(), 0, now + 1),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        sess.counter(
            "d",
            FundingMode::FullUpfront,
            vec![draft("M1", u64::MAX, 100)],
            100,
            u64::MAX - 10
        ),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn escrow_out_of_bounds_index_and_unauthorized_guards() {
    let adapter = InMemoryLedgerAdapter::new();
    let now = 1_000;
    let mut sess = agreed_session(FundingMode::MilestoneGated, &[400, 600], now);
    let mut vault =
        EscrowVault::create_from_agreed("p-neg", &mut sess, 400, now + 1, &adapter).unwrap();

    // Out-of-bounds milestone indices across all vault methods
    assert!(matches!(
        vault.bucket_status(2),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.fund_milestone(2, 600, "alice-client", now + 2, &adapter),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.start_milestone(2, "bob-dev", now + 2),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.submit_deliverable(2, "bob-dev", [1u8; 32], now + 2),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.approve_and_release(2, "alice-client", now + 2, &adapter),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        vault.auto_release_expired(2, now + 2, &adapter),
        Err(CoreError::InvalidInput(_))
    ));

    // Unauthorized caller guards on start_milestone, submit_deliverable, approve_and_release
    assert!(matches!(
        vault.start_milestone(0, "alice-client", now + 3),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.start_milestone(0, "mallory", now + 3),
        Err(CoreError::Unauthorized(_))
    ));
    vault.start_milestone(0, "bob-dev", now + 3).unwrap();

    assert!(matches!(
        vault.submit_deliverable(0, "alice-client", [2u8; 32], now + 4),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.submit_deliverable(0, "mallory", [2u8; 32], now + 4),
        Err(CoreError::Unauthorized(_))
    ));
    vault
        .submit_deliverable(0, "bob-dev", [2u8; 32], now + 4)
        .unwrap();

    assert!(matches!(
        vault.approve_and_release(0, "bob-dev", now + 5, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(matches!(
        vault.approve_and_release(0, "mallory", now + 5, &adapter),
        Err(CoreError::Unauthorized(_))
    ));
}
