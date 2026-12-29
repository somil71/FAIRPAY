# FairPay — Milestone Escrow & Concurrent Verification

**Milestone-based escrow and settlement that never leaves a developer stranded.**

FairPay solves the three biggest trust failures in freelance and contract work: **client ghosting**, **all-or-nothing payment freezes during disputes**, and **high blockchain/platform fees**. Clients and developers agree on costs and milestones upfront, lock funds in isolated per-milestone containers, verify deliverables concurrently across 10+ projects at zero gas cost, and settle automatically under deterministic rules.

---

## The Problem vs. How FairPay Solves It

| Failure Mode | Traditional Platforms & Standard Escrows | FairPay |
| :--- | :--- | :--- |
| **Client ghosts after delivery** | Freelancer waits indefinitely or begs support for mediation. | **48-Hour Auto-Release:** Submitted deliverables start a fixed review window; if the client stays silent, funds release automatically. |
| **Unilateral withdrawal** | Client can pull funds or trigger chargebacks mid-work. | **One-Way Work Lock:** Once a developer starts a milestone, unilateral client clawback is permanently blocked. |
| **Minor disagreement freezes 100%** | Disputing 20% of a milestone locks the entire payout for weeks. | **Partial Disputes:** Disputing `20%` pays the undisputed `80%` immediately; only the contested slice enters arbitration. |
| **Blockchain cost & UX barrier** | Users need MetaMask, seed phrases, ETH for gas, and pay per verification. | **Off-Chain Rust Core + Gasless UX:** `core-engine/` runs negotiation, allocation, and 12-project verification at `$0` gas; optional L2 settlement uses Passkey Smart Wallets + Paymasters. |
| **Platform lock-in & high cuts** | `10%–20%` combined fees and platform-trapped reviews. | **Portable Reputation:** Soulbound `ReputationNFT` credentials record on-time delivery and dispute outcomes without platform lock-in. |

---

## How the Money Flows

```
1. Negotiate & Agree (negotiation.rs)
   Propose / Counter (terms_hash verified) ──▶ Accept ──▶ Hamilton BPS Split (zero dust)
                                                               │
2. Fund Isolated Buckets (escrow.rs)                           ▼
   FullUpfront (100% locked) or MilestoneGated (prefix funded)
   Invariant: total_deposited == total_locked + total_released + total_refunded
                                                               │
3. Work & Concurrent Verification (verifier.rs)                ▼
   Start Milestone (one-way lock) ──▶ Submit Deliverable ──▶ SHA-256 / GitHub / Review
                                                               │
4. Deterministic Settlement (dispute.rs)                       ▼
   ├─ Client Approves ──────────────────────────▶ 100% Released
   ├─ 48h Review Expires (Client Silent) ───────▶ 100% Auto-Released
   ├─ Partial Dispute (e.g. 20% contested) ─────▶ 80% Released Immediately + 20% Held
   ├─ Arbitrator Stalls / Party Refuses Sign ───▶ Timeout Escalation + Permissionless Finalize
   └─ Developer Abandons Past Grace Period ─────▶ Client Refund
```

---

## Architecture & Tech Stack

### 1. Zero-Dependency Rust Core (`core-engine/`)
- **`negotiation.rs`:** Turn-based bilateral cost negotiation (`NegotiationSession`), `MilestoneDraft` validation, offer TTL & round caps, and Hamilton largest-remainder BPS allocation (`allocate_from_bps`) with zero rounding dust.
- **`escrow.rs`:** `EscrowVault` with per-milestone state isolation, strict conservation accounting, and hash-chained `LedgerReceipt`s for tamper detection.
- **`dispute.rs`:** Partial/full dispute holds, staked dispute bonds (forfeited on loss), evidence windows, arbitrator timeout escalation, permissionless `finalize_ruling`, mutual cancellation, and abandonment refunds.
- **`verifier.rs`:** `ConcurrentCoordinator` isolating each project in its own `Arc<Mutex<...>>` slot + bounded parallel `verify_batch` execution (`10+` concurrent projects with zero cross-project blocking) and `Sha256ArtifactVerifier`.
- **`src/bin/demo.rs`:** Self-contained CLI (`fairpay-demo`) demonstrating negotiation, anti-clawback, partial dispute, and 12-project concurrent verification at `$0` gas.

### 2. Smart Contracts (`contracts/`)
- **`FairPayEscrow.sol`:** Multi-milestone ETH/ERC-20 escrow with fee-on-transfer balance checks, 48h default release, partial disputes, and dual-acknowledge / deadline ruling execution with arbitrator fee + prevailing-party bond routing.
- **`ArbitrationPool.sol`:** Specialty-indexed arbitrator registry with Reputation NFT staking, slashing, and `fallbackArbitrator` support.
- **`ReputationNFT.sol`:** Non-transferable soulbound credentials tracking completed contracts, on-time delivery, and dispute fairness.
- **`RetainerEscrow.sol` & `TemplateRegistry.sol`:** Recurring retainer periods and reusable milestone templates.
- Configured for **Hardhat** local testing and **Base Sepolia** deployment + Basescan verification.

### 3. Backend API & Workers (`backend/`)
- **Express + Prisma (PostgreSQL) + Redis/BullMQ:** REST endpoints for auth, contracts, milestones, disputes, jobs, reputation, IPFS pinning (Pinata), and `/api/sandbox`.
- **Security & Reliability:** Wallet signature auth (`ethers.verifyMessage`) with `HttpOnly`/`SameSite=lax` cookies, fail-fast production `JWT_SECRET`, Zod schema validation, tiered rate limiting, structured JSON logging with automatic secret/PII redaction (`logger.ts`), `X-Request-Id` trace headers, p95 latency tracking (`/health/metrics`), and `eventIndexer.ts` for on-chain state sync.
- **Automated Backups:** Cross-platform `pg_dump` + `pg_restore` verification scripts (`scripts/db-backup.sh`, `scripts/db-backup.ps1`) and daily CI restore verification (`.github/workflows/db-backup-verify.yml`).

### 4. Frontend (`frontend/`)
- **Next.js 14 App Router + Tailwind CSS + wagmi/viem:**
  - **Design System:** Golden-Angle **Deep Petrol** palette (`#34748A` Main, `#F2EC5C` Accent on clickable actions, `#9EC2CF` Light, `#142C35` Dark) paired with a single Cool Charcoal grey family, `next/font` typography (`Inter`, `IBM Plex Mono`, `Playfair Display`), `slashed-zero` IDs, `prefers-reduced-motion`, and `320px` responsive layouts.
  - **Gasless Onboarding:** Passkey Smart Wallet connector (`coinbaseWallet`) + EIP-5792 `useGaslessWrite` Paymaster sponsorship hook (`NEXT_PUBLIC_PAYMASTER_URL`).
  - **Live Sandbox (`/sandbox`):** Interactive checkout supporting Base Sepolia USDC and Stripe Test Card simulation, 20% partial disputes, and 48h auto-release settlement receipts.

---

## Repository Map

| Path | Description |
| :--- | :--- |
| `core-engine/` | Zero-dependency Rust escrow, negotiation, dispute, and concurrent verification engine (`62` tests + `fairpay-demo`). |
| `e2e-tests/` | Opaque-box Rust E2E suite (`123` tests across feature, boundary, pairwise, and 12-project workload tiers). |
| `contracts/` | Solidity smart contracts, Hardhat tests (`12` passing), and Base Sepolia deploy/verify scripts. |
| `backend/` | Express API, Prisma schema/seed, BullMQ workers, event indexer, and integration tests (`5` passing). |
| `frontend/` | Next.js web app (`15` routes including `/`, `/sandbox`, `/create`, `/contracts`, `/jobs`, `/arbitrate`). |
| `scripts/` | PostgreSQL backup and restore-verification scripts (`db-backup.sh`, `db-backup.ps1`). |
| `k8s/` | Kubernetes manifests for backend, frontend, worker, Postgres, Redis, and ingress. |
| `docs/` | [Flow & Trust Guide](docs/FLOW_AND_TRUST.md) and [Cost & Simplicity Analysis](docs/COST_AND_SIMPLICITY.md). |

---

## Quick Start

### Zero-Cost Rust Core & E2E Suite (No DB or RPC Required)
```bash
# Run 62 unit, adversarial, and concurrency tests
cd core-engine
cargo test

# Run the interactive $0-gas lifecycle & 12-project demo
cargo run --bin fairpay-demo

# Run all 123 opaque-box E2E tests
cd ../e2e-tests
cargo test
```

### Smart Contracts
```bash
cd contracts
npm install
npx hardhat test
```

### Backend & Frontend
```bash
# From repo root
npm run install:all

# Backend tests & dev server (http://localhost:4000)
cd backend
npm test
npm run dev

# Frontend lint, build & dev server (http://localhost:3000)
cd frontend
npm run lint
npm run dev
```

---

## Free-Tier Deployment

- **Contracts (Base Sepolia):** Set `DEPLOYER_PRIVATE_KEY` and `BASESCAN_API_KEY` in `contracts/.env`, then run `cd contracts && npm run deploy:base-sepolia` and `npm run verify:base-sepolia`.
- **Database (Neon / Supabase):** Provision a free PostgreSQL database and run `cd backend && npx prisma db push`.
- **Backend (Render):** Deploy with [render.yaml](render.yaml) (free plan, `/health` probe).
- **Frontend (Vercel):** Deploy `frontend/` with [frontend/vercel.json](frontend/vercel.json) and set `NEXT_PUBLIC_BACKEND_URL`.

---

## Licensing & Documentation

- `fairpay-core` (`core-engine/`) is licensed under **MIT**.
- Dependency audit records and notices are maintained in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [LICENSE_LOG.md](LICENSE_LOG.md).
- Detailed user-facing rules and cost math are documented in [docs/FLOW_AND_TRUST.md](docs/FLOW_AND_TRUST.md) and [docs/COST_AND_SIMPLICITY.md](docs/COST_AND_SIMPLICITY.md).
