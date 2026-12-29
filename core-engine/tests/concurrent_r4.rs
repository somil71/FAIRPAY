use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fairpay_core::{
    allocate_from_bps, ArtifactVerifier, BucketStatus, ConcurrentCoordinator, CoreError,
    DisputeConfig, EscrowVault, FundingMode, InMemoryLedgerAdapter, ManualClock, MilestoneDraft,
    Money, NegotiationSession, SettlementAdapter, Sha256ArtifactVerifier, VerificationMethod,
    VerificationReport, VerificationRequest, DEFAULT_REVIEW_WINDOW_SECS,
};

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    Sha256ArtifactVerifier
        .verify("hash-util", 0, data, None)
        .unwrap()
        .computed_hash
}

fn make_draft(
    title: &str,
    amount: Money,
    method: VerificationMethod,
    expected_hash: Option<[u8; 32]>,
) -> MilestoneDraft {
    MilestoneDraft {
        title: title.to_string(),
        deliverable_spec: format!("{title} spec"),
        acceptance_criteria: format!("{title} criteria"),
        deadline_secs: 500_000,
        review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
        allocated_amount: amount,
        verification_method: method,
        expected_artifact_hash: expected_hash,
    }
}

fn create_started_vault(
    pid: &str,
    milestones: Vec<MilestoneDraft>,
    now: u64,
    adapter: &dyn SettlementAdapter,
) -> EscrowVault {
    let total: Money = milestones.iter().map(|m| m.allocated_amount).sum();
    let count = milestones.len();
    let mut sess = NegotiationSession::propose(
        format!("sess-{pid}"),
        "client",
        "dev",
        "client",
        "USD",
        FundingMode::FullUpfront,
        milestones,
        2,
        3_600,
        now,
    )
    .unwrap();
    let h = sess.current_terms_hash();
    sess.accept("dev", h, now).unwrap();
    let mut vault = EscrowVault::create_from_agreed(pid, &mut sess, total, now, adapter).unwrap();
    for i in 0..count {
        vault.start_milestone(i, "dev", now + 1).unwrap();
    }
    vault
}

// 1. NIST SHA-256 vectors and None expected_hash handling
#[test]
fn r4_sha256_verifier_nist_vectors_and_none_expected_hash() {
    let v = Sha256ArtifactVerifier;
    let empty_digest = sha256_bytes(b"");
    let abc_digest = sha256_bytes(b"abc");

    assert_eq!(
        empty_digest,
        [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55
        ]
    );
    assert_eq!(
        abc_digest,
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad
        ]
    );

    assert!(v.verify("p", 0, b"abc", Some(abc_digest)).unwrap().passed);
    assert!(!v.verify("p", 0, b"abd", Some(abc_digest)).unwrap().passed);
    assert!(v.verify("p", 0, b"non-empty", None).unwrap().passed);
    assert!(!v.verify("p", 0, b"", None).unwrap().passed);
}

// 2. Duplicate registration & unknown snapshot errors
#[test]
fn r4_register_project_duplicate_rejected_and_unknown_snapshot_errors() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(100));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let v1 = create_started_vault(
        "p-dup",
        vec![make_draft(
            "M0",
            50_000,
            VerificationMethod::ArtifactHashMatch,
            Some(sha256_bytes(b"ok")),
        )],
        100,
        adapter.as_ref(),
    );
    coord.register_project(v1).unwrap();

    let v2 = create_started_vault(
        "p-dup",
        vec![make_draft(
            "M0",
            99_000,
            VerificationMethod::ArtifactHashMatch,
            Some(sha256_bytes(b"ok")),
        )],
        100,
        adapter.as_ref(),
    );
    assert!(matches!(
        coord.register_project(v2),
        Err(CoreError::InvalidInput(_))
    ));
    assert_eq!(
        coord.get_project_snapshot("p-dup").unwrap(),
        (50_000, 50_000, 0, 0, 0)
    );
    assert_eq!(
        coord.get_project_snapshot("missing"),
        Err(CoreError::ProjectNotFound("missing".to_string()))
    );
}

// 3. 12+ projects mixed methods & auto_release
#[test]
fn r4_concurrent_12_projects_mixed_methods_and_auto_release() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let splits = allocate_from_bps(100_007, &[4_000, 6_000]).unwrap();
    let mut requests = Vec::new();

    for i in 0..12usize {
        let pid = format!("p12-{i:02}");
        let p0 = format!("m0-{i}").into_bytes();
        let p1 = format!("m1-{i}").into_bytes();
        let method = if i % 2 == 0 {
            VerificationMethod::ArtifactHashMatch
        } else {
            VerificationMethod::RepoCommitCheck
        };
        let v = create_started_vault(
            &pid,
            vec![
                make_draft("M0", splits[0], method, Some(sha256_bytes(&p0))),
                make_draft("M1", splits[1], method, Some(sha256_bytes(&p1))),
            ],
            1_000,
            adapter.as_ref(),
        );
        coord.register_project(v).unwrap();
        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: p0,
            expected_hash: None,
            auto_release_on_verify: i % 3 != 0,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 12);
    for (i, res) in outcomes.into_iter().enumerate() {
        let out = res.unwrap();
        assert!(out.passed);
        assert_eq!(out.project_id, format!("p12-{i:02}"));
        if i % 3 != 0 {
            assert_eq!(out.new_status, BucketStatus::Released);
            assert_eq!(out.released_amount, splits[0]);
            assert_eq!(
                coord.get_project_snapshot(&out.project_id).unwrap(),
                (100_007, splits[1], 0, splits[0], 0)
            );
        } else {
            assert_eq!(out.new_status, BucketStatus::InReview);
            assert_eq!(out.released_amount, 0);
            assert_eq!(
                coord.get_project_snapshot(&out.project_id).unwrap(),
                (100_007, 100_007, 0, 0, 0)
            );
        }
    }
    coord.verify_all_projects_integrity().unwrap();
    assert_eq!(adapter.gas_cost_paid(), 0);
}

// 4. Deterministic Condvar non-blocking proof across 12 projects
struct CondvarBarrierVerifier {
    slow_project: String,
    fast_target: usize,
    fast_done: Mutex<usize>,
    cvar: Condvar,
}

impl ArtifactVerifier for CondvarBarrierVerifier {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError> {
        let report = Sha256ArtifactVerifier.verify(
            project_id,
            milestone_index,
            deliverable_bytes,
            expected_hash,
        )?;
        if project_id == self.slow_project {
            let mut count = self.fast_done.lock().unwrap();
            while *count < self.fast_target {
                let (guard, timeout) = self
                    .cvar
                    .wait_timeout(count, Duration::from_secs(3))
                    .unwrap();
                count = guard;
                if timeout.timed_out() && *count < self.fast_target {
                    panic!(
                        "deadlock/blocking detected: only {}/{} fast projects finished while slow project waited",
                        *count, self.fast_target
                    );
                }
            }
        } else {
            let mut count = self.fast_done.lock().unwrap();
            *count += 1;
            if *count >= self.fast_target {
                self.cvar.notify_all();
            }
        }
        Ok(report)
    }
}

#[test]
fn r4_deterministic_condvar_non_blocking_proof_across_12_projects() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let mut requests = Vec::new();
    for i in 0..12usize {
        let pid = format!("cond-{i:02}");
        let payload = format!("cond-payload-{i}").into_bytes();
        let v = create_started_vault(
            &pid,
            vec![make_draft(
                "M0",
                25_000,
                VerificationMethod::ArtifactHashMatch,
                Some(sha256_bytes(&payload)),
            )],
            1_000,
            adapter.as_ref(),
        );
        coord.register_project(v).unwrap();
        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: payload,
            expected_hash: None,
            auto_release_on_verify: true,
        });
    }

    let verifier = Arc::new(CondvarBarrierVerifier {
        slow_project: "cond-00".to_string(),
        fast_target: 11,
        fast_done: Mutex::new(0),
        cvar: Condvar::new(),
    });

    let started = Instant::now();
    let outcomes = coord.verify_batch_concurrent(requests, verifier);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(outcomes.len(), 12);
    for res in outcomes {
        let out = res.unwrap();
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
    }
    coord.verify_all_projects_integrity().unwrap();
}

// 5. Same project multi-milestone and duplicate milestone serialization
#[test]
fn r4_same_project_multi_milestone_and_duplicate_serialization() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let p0 = b"m0-bytes".to_vec();
    let p1 = b"m1-bytes".to_vec();
    let p2 = b"m2-bytes".to_vec();

    let v = create_started_vault(
        "proj-same",
        vec![
            make_draft(
                "M0",
                10_000,
                VerificationMethod::ArtifactHashMatch,
                Some(sha256_bytes(&p0)),
            ),
            make_draft(
                "M1",
                20_000,
                VerificationMethod::ArtifactHashMatch,
                Some(sha256_bytes(&p1)),
            ),
            make_draft(
                "M2",
                30_000,
                VerificationMethod::ArtifactHashMatch,
                Some(sha256_bytes(&p2)),
            ),
        ],
        1_000,
        adapter.as_ref(),
    );
    coord.register_project(v).unwrap();

    let requests = vec![
        VerificationRequest {
            project_id: "proj-same".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: p0.clone(),
            expected_hash: None,
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "proj-same".to_string(),
            milestone_index: 1,
            caller_id: "dev".to_string(),
            deliverable_bytes: p1,
            expected_hash: None,
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "proj-same".to_string(),
            milestone_index: 2,
            caller_id: "dev".to_string(),
            deliverable_bytes: p2,
            expected_hash: None,
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "proj-same".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: p0,
            expected_hash: None,
            auto_release_on_verify: true,
        },
    ];

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 4);

    // M1 & M2 must succeed; of the two M0 requests, exactly one succeeds and one returns Err
    assert!(outcomes[1].as_ref().unwrap().passed);
    assert!(outcomes[2].as_ref().unwrap().passed);
    let m0_ok_count = [&outcomes[0], &outcomes[3]]
        .iter()
        .filter(|r| matches!(r, Ok(o) if o.passed))
        .count();
    let m0_err_count = [&outcomes[0], &outcomes[3]]
        .iter()
        .filter(|r| {
            matches!(
                r,
                Err(CoreError::AlreadySettled(0) | CoreError::InvalidState { .. })
            )
        })
        .count();
    assert_eq!(m0_ok_count, 1);
    assert_eq!(m0_err_count, 1);

    assert_eq!(
        coord.get_project_snapshot("proj-same").unwrap(),
        (60_000, 0, 0, 60_000, 0)
    );
    coord.verify_all_projects_integrity().unwrap();
}

// 6. Adversarial batch isolation and spoofed expected_hash protection
#[test]
fn r4_adversarial_batch_isolation_and_spoofed_hash_protection() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);
    let cfg = DisputeConfig {
        bond_amount: 1_000,
        evidence_window_secs: 86_400,
        arbitration_window_secs: 259_200,
        signature_window_secs: 86_400,
        abandonment_grace_secs: 172_800,
    };

    let real_bytes = b"authentic-artifact".to_vec();
    let real_hash = sha256_bytes(&real_bytes);
    let spoof_bytes = b"attacker-payload".to_vec();
    let spoof_hash = sha256_bytes(&spoof_bytes);

    // (a) corrupted bytes, (b) spoofed expected_hash, (c) DisputeHold, (d) ClientApprovalWithTimeout,
    // (e) OOB milestone, (f) wrong caller_id, (g) unknown project, plus 5 valid projects = 12 requests
    for pid in ["bad-bytes", "spoof", "oob", "wrong-caller"] {
        let v = create_started_vault(
            pid,
            vec![make_draft(
                "M0",
                30_000,
                VerificationMethod::ArtifactHashMatch,
                Some(real_hash),
            )],
            1_000,
            adapter.as_ref(),
        );
        coord.register_project(v).unwrap();
    }

    let mut v_disp = create_started_vault(
        "disputed",
        vec![make_draft(
            "M0",
            30_000,
            VerificationMethod::ArtifactHashMatch,
            Some(real_hash),
        )],
        1_000,
        adapter.as_ref(),
    );
    v_disp
        .submit_deliverable(0, "dev", real_hash, 1_050)
        .unwrap();
    v_disp
        .raise_dispute(
            0,
            "client",
            10_000,
            1_000,
            "arb1",
            &cfg,
            1_060,
            adapter.as_ref(),
        )
        .unwrap();
    coord.register_project(v_disp).unwrap();

    let v_manual = create_started_vault(
        "manual-only",
        vec![make_draft(
            "M0",
            30_000,
            VerificationMethod::ClientApprovalWithTimeout,
            None,
        )],
        1_000,
        adapter.as_ref(),
    );
    coord.register_project(v_manual).unwrap();

    for i in 0..5 {
        let v = create_started_vault(
            &format!("valid-{i}"),
            vec![make_draft(
                "M0",
                30_000,
                VerificationMethod::ArtifactHashMatch,
                Some(real_hash),
            )],
            1_000,
            adapter.as_ref(),
        );
        coord.register_project(v).unwrap();
    }

    let mut requests = vec![
        VerificationRequest {
            project_id: "bad-bytes".into(),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: b"tampered".to_vec(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "spoof".into(),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: spoof_bytes,
            expected_hash: Some(spoof_hash),
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "disputed".into(),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "manual-only".into(),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: None,
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "oob".into(),
            milestone_index: 99,
            caller_id: "dev".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "wrong-caller".into(),
            milestone_index: 0,
            caller_id: "client".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        },
        VerificationRequest {
            project_id: "unknown-proj".into(),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        },
    ];
    for i in 0..5 {
        requests.push(VerificationRequest {
            project_id: format!("valid-{i}"),
            milestone_index: 0,
            caller_id: "dev".into(),
            deliverable_bytes: real_bytes.clone(),
            expected_hash: Some(real_hash),
            auto_release_on_verify: true,
        });
    }

    let outcomes = coord.verify_batch_concurrent(requests, Arc::new(Sha256ArtifactVerifier));
    assert_eq!(outcomes.len(), 12);

    assert!(!outcomes[0].as_ref().unwrap().passed);
    assert!(matches!(outcomes[1], Err(CoreError::VerificationFailed(_))));
    assert!(matches!(outcomes[2], Err(CoreError::DisputeAlreadyOpen(0))));
    assert!(matches!(outcomes[3], Err(CoreError::Unauthorized(_))));
    assert!(matches!(outcomes[4], Err(CoreError::InvalidInput(_))));
    assert!(matches!(outcomes[5], Err(CoreError::Unauthorized(_))));
    assert!(matches!(outcomes[6], Err(CoreError::ProjectNotFound(_))));

    for pid in ["bad-bytes", "spoof", "manual-only", "oob", "wrong-caller"] {
        assert_eq!(
            coord.get_project_snapshot(pid).unwrap(),
            (30_000, 30_000, 0, 0, 0)
        );
    }
    assert_eq!(
        coord.get_project_snapshot("disputed").unwrap(),
        (30_000, 0, 30_000, 0, 0)
    );

    for i in 0..5 {
        let out = outcomes[7 + i].as_ref().unwrap();
        assert!(out.passed);
        assert_eq!(out.new_status, BucketStatus::Released);
        assert_eq!(
            coord.get_project_snapshot(&format!("valid-{i}")).unwrap(),
            (30_000, 0, 0, 30_000, 0)
        );
    }
    coord.verify_all_projects_integrity().unwrap();
}

// 7. Adapter payout failure atomic rollback and clock stamping
struct SelectiveFailAdapter {
    fail_project: String,
    fail_active: AtomicBool,
    payouts: AtomicUsize,
}

impl SettlementAdapter for SelectiveFailAdapter {
    fn record_deposit(
        &self,
        project_id: &str,
        _from: &str,
        amount: Money,
    ) -> Result<String, CoreError> {
        Ok(format!("dep:{project_id}:{amount}"))
    }

    fn record_payout(
        &self,
        project_id: &str,
        _to: &str,
        amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        if self.fail_active.load(Ordering::SeqCst) && project_id == self.fail_project {
            return Err(CoreError::InvalidState {
                expected: "payout ok".into(),
                actual: "simulated payout error".into(),
            });
        }
        self.payouts.fetch_add(1, Ordering::SeqCst);
        Ok(format!("pay:{project_id}:{amount}"))
    }

    fn record_refund(
        &self,
        project_id: &str,
        _to: &str,
        amount: Money,
        _reason: &str,
    ) -> Result<String, CoreError> {
        Ok(format!("ref:{project_id}:{amount}"))
    }
}

#[test]
fn r4_adapter_payout_failure_atomic_rollback_and_clock_stamping() {
    let adapter = Arc::new(SelectiveFailAdapter {
        fail_project: "p-fail".to_string(),
        fail_active: AtomicBool::new(true),
        payouts: AtomicUsize::new(0),
    });
    let clock = Arc::new(ManualClock::new(5_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock.clone());

    let bytes = b"release-artifact".to_vec();
    let hash = sha256_bytes(&bytes);

    let v_fail = create_started_vault(
        "p-fail",
        vec![make_draft(
            "M0",
            40_000,
            VerificationMethod::ArtifactHashMatch,
            Some(hash),
        )],
        1_000,
        adapter.as_ref(),
    );
    let v_ok = create_started_vault(
        "p-ok",
        vec![make_draft(
            "M0",
            40_000,
            VerificationMethod::ArtifactHashMatch,
            Some(hash),
        )],
        1_000,
        adapter.as_ref(),
    );
    coord.register_project(v_fail).unwrap();
    coord.register_project(v_ok).unwrap();

    clock.set(77_777);
    let outcomes = coord.verify_batch_concurrent(
        vec![
            VerificationRequest {
                project_id: "p-fail".into(),
                milestone_index: 0,
                caller_id: "dev".into(),
                deliverable_bytes: bytes.clone(),
                expected_hash: Some(hash),
                auto_release_on_verify: true,
            },
            VerificationRequest {
                project_id: "p-ok".into(),
                milestone_index: 0,
                caller_id: "dev".into(),
                deliverable_bytes: bytes,
                expected_hash: Some(hash),
                auto_release_on_verify: true,
            },
        ],
        Arc::new(Sha256ArtifactVerifier),
    );

    assert!(outcomes[0].is_err());
    assert_eq!(
        coord.get_project_snapshot("p-fail").unwrap(),
        (40_000, 40_000, 0, 0, 0)
    );
    let ok_out = outcomes[1].as_ref().unwrap();
    assert!(ok_out.passed);
    assert_eq!(ok_out.new_status, BucketStatus::Released);
    assert_eq!(
        coord.get_project_snapshot("p-ok").unwrap(),
        (40_000, 0, 0, 40_000, 0)
    );
    assert_eq!(adapter.payouts.load(Ordering::SeqCst), 1);
    coord.verify_all_projects_integrity().unwrap();
}

struct PanickingVerifier {
    panic_project: String,
}

impl ArtifactVerifier for PanickingVerifier {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError> {
        if project_id == self.panic_project {
            panic!("simulated panic in custom ArtifactVerifier for {project_id}");
        }
        Sha256ArtifactVerifier.verify(
            project_id,
            milestone_index,
            deliverable_bytes,
            expected_hash,
        )
    }
}

// 8. Regression: panicking ArtifactVerifier on len == 1 returns Err(VerificationFailed) cleanly
#[test]
fn r4_regression_panic_resilience_single_request_len_1() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(1_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let payload = b"single-panic-payload".to_vec();
    let v = create_started_vault(
        "pan1-00",
        vec![make_draft(
            "M0",
            25_000,
            VerificationMethod::ArtifactHashMatch,
            Some(sha256_bytes(&payload)),
        )],
        1_000,
        adapter.as_ref(),
    );
    coord.register_project(v).unwrap();

    let verifier = Arc::new(PanickingVerifier {
        panic_project: "pan1-00".to_string(),
    });
    let outcomes = coord.verify_batch_concurrent(
        vec![VerificationRequest {
            project_id: "pan1-00".to_string(),
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: payload,
            expected_hash: None,
            auto_release_on_verify: true,
        }],
        verifier,
    );

    assert_eq!(outcomes.len(), 1);
    assert!(matches!(
        outcomes[0],
        Err(CoreError::VerificationFailed(ref msg)) if msg.contains("panicked")
    ));
    assert_eq!(
        coord.get_project_snapshot("pan1-00").unwrap(),
        (25_000, 25_000, 0, 0, 0)
    );
    coord.verify_all_projects_integrity().unwrap();
}

// 9. Regression: panicking ArtifactVerifier on len == 135 (> 128 work-stealing) isolates panic and preserves 134 outcomes
#[test]
fn r4_regression_panic_resilience_over_128_work_stealing_135() {
    let adapter = Arc::new(InMemoryLedgerAdapter::new());
    let clock = Arc::new(ManualClock::new(2_000));
    let coord = ConcurrentCoordinator::new(adapter.clone(), clock);

    let total_projects = 135usize;
    let panic_idx = 3usize;
    let panic_pid = format!("pan135-{panic_idx:03}");
    let mut requests = Vec::with_capacity(total_projects);

    for i in 0..total_projects {
        let pid = format!("pan135-{i:03}");
        let payload = format!("payload-{i:03}").into_bytes();
        let v = create_started_vault(
            &pid,
            vec![make_draft(
                "M0",
                10_000,
                VerificationMethod::ArtifactHashMatch,
                Some(sha256_bytes(&payload)),
            )],
            2_000,
            adapter.as_ref(),
        );
        coord.register_project(v).unwrap();
        requests.push(VerificationRequest {
            project_id: pid,
            milestone_index: 0,
            caller_id: "dev".to_string(),
            deliverable_bytes: payload,
            expected_hash: None,
            auto_release_on_verify: true,
        });
    }

    let verifier = Arc::new(PanickingVerifier {
        panic_project: panic_pid.clone(),
    });
    let outcomes = coord.verify_batch_concurrent(requests, verifier);
    assert_eq!(outcomes.len(), total_projects);

    for (i, res) in outcomes.into_iter().enumerate() {
        let pid = format!("pan135-{i:03}");
        if i == panic_idx {
            assert!(matches!(
                res,
                Err(CoreError::VerificationFailed(ref msg)) if msg.contains("panicked")
            ));
            assert_eq!(
                coord.get_project_snapshot(&pid).unwrap(),
                (10_000, 10_000, 0, 0, 0)
            );
        } else {
            let out = res.unwrap();
            assert!(out.passed);
            assert_eq!(out.project_id, pid);
            assert_eq!(out.new_status, BucketStatus::Released);
            assert_eq!(out.released_amount, 10_000);
            assert_eq!(
                coord.get_project_snapshot(&pid).unwrap(),
                (10_000, 0, 0, 10_000, 0)
            );
        }
    }
    coord.verify_all_projects_integrity().unwrap();
}
