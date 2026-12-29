# FairPay Plain-English Flow & Trust Guide

This guide explains how money, milestones, conflicts, and concurrent verifications work in FairPay (`core-engine/`) so clients and developers can understand and trust the exact rules before locking a single cent.

---

## 1. Cost Negotiation & Milestone Definition (`negotiation.rs`)

1. **Propose (`NegotiationSession::propose`)**: Either the client or the developer proposes:
   - Total budget & currency,
   - **Funding mode**:
     - `FullUpfront`: Client locks 100% of the budget into escrow before work starts.
     - `MilestoneGated`: Client funds milestones one-by-one (or a prefix) before the developer starts each milestone.
   - **Milestones (`MilestoneDraft`)**: Title, deliverable spec, acceptance criteria, deadline, review window (`DEFAULT_REVIEW_WINDOW_SECS`), verification method (`ClientApprovalWithTimeout`, `ArtifactHashMatch`, or `RepoCommitCheck`), and allocated amount (or BPS split).
   - **Offer TTL & Max Rounds**: Prevents stale offers or endless haggling.
2. **Counter (`counter`)**: Parties take turns (`active_turn`) adjusting cost, milestones, or funding mode. Every proposal/counter computes a deterministic `terms_hash`.
3. **Accept (`accept`)**: The counterparty signs/accepts the exact `terms_hash` they reviewed—if the terms changed, stale hashes are rejected.
4. **Zero-Dust Fund Allocation (`allocate_from_bps`)**: Basis-point (BPS, summing to `10_000`) splits use **Hamilton largest-remainder allocation**, guaranteeing `sum(milestone_amounts) == total_budget` with zero rounding dust left behind.

---

## 2. How Money Moves (`escrow.rs`)

Once agreed, `EscrowVault::create_from_agreed` locks the session and creates isolated per-milestone buckets. Every unit of money is tracked by a strict conservation invariant:

`total_deposited == total_locked + total_released + total_refunded`

Every financial transition emits a **hash-chained `LedgerReceipt`**, making any tampering immediately detectable.

- **Before Work Starts (`AwaitingFunding` / `FundedPendingWork`)**:
  - Developers **cannot** start or submit an unfunded milestone.
  - Only while **no milestone has started** (`cancel_unstarted_project`), the client can cancel and receive a 100% refund.
- **Once Work Starts (`InProgress` — One-Way Lock)**:
  - As soon as a developer starts a milestone, **unilateral client withdrawal/clawback is permanently blocked**. The client cannot pull funds out and leave the developer stranded.

---

## 3. Conflict Resolution & Anti-Stranding Safeguards (`dispute.rs`)

| Scenario | How FairPay Protects Both Parties |
| :--- | :--- |
| **Client ghosts after delivery** | Every submitted milestone starts a review window. If the client neither approves nor raises a dispute before the deadline, `auto_release` pays the developer automatically. |
| **Partial disagreement** | Client raises a **Partial Dispute** (`disputed_bps < 10_000`) with a required **dispute bond**. The undisputed portion releases **immediately** to the developer; only the contested slice is held. |
| **Full dispute** | Both sides submit evidence within `evidence_window_secs`. An arbitrator rules (`submit_ruling`). |
| **Arbitrator stalls** | After `arbitration_window_secs`, anyone can call `escalate_arbitrator` to route the case to a fallback arbitrator. |
| **Party refuses to sign ruling** | After `signature_window_secs`, anyone can call `finalize_ruling` permissionlessly so funds never stay stuck. |
| **Dispute bond accountability** | The dispute bond is forfeited if the disputer loses, deterring bad-faith freeze attempts. |
| **Both parties agree to stop** | `propose_mutual_cancel` / `accept_mutual_cancel` splits remaining locked funds by agreed terms (blocked once a milestone is already submitted/settled). |
| **Developer disappears mid-work** | After `deadline + abandonment_grace_secs` with no submission, `claim_abandonment_refund` safely returns locked funds to the client. |

---

## 4. Concurrent Verification Across 10+ Projects (`verifier.rs`)

- **Isolated State per Project**: `ConcurrentCoordinator` stores each project's `EscrowVault` in its own independent `Arc<Mutex<...>>` slot.
- **Non-Blocking Execution**: Verification batches (`verify_batch`) run across a bounded worker pool—a slow or failing verification on Project #1 **never blocks or corrupts** Projects #2–#12+.
- **Deterministic SHA-256 Verification**: `Sha256ArtifactVerifier` checks deliverable bytes against `expected_artifact_hash` with zero external network calls or gas costs.
