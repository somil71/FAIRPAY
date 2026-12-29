//! Zero-cost local CLI simulation demonstrating FairPay's end-to-end money flow,
//! bilateral cost negotiation, 12-project concurrent verification, anti-clawback
//! conflict safeguards, and $0 off-chain gas execution.

use std::sync::Arc;

use fairpay_core::{
    allocate_from_bps, ArtifactVerifier, BucketStatus, Clock, ConcurrentCoordinator, CoreError,
    DisputeConfig, EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft,
    NegotiationSession, Sha256ArtifactVerifier, VerificationMethod, VerificationRequest,
    DEFAULT_REVIEW_WINDOW_SECS,
};

fn hash_payload(payload: &[u8]) -> [u8; 32] {
    Sha256ArtifactVerifier
        .verify("hash-helper", 0, payload, None)
        .expect("non-empty payload hashes deterministically")
        .computed_hash
}

fn print_help() {
    println!("fairpay-demo - Zero-cost FairPay milestone escrow & concurrent verification demo");
    println!("Usage: fairpay-demo [--help|-h]");
    println!("Runs a deterministic in-memory simulation covering:");
    println!("  1. Bilateral cost negotiation & zero-dust BPS allocation");
    println!("  2. Escrow vault funding into isolated milestone buckets");
    println!("  3. Concurrent verification across 12 simultaneous projects");
    println!("  4. Improper withdrawal rejection & partial dispute resolution");
    println!("  5. $0 gas cost & conservation / receipt-chain audit");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first() {
        if first == "--help" || first == "-h" {
            print_help();
            return;
        }
        println!("Note: ignoring unrecognized option '{first}' and running deterministic demo.");
    }

    let clock = Arc::new(ManualClock::new(1_000));
    let adapter = Arc::new(InMemoryLedgerAdapter::new());

    println!("=== FairPay Milestone Escrow & Concurrent Verification Demo ===");
    println!("Execution mode: pure off-chain in-memory ledger ($0 gas, 0 on-chain transactions)");

    // ------------------------------------------------------------------------
    // 1. Bilateral Cost Negotiation & BPS Allocation
    // ------------------------------------------------------------------------
    let splits = allocate_from_bps(100_000, &[4_000, 6_000]).expect("valid BPS splits");
    let m0_draft = MilestoneDraft {
        title: "Architecture & API Spec".to_string(),
        deliverable_spec: "Signed protocol specification".to_string(),
        acceptance_criteria: "Reviewed by client".to_string(),
        deadline_secs: 50_000,
        review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
        allocated_amount: splits[0],
        verification_method: VerificationMethod::ClientApprovalWithTimeout,
        expected_artifact_hash: None,
    };
    let m1_draft = MilestoneDraft {
        title: "Production Engine Build".to_string(),
        deliverable_spec: "Deterministic build artifact".to_string(),
        acceptance_criteria: "SHA-256 matches agreed hash".to_string(),
        deadline_secs: 100_000,
        review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
        allocated_amount: splits[1],
        verification_method: VerificationMethod::ArtifactHashMatch,
        expected_artifact_hash: Some(hash_payload(b"fairpay-release-v1")),
    };

    let mut session = NegotiationSession::propose(
        "neg-demo-01",
        "alice-client",
        "bob-dev",
        "alice-client",
        "USD_CENTS",
        FundingMode::MilestoneGated,
        vec![m0_draft.clone(), m1_draft.clone()],
        4,
        3_600,
        clock.now(),
    )
    .expect("initial offer valid");

    let counter_splits = allocate_from_bps(105_000, &[4_000, 6_000]).expect("valid counter splits");
    let mut counter_m0 = m0_draft;
    let mut counter_m1 = m1_draft;
    counter_m0.allocated_amount = counter_splits[0];
    counter_m1.allocated_amount = counter_splits[1];

    clock.advance(60);
    let agreed_hash = session
        .counter(
            "bob-dev",
            FundingMode::FullUpfront,
            vec![counter_m0, counter_m1],
            3_600,
            clock.now(),
        )
        .expect("counter offer valid");

    clock.advance(60);
    session
        .accept("alice-client", agreed_hash, clock.now())
        .expect("client accepts counter offer");

    println!(
        "[1] Negotiation agreed: rounds={}, total_budget={}, buckets=[{}, {}]",
        session.round_count(),
        session.total_budget(),
        counter_splits[0],
        counter_splits[1]
    );

    // ------------------------------------------------------------------------
    // 2. Escrow Vault Funding, Start & Release
    // ------------------------------------------------------------------------
    clock.advance(30);
    let mut primary_vault = EscrowVault::create_from_agreed(
        "proj-primary",
        &mut session,
        105_000,
        clock.now(),
        adapter.as_ref(),
    )
    .expect("vault created and funded");

    primary_vault
        .start_milestone(0, "bob-dev", clock.now() + 10)
        .expect("start milestone 0");

    // ------------------------------------------------------------------------
    // 3. Anti-Clawback Improper Withdrawal Rejection & Partial Dispute Resolution
    // ------------------------------------------------------------------------
    let blocked =
        primary_vault.cancel_unstarted_project("alice-client", clock.now() + 20, adapter.as_ref());
    assert!(
        matches!(blocked, Err(CoreError::ImproperWithdrawalBlocked(_))),
        "improper withdrawal after work start must be blocked"
    );
    println!("[2] Escrow funded (105000 locked); improper unilateral withdrawal blocked cleanly");

    // Deliver M0 and approve release
    primary_vault
        .submit_deliverable(
            0,
            "bob-dev",
            hash_payload(b"m0-spec-final"),
            clock.now() + 30,
        )
        .expect("submit M0");
    let m0_payout = primary_vault
        .approve_and_release(0, "alice-client", clock.now() + 40, adapter.as_ref())
        .expect("release M0");
    assert_eq!(m0_payout, 42_000);

    // Start M1, submit deliverable, then raise partial dispute (40% disputed, 60% immediate release)
    primary_vault
        .start_milestone(1, "bob-dev", clock.now() + 50)
        .expect("start M1");
    primary_vault
        .submit_deliverable(
            1,
            "bob-dev",
            hash_payload(b"fairpay-release-v1"),
            clock.now() + 60,
        )
        .expect("submit M1");

    let cfg = DisputeConfig {
        bond_amount: 2_500,
        evidence_window_secs: 86_400,
        arbitration_window_secs: 259_200,
        signature_window_secs: 86_400,
        abandonment_grace_secs: 172_800,
    };
    let (undisputed, held) = primary_vault
        .raise_dispute(
            1,
            "alice-client",
            4_000,
            cfg.bond_amount,
            "neutral-arb",
            &cfg,
            clock.now() + 70,
            adapter.as_ref(),
        )
        .expect("raise partial dispute");
    primary_vault
        .submit_evidence(
            1,
            "alice-client",
            hash_payload(b"client-evidence"),
            clock.now() + 100,
        )
        .expect("submit client evidence");
    primary_vault
        .submit_ruling(1, "neutral-arb", 5_000, clock.now() + 200)
        .expect("arbitrator ruling");
    let _ = primary_vault
        .acknowledge_or_finalize_ruling(1, "alice-client", clock.now() + 210, adapter.as_ref())
        .expect("first party ack");
    let (dev_award, cli_refund) = primary_vault
        .acknowledge_or_finalize_ruling(1, "bob-dev", clock.now() + 220, adapter.as_ref())
        .expect("second party ack finalizes dispute");

    assert_eq!(
        primary_vault.bucket_status(1).unwrap(),
        BucketStatus::Settled
    );
    assert!(primary_vault.verify_conservation().is_ok());
    assert!(primary_vault.verify_receipt_chain());
    println!(
        "[3] Dispute conflict resolved: undisputed_released={undisputed}, held={held}, dev_award={dev_award}, client_refund={cli_refund}, bonds_held={}",
        primary_vault.total_bonds_held()
    );

    // ------------------------------------------------------------------------
    // 4. 12 Concurrent Projects Verified Without Blocking
    // ------------------------------------------------------------------------
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock.clone());
    let mut requests = Vec::with_capacity(12);

    for i in 1..=12usize {
        let pid = format!("concurrent-proj-{i:02}");
        let budget = 20_000 + (i as u128) * 1_000;
        let payload = format!("artifact-payload-{i:02}").into_bytes();
        let expected_hash = hash_payload(&payload);
        let ms = vec![MilestoneDraft {
            title: format!("Project {i:02} Delivery"),
            deliverable_spec: "Verified build".to_string(),
            acceptance_criteria: "SHA-256 verification".to_string(),
            deadline_secs: 200_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: budget,
            verification_method: VerificationMethod::ArtifactHashMatch,
            expected_artifact_hash: Some(expected_hash),
        }];
        let mut s = NegotiationSession::propose(
            format!("neg-c-{i:02}"),
            format!("client-{i:02}"),
            format!("dev-{i:02}"),
            format!("client-{i:02}"),
            "USD_CENTS",
            FundingMode::FullUpfront,
            ms,
            2,
            3_600,
            clock.now(),
        )
        .expect("concurrent session propose");
        let h = s.current_terms_hash();
        s.accept(&format!("dev-{i:02}"), h, clock.now() + 1)
            .expect("concurrent session accept");
        let mut vault = EscrowVault::create_from_agreed(
            &pid,
            &mut s,
            budget,
            clock.now() + 2,
            adapter.as_ref(),
        )
        .expect("concurrent vault created");
        vault
            .start_milestone(0, &format!("dev-{i:02}"), clock.now() + 3)
            .expect("concurrent start");
        coord.register_project(vault).expect("register project");

        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: format!("dev-{i:02}"),
            deliverable_bytes: payload,
            expected_hash: Some(expected_hash),
            auto_release_on_verify: true,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    let mut verified_count = 0usize;
    let mut concurrent_released = 0u128;
    for res in outcomes {
        let out = res.expect("concurrent verification outcome");
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
        verified_count += 1;
        concurrent_released += out.released_amount;
    }
    coord
        .verify_all_projects_integrity()
        .expect("all 12 concurrent project vaults conserve funds and keep valid hash chains");

    println!(
        "[4] Verified {verified_count} concurrent projects in parallel: total_released={concurrent_released}, integrity=OK"
    );

    // ------------------------------------------------------------------------
    // 5. Summary & $0 Cost Audit
    // ------------------------------------------------------------------------
    println!(
        "[5] Audit complete: ledger_records={}, gas_cost_paid=${} (0 on-chain gas), conservation=VERIFIED, receipt_chain=VERIFIED",
        adapter.total_records(),
        adapter.gas_cost_paid()
    );
}
