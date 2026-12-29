//! Non-blocking concurrent milestone verification engine across 10+ active projects.
//!
//! Each project's `EscrowVault` is stored behind its own `Arc<Mutex<EscrowVault>>` inside a
//! `RwLock<BTreeMap<...>>` registry. Registry and vault locks are NEVER held across
//! `ArtifactVerifier::verify(...)`, ensuring slow or failing projects cannot block other projects.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use crate::escrow::{BucketStatus, EscrowVault};
use crate::sha256::sha256;
use crate::{Clock, CoreError, Money, PartyId, ProjectId, SettlementAdapter, VerificationMethod};

const MAX_SCOPED_WORKERS: usize = 128;

/// Verification result produced by an `ArtifactVerifier` implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationReport {
    pub passed: bool,
    pub computed_hash: [u8; 32],
    pub summary: String,
}

/// Strategy trait for verifying milestone deliverable payloads.
pub trait ArtifactVerifier: Send + Sync {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError>;
}

/// Zero-dependency pure-Rust SHA-256 artifact verifier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sha256ArtifactVerifier;

impl ArtifactVerifier for Sha256ArtifactVerifier {
    fn verify(
        &self,
        project_id: &str,
        milestone_index: usize,
        deliverable_bytes: &[u8],
        expected_hash: Option<[u8; 32]>,
    ) -> Result<VerificationReport, CoreError> {
        let computed_hash = sha256(deliverable_bytes);
        match expected_hash {
            Some(expected) => {
                let passed = computed_hash == expected;
                let summary = if passed {
                    format!("project '{project_id}' milestone {milestone_index}: sha256 matched")
                } else {
                    format!("project '{project_id}' milestone {milestone_index}: sha256 mismatch")
                };
                Ok(VerificationReport {
                    passed,
                    computed_hash,
                    summary,
                })
            }
            None => {
                if deliverable_bytes.is_empty() {
                    Ok(VerificationReport {
                        passed: false,
                        computed_hash,
                        summary: format!(
                            "project '{project_id}' milestone {milestone_index}: empty deliverable with no expected hash"
                        ),
                    })
                } else {
                    Ok(VerificationReport {
                        passed: true,
                        computed_hash,
                        summary: format!(
                            "project '{project_id}' milestone {milestone_index}: non-empty deliverable hashed ({} bytes)",
                            deliverable_bytes.len()
                        ),
                    })
                }
            }
        }
    }
}

/// Input request to verify (and optionally auto-release) a milestone deliverable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRequest {
    pub project_id: ProjectId,
    pub milestone_index: usize,
    pub caller_id: PartyId,
    pub deliverable_bytes: Vec<u8>,
    pub expected_hash: Option<[u8; 32]>,
    pub auto_release_on_verify: bool,
}

/// Result produced for each `VerificationRequest` in a concurrent verification batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationOutcome {
    pub project_id: ProjectId,
    pub milestone_index: usize,
    pub passed: bool,
    pub new_status: BucketStatus,
    pub released_amount: Money,
    pub elapsed_micros: u128,
    pub detail: String,
}

/// Per-project isolated concurrent milestone verification coordinator.
pub struct ConcurrentCoordinator {
    adapter: Arc<dyn SettlementAdapter>,
    clock: Arc<dyn Clock>,
    projects: RwLock<BTreeMap<ProjectId, Arc<Mutex<EscrowVault>>>>,
}

impl ConcurrentCoordinator {
    pub fn new(adapter: Arc<dyn SettlementAdapter>, clock: Arc<dyn Clock>) -> Self {
        Self {
            adapter,
            clock,
            projects: RwLock::new(BTreeMap::new()),
        }
    }

    /// Registers an isolated `EscrowVault` under its `project_id`.
    pub fn register_project(&self, vault: EscrowVault) -> Result<(), CoreError> {
        if vault.project_id().trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "project_id must not be empty".to_string(),
            ));
        }
        vault.verify_conservation()?;

        let mut map = self
            .projects
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map.contains_key(vault.project_id()) {
            return Err(CoreError::InvalidInput(format!(
                "project '{}' is already registered",
                vault.project_id()
            )));
        }
        map.insert(vault.project_id().to_string(), Arc::new(Mutex::new(vault)));
        Ok(())
    }

    /// Returns `(deposited, locked, hold, released, refunded)` for a registered project.
    pub fn get_project_snapshot(
        &self,
        project_id: &str,
    ) -> Result<(Money, Money, Money, Money, Money), CoreError> {
        let vault_arc = {
            let map = self
                .projects
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(project_id).cloned()
        }
        .ok_or_else(|| CoreError::ProjectNotFound(project_id.to_string()))?;

        let vault = vault_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok((
            vault.total_deposited(),
            vault.total_locked(),
            vault.total_dispute_hold(),
            vault.total_released(),
            vault.total_refunded(),
        ))
    }

    pub fn project_count(&self) -> usize {
        let map = self
            .projects
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.len()
    }

    /// Verifies conservation and receipt-chain integrity across all registered projects.
    pub fn verify_all_projects_integrity(&self) -> Result<(), CoreError> {
        let handles: Vec<(ProjectId, Arc<Mutex<EscrowVault>>)> = {
            let map = self
                .projects
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.iter()
                .map(|(pid, arc)| (pid.clone(), Arc::clone(arc)))
                .collect()
        };

        for (pid, vault_arc) in handles {
            let vault = vault_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            vault.verify_conservation()?;
            if !vault.verify_receipt_chain() {
                return Err(CoreError::ConservationViolation(format!(
                    "receipt chain verification failed for project '{pid}'"
                )));
            }
        }
        Ok(())
    }

    /// Concurrently verifies a batch of milestone deliverables across independent projects without
    /// cross-project blocking, preserving exact input index ordering in the returned vector.
    pub fn verify_batch_concurrent(
        &self,
        requests: Vec<VerificationRequest>,
        verifier: Arc<dyn ArtifactVerifier>,
    ) -> Vec<Result<VerificationOutcome, CoreError>> {
        if requests.is_empty() {
            return Vec::new();
        }
        if requests.len() == 1 {
            let req = requests.into_iter().next().expect("non-empty batch");
            return vec![self.process_request_catch_panic(req, verifier.as_ref())];
        }

        if requests.len() <= MAX_SCOPED_WORKERS {
            return std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(requests.len());
                for req in requests {
                    let verifier_ref = verifier.as_ref();
                    handles.push(
                        scope.spawn(move || self.process_request_catch_panic(req, verifier_ref)),
                    );
                }
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            Err(CoreError::VerificationFailed(
                                "verification worker panicked".to_string(),
                            ))
                        })
                    })
                    .collect()
            });
        }

        let len = requests.len();
        let req_slots: Vec<Mutex<Option<VerificationRequest>>> =
            requests.into_iter().map(|r| Mutex::new(Some(r))).collect();
        let out_slots: Vec<Mutex<Option<Result<VerificationOutcome, CoreError>>>> =
            (0..len).map(|_| Mutex::new(None)).collect();
        let next_idx = AtomicUsize::new(0);

        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(MAX_SCOPED_WORKERS);
            for _ in 0..MAX_SCOPED_WORKERS {
                let verifier_ref = verifier.as_ref();
                let req_slots_ref = &req_slots;
                let out_slots_ref = &out_slots;
                let next_idx_ref = &next_idx;
                handles.push(scope.spawn(move || loop {
                    let idx = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= len {
                        break;
                    }
                    let req = req_slots_ref[idx]
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .take();
                    if let Some(req) = req {
                        let outcome = self.process_request_catch_panic(req, verifier_ref);
                        *out_slots_ref[idx].lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(outcome);
                    }
                }));
            }
            for h in handles {
                let _ = h.join();
            }
        });

        out_slots
            .into_iter()
            .map(|slot| {
                slot.into_inner()
                    .unwrap_or_else(|p| p.into_inner())
                    .unwrap_or_else(|| {
                        Err(CoreError::VerificationFailed(
                            "verification slot missing".to_string(),
                        ))
                    })
            })
            .collect()
    }

    fn process_request_catch_panic(
        &self,
        req: VerificationRequest,
        verifier: &dyn ArtifactVerifier,
    ) -> Result<VerificationOutcome, CoreError> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.process_request(req, verifier)
        }))
        .unwrap_or_else(|_| {
            Err(CoreError::VerificationFailed(
                "verification worker panicked".to_string(),
            ))
        })
    }

    fn process_request(
        &self,
        req: VerificationRequest,
        verifier: &dyn ArtifactVerifier,
    ) -> Result<VerificationOutcome, CoreError> {
        let started = Instant::now();

        // Phase 1: Lookup project vault and release registry lock immediately.
        let vault_arc = {
            let map = self
                .projects
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(&req.project_id).cloned()
        }
        .ok_or_else(|| CoreError::ProjectNotFound(req.project_id.clone()))?;

        // Phase 2: Pre-flight validation under brief vault lock, then drop lock before verify().
        let effective_expected = {
            let vault = vault_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            validate_request_against_vault(&vault, &req)?
        };

        // Phase 3: Execute artifact verification with ZERO locks held.
        let report = verifier.verify(
            &req.project_id,
            req.milestone_index,
            &req.deliverable_bytes,
            effective_expected,
        )?;

        if !report.passed {
            let new_status = {
                let vault = vault_arc
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                vault.bucket_status(req.milestone_index)?
            };
            return Ok(VerificationOutcome {
                project_id: req.project_id,
                milestone_index: req.milestone_index,
                passed: false,
                new_status,
                released_amount: 0,
                elapsed_micros: started.elapsed().as_micros(),
                detail: report.summary,
            });
        }

        // Phase 4: Re-acquire vault lock, re-validate TOCTOU invariants, stage atomically, commit.
        let (new_status, released_amount) = {
            let mut vault = vault_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = validate_request_against_vault(&vault, &req)?;

            let now = self.clock.now();
            let mut staged = vault.clone();

            if staged.bucket_status(req.milestone_index)? == BucketStatus::InProgress {
                staged.submit_deliverable(
                    req.milestone_index,
                    &req.caller_id,
                    report.computed_hash,
                    now,
                )?;
            } else {
                let submitted = staged
                    .bucket(req.milestone_index)?
                    .submitted_artifact_hash();
                if submitted != Some(report.computed_hash) {
                    return Err(CoreError::VerificationFailed(
                        "deliverable bytes do not match submitted artifact hash".to_string(),
                    ));
                }
            }

            let released_amount = if req.auto_release_on_verify {
                match staged.verifier_auto_release(
                    req.milestone_index,
                    now,
                    self.adapter.as_ref(),
                    &report.summary,
                ) {
                    Ok(amount) => amount,
                    Err(err) => {
                        // Preserve bond-refund checkpoint if refund_pending_dispute_bond succeeded
                        // before record_payout failed, without leaking any uncommitted transition.
                        if vault
                            .bucket(req.milestone_index)
                            .is_ok_and(|b| b.pending_dispute_bond.is_some())
                            && staged
                                .bucket(req.milestone_index)
                                .is_ok_and(|b| b.pending_dispute_bond.is_none())
                        {
                            if let Ok(b) = vault.bucket_mut(req.milestone_index) {
                                b.pending_dispute_bond = None;
                            }
                        }
                        return Err(err);
                    }
                }
            } else {
                0
            };

            let new_status = staged.bucket_status(req.milestone_index)?;
            staged.verify_conservation()?;
            *vault = staged;
            (new_status, released_amount)
        };

        Ok(VerificationOutcome {
            project_id: req.project_id,
            milestone_index: req.milestone_index,
            passed: true,
            new_status,
            released_amount,
            elapsed_micros: started.elapsed().as_micros(),
            detail: report.summary,
        })
    }
}

fn validate_request_against_vault(
    vault: &EscrowVault,
    req: &VerificationRequest,
) -> Result<Option<[u8; 32]>, CoreError> {
    if req.milestone_index >= vault.bucket_count() {
        return Err(CoreError::InvalidInput(format!(
            "milestone index {} out of bounds (count = {})",
            req.milestone_index,
            vault.bucket_count()
        )));
    }
    if req.caller_id != vault.developer_id() {
        return Err(CoreError::Unauthorized(format!(
            "only developer '{}' can submit/verify deliverables",
            vault.developer_id()
        )));
    }

    let b = vault.bucket(req.milestone_index)?;
    match b.status() {
        BucketStatus::DisputeHold => {
            return Err(CoreError::DisputeAlreadyOpen(req.milestone_index))
        }
        BucketStatus::Released | BucketStatus::Refunded | BucketStatus::Settled => {
            return Err(CoreError::AlreadySettled(req.milestone_index));
        }
        BucketStatus::AwaitingFunding => {
            return Err(CoreError::UnfundedMilestone(req.milestone_index))
        }
        BucketStatus::FundedPendingWork => {
            return Err(CoreError::InvalidState {
                expected: "InProgress".to_string(),
                actual: "FundedPendingWork".to_string(),
            });
        }
        BucketStatus::InReview if !req.auto_release_on_verify => {
            return Err(CoreError::InvalidState {
                expected: "InProgress".to_string(),
                actual: "InReview".to_string(),
            });
        }
        BucketStatus::InProgress | BucketStatus::InReview => {}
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

    if req.auto_release_on_verify
        && b.verification_method() == VerificationMethod::ClientApprovalWithTimeout
    {
        return Err(CoreError::Unauthorized(
            "ClientApprovalWithTimeout milestones cannot be auto-released by verifier without timeout"
                .to_string(),
        ));
    }

    let bucket_expected = b.expected_artifact_hash();
    if let (Some(agreed), Some(requested)) = (bucket_expected, req.expected_hash) {
        if agreed != requested {
            return Err(CoreError::VerificationFailed(
                "request expected_hash does not match milestone expected_artifact_hash".to_string(),
            ));
        }
    }

    Ok(bucket_expected.or(req.expected_hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispute::DisputeConfig;
    use crate::negotiation::{MilestoneDraft, NegotiationSession, DEFAULT_REVIEW_WINDOW_SECS};
    use crate::{FundingMode, InMemoryLedgerAdapter, ManualClock};

    #[derive(Debug, Clone)]
    struct CallRecord {
        kind: &'static str,
        party: String,
        amount: Money,
        reason: String,
    }

    struct FaultyBondAdapter {
        fail_payout: std::sync::atomic::AtomicBool,
        calls: Mutex<Vec<CallRecord>>,
    }

    impl FaultyBondAdapter {
        fn new(fail_payout: bool) -> Self {
            Self {
                fail_payout: std::sync::atomic::AtomicBool::new(fail_payout),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<CallRecord> {
            self.calls.lock().unwrap().clone()
        }

        fn count_reason(&self, kind: &'static str, reason: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.kind == kind && c.reason == reason)
                .count()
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
    }

    impl SettlementAdapter for FaultyBondAdapter {
        fn record_deposit(
            &self,
            project_id: &str,
            from: &str,
            amount: Money,
        ) -> Result<String, CoreError> {
            let mut calls = self.calls.lock().unwrap();
            let id = calls.len() + 1;
            calls.push(CallRecord {
                kind: "deposit",
                party: from.to_string(),
                amount,
                reason: "deposit".to_string(),
            });
            Ok(format!("dep:{project_id}:{id}"))
        }

        fn record_payout(
            &self,
            project_id: &str,
            to: &str,
            amount: Money,
            reason: &str,
        ) -> Result<String, CoreError> {
            if self.fail_payout.load(Ordering::SeqCst) {
                return Err(CoreError::InvalidState {
                    expected: "payout ok".to_string(),
                    actual: "injected payout failure".to_string(),
                });
            }
            let mut calls = self.calls.lock().unwrap();
            let id = calls.len() + 1;
            calls.push(CallRecord {
                kind: "payout",
                party: to.to_string(),
                amount,
                reason: reason.to_string(),
            });
            Ok(format!("pay:{project_id}:{id}"))
        }

        fn record_refund(
            &self,
            project_id: &str,
            to: &str,
            amount: Money,
            reason: &str,
        ) -> Result<String, CoreError> {
            let mut calls = self.calls.lock().unwrap();
            let id = calls.len() + 1;
            calls.push(CallRecord {
                kind: "refund",
                party: to.to_string(),
                amount,
                reason: reason.to_string(),
            });
            Ok(format!("ref:{project_id}:{id}"))
        }
    }

    fn setup_in_review_with_pending_bond(
        pid: &str,
        method: VerificationMethod,
        payload: &[u8],
        bond_amount: Money,
        dispute_adapter: &dyn SettlementAdapter,
    ) -> EscrowVault {
        let setup_adapter = InMemoryLedgerAdapter::new();
        let hash = sha256(payload);
        let m0 = MilestoneDraft {
            title: "M0".to_string(),
            deliverable_spec: "spec".to_string(),
            acceptance_criteria: "criteria".to_string(),
            deadline_secs: 500_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 10_000,
            verification_method: method,
            expected_artifact_hash: Some(hash),
        };
        let mut sess = NegotiationSession::propose(
            format!("sess-{pid}"),
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![m0],
            2,
            3_600,
            100,
        )
        .unwrap();
        let terms_hash = sess.current_terms_hash();
        sess.accept("dev", terms_hash, 100).unwrap();

        let mut vault =
            EscrowVault::create_from_agreed(pid, &mut sess, 10_000, 100, &setup_adapter).unwrap();
        vault.start_milestone(0, "dev", 150).unwrap();
        vault.submit_deliverable(0, "dev", hash, 200).unwrap();

        let cfg = DisputeConfig {
            bond_amount,
            evidence_window_secs: 86_400,
            arbitration_window_secs: 259_200,
            signature_window_secs: 86_400,
            abandonment_grace_secs: 172_800,
        };
        // record_deposit succeeds, record_payout for undisputed remainder fails -> pending_dispute_bond retained
        assert!(vault
            .raise_dispute(
                0,
                "client",
                5_000,
                bond_amount,
                "arb1",
                &cfg,
                250,
                dispute_adapter
            )
            .is_err());
        assert!(vault.bucket(0).unwrap().pending_dispute_bond.is_some());
        assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);
        vault
    }

    #[test]
    fn verifier_auto_release_payout_failure_preserves_bond_checkpoint_across_post_failure_paths() {
        let cfg = DisputeConfig {
            bond_amount: 1_000,
            evidence_window_secs: 86_400,
            arbitration_window_secs: 259_200,
            signature_window_secs: 86_400,
            abandonment_grace_secs: 172_800,
        };
        let payload = b"deliverable-payload";

        // Path A: After verify_batch_concurrent fails at record_payout, same party raises dispute -> must deposit fresh bond
        let adapter_a = Arc::new(FaultyBondAdapter::new(true));
        let vault_a = setup_in_review_with_pending_bond(
            "p-post-same",
            VerificationMethod::ArtifactHashMatch,
            payload,
            1_000,
            adapter_a.as_ref(),
        );
        let coord_a =
            ConcurrentCoordinator::new(adapter_a.clone(), Arc::new(ManualClock::new(300)));
        coord_a.register_project(vault_a).unwrap();

        let res_a = coord_a.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-post-same".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert!(res_a[0].is_err());
        assert_eq!(adapter_a.count_reason("refund", "dispute_bond_returned"), 1);
        assert_eq!(adapter_a.sum_kind("refund"), 1_000);
        assert_eq!(adapter_a.sum_kind("deposit"), 1_000);
        coord_a.verify_all_projects_integrity().unwrap();

        {
            let map = coord_a.projects.read().unwrap();
            let vault_arc = map.get("p-post-same").unwrap();
            let mut vault = vault_arc.lock().unwrap();
            assert!(vault.bucket(0).unwrap().pending_dispute_bond.is_none());
            assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InReview);

            adapter_a.fail_payout.store(false, Ordering::SeqCst);
            let (undisputed, held) = vault
                .raise_dispute(
                    0,
                    "client",
                    5_000,
                    1_000,
                    "arb1",
                    &cfg,
                    350,
                    adapter_a.as_ref(),
                )
                .unwrap();
            assert_eq!((undisputed, held), (5_000, 5_000));
            // Must deposit a fresh bond rather than reusing the already-refunded bond
            assert_eq!(adapter_a.sum_kind("deposit"), 2_000);
            assert_eq!(adapter_a.count_reason("refund", "dispute_bond_returned"), 1);
            assert!(vault.verify_conservation().is_ok());
            assert!(vault.verify_receipt_chain());
        }

        // Path B: After verify_batch_concurrent fails at record_payout, different party raises dispute -> no client double-refund, dev deposits fresh bond
        let adapter_b = Arc::new(FaultyBondAdapter::new(true));
        let vault_b = setup_in_review_with_pending_bond(
            "p-post-other",
            VerificationMethod::RepoCommitCheck,
            payload,
            1_000,
            adapter_b.as_ref(),
        );
        let coord_b =
            ConcurrentCoordinator::new(adapter_b.clone(), Arc::new(ManualClock::new(300)));
        coord_b.register_project(vault_b).unwrap();

        let res_b = coord_b.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-post-other".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert!(res_b[0].is_err());
        assert_eq!(adapter_b.count_reason("refund", "dispute_bond_returned"), 1);

        {
            let map = coord_b.projects.read().unwrap();
            let vault_arc = map.get("p-post-other").unwrap();
            let mut vault = vault_arc.lock().unwrap();
            assert!(vault.bucket(0).unwrap().pending_dispute_bond.is_none());

            adapter_b.fail_payout.store(false, Ordering::SeqCst);
            let (undisputed, held) = vault
                .raise_dispute(
                    0,
                    "dev",
                    5_000,
                    1_000,
                    "arb1",
                    &cfg,
                    350,
                    adapter_b.as_ref(),
                )
                .unwrap();
            assert_eq!((undisputed, held), (5_000, 5_000));
            assert_eq!(adapter_b.count_reason("refund", "dispute_bond_returned"), 1);
            assert_eq!(adapter_b.sum_kind("refund"), 1_000);
            assert_eq!(adapter_b.sum_kind("deposit"), 2_000);
            let calls = adapter_b.calls();
            assert_eq!(
                calls
                    .iter()
                    .filter(|c| c.kind == "deposit" && c.party == "dev" && c.amount == 1_000)
                    .count(),
                1
            );
            assert_eq!(calls.last().unwrap().kind, "payout");
            assert_eq!(calls.last().unwrap().reason, "dispute_undisputed_release");
            assert!(vault.verify_conservation().is_ok());
            assert!(vault.verify_receipt_chain());
        }

        // Path C: After verify_batch_concurrent fails at record_payout, approve_and_release settles principal with 1x bond refund
        let adapter_c = Arc::new(FaultyBondAdapter::new(true));
        let vault_c = setup_in_review_with_pending_bond(
            "p-post-approve",
            VerificationMethod::ArtifactHashMatch,
            payload,
            1_000,
            adapter_c.as_ref(),
        );
        let coord_c =
            ConcurrentCoordinator::new(adapter_c.clone(), Arc::new(ManualClock::new(300)));
        coord_c.register_project(vault_c).unwrap();

        let res_c = coord_c.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-post-approve".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert!(res_c[0].is_err());

        {
            let map = coord_c.projects.read().unwrap();
            let vault_arc = map.get("p-post-approve").unwrap();
            let mut vault = vault_arc.lock().unwrap();
            assert!(vault.bucket(0).unwrap().pending_dispute_bond.is_none());

            adapter_c.fail_payout.store(false, Ordering::SeqCst);
            let released = vault
                .approve_and_release(0, "client", 350, adapter_c.as_ref())
                .unwrap();
            assert_eq!(released, 10_000);
            assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::Released);
            assert_eq!(adapter_c.count_reason("refund", "dispute_bond_returned"), 1);
            assert_eq!(adapter_c.sum_kind("refund"), 1_000);
            assert_eq!(adapter_c.sum_kind("payout"), 10_000);
            assert!(vault.verify_conservation().is_ok());
            assert!(vault.verify_receipt_chain());
        }
    }

    #[test]
    fn verifier_in_progress_payout_failure_does_not_leak_submit_deliverable() {
        let setup_adapter = InMemoryLedgerAdapter::new();
        let payload = b"in-progress-payload";
        let hash = sha256(payload);
        let m0 = MilestoneDraft {
            title: "M0".to_string(),
            deliverable_spec: "spec".to_string(),
            acceptance_criteria: "criteria".to_string(),
            deadline_secs: 500_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 10_000,
            verification_method: VerificationMethod::ArtifactHashMatch,
            expected_artifact_hash: Some(hash),
        };
        let mut sess = NegotiationSession::propose(
            "sess-inprog",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![m0],
            2,
            3_600,
            100,
        )
        .unwrap();
        let th = sess.current_terms_hash();
        sess.accept("dev", th, 100).unwrap();
        let mut vault =
            EscrowVault::create_from_agreed("p-inprog", &mut sess, 10_000, 100, &setup_adapter)
                .unwrap();
        vault.start_milestone(0, "dev", 150).unwrap();
        let initial_receipts = vault.receipts_len();

        let adapter = Arc::new(FaultyBondAdapter::new(true));
        let coord = ConcurrentCoordinator::new(adapter.clone(), Arc::new(ManualClock::new(200)));
        coord.register_project(vault).unwrap();

        let res = coord.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-inprog".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        assert!(res[0].is_err());

        {
            let map = coord.projects.read().unwrap();
            let vault = map.get("p-inprog").unwrap().lock().unwrap();
            assert_eq!(vault.bucket_status(0).unwrap(), BucketStatus::InProgress);
            assert_eq!(vault.receipts_len(), initial_receipts);
            assert!(vault.bucket(0).unwrap().submitted_at().is_none());
            assert!(vault.verify_conservation().is_ok());
            assert!(vault.verify_receipt_chain());
        }

        // Recover and retry -> succeeds cleanly
        adapter.fail_payout.store(false, Ordering::SeqCst);
        let retry = coord.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-inprog".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            Arc::new(Sha256ArtifactVerifier),
        );
        let outcome = retry[0].as_ref().unwrap();
        assert!(outcome.passed);
        assert_eq!(outcome.new_status, BucketStatus::Released);
        assert_eq!(outcome.released_amount, 10_000);
        assert_eq!(adapter.sum_kind("payout"), 10_000);
        coord.verify_all_projects_integrity().unwrap();
    }

    struct CountingVerifier {
        calls: AtomicUsize,
    }

    impl ArtifactVerifier for CountingVerifier {
        fn verify(
            &self,
            project_id: &str,
            milestone_index: usize,
            deliverable_bytes: &[u8],
            expected_hash: Option<[u8; 32]>,
        ) -> Result<VerificationReport, CoreError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Sha256ArtifactVerifier.verify(
                project_id,
                milestone_index,
                deliverable_bytes,
                expected_hash,
            )
        }
    }

    #[test]
    fn verifier_phase2_rejects_partial_mutual_cancel_before_verify() {
        let payload = b"phase2-mc-payload";
        let hash = sha256(payload);
        let m0 = MilestoneDraft {
            title: "M0".to_string(),
            deliverable_spec: "spec".to_string(),
            acceptance_criteria: "criteria".to_string(),
            deadline_secs: 500_000,
            review_window_secs: DEFAULT_REVIEW_WINDOW_SECS,
            allocated_amount: 10_000,
            verification_method: VerificationMethod::ArtifactHashMatch,
            expected_artifact_hash: Some(hash),
        };
        let mut sess = NegotiationSession::propose(
            "sess-p2-mc",
            "client",
            "dev",
            "client",
            "USD",
            FundingMode::FullUpfront,
            vec![m0],
            2,
            3_600,
            100,
        )
        .unwrap();
        let th = sess.current_terms_hash();
        sess.accept("dev", th, 100).unwrap();

        let setup_adapter = InMemoryLedgerAdapter::new();
        let mut vault =
            EscrowVault::create_from_agreed("p-p2-mc", &mut sess, 10_000, 100, &setup_adapter)
                .unwrap();
        vault.start_milestone(0, "dev", 150).unwrap();
        vault.submit_deliverable(0, "dev", hash, 200).unwrap();
        vault.propose_mutual_cancel(0, "dev", 6_000, 250).unwrap();

        // Fail refund during accept_mutual_cancel -> payout settled, refund unsettled
        struct FailRefundAdapter;
        impl SettlementAdapter for FailRefundAdapter {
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
                Ok(format!("pay:{project_id}:{amount}"))
            }
            fn record_refund(
                &self,
                _project_id: &str,
                _to: &str,
                _amount: Money,
                _reason: &str,
            ) -> Result<String, CoreError> {
                Err(CoreError::InvalidState {
                    expected: "refund ok".to_string(),
                    actual: "injected refund failure".to_string(),
                })
            }
        }
        assert!(vault
            .accept_mutual_cancel(0, "client", 260, &FailRefundAdapter)
            .is_err());

        let coord = ConcurrentCoordinator::new(
            Arc::new(InMemoryLedgerAdapter::new()),
            Arc::new(ManualClock::new(300)),
        );
        coord.register_project(vault).unwrap();

        let verifier = Arc::new(CountingVerifier {
            calls: AtomicUsize::new(0),
        });
        let outcomes = coord.verify_batch_concurrent(
            vec![VerificationRequest {
                project_id: "p-p2-mc".to_string(),
                milestone_index: 0,
                caller_id: "dev".to_string(),
                deliverable_bytes: payload.to_vec(),
                expected_hash: None,
                auto_release_on_verify: true,
            }],
            verifier.clone(),
        );
        assert!(matches!(outcomes[0], Err(CoreError::InvalidState { .. })));
        assert_eq!(verifier.calls.load(Ordering::SeqCst), 0);
    }
}
