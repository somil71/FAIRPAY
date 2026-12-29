# FairPay — Milestone Escrow & Concurrent Verification

FairPay is a milestone-based escrow and payment system designed so clients and developers can agree on costs, lock funds safely, verify deliverables concurrently, and resolve disputes without leaving anyone stranded.

## Why FairPay

- **No Unilateral Clawback:** Once a developer starts a milestone, the client cannot pull locked funds out.
- **48-Hour Auto-Release:** If a client goes silent after work is submitted, funds release automatically when the review window expires.
- **Partial Disputes Only:** Disputing 20% of a milestone pays the undisputed 80% immediately instead of freezing the entire contract.
- **Zero-Cost Local Core & Verification:** `core-engine/` runs negotiation, zero-dust Hamilton BPS allocation, conflict resolution, and 12-project concurrent SHA-256 verification locally in Rust at `$0` gas.
- **Passkey & Gasless UX:** Frontend supports Passkey Smart Wallets (`coinbaseWallet`) and EIP-5792 Paymaster gas sponsorship, plus an interactive `/sandbox` checkout.

---

## Repository Structure

| Directory | Purpose |
| :--- | :--- |
| `core-engine/` | Zero-dependency Rust core (`fairpay_core`) + `fairpay-demo` CLI (`62` unit/adversarial/concurrent tests). |
| `e2e-tests/` | Opaque-box Rust E2E test suite (`123` tests across feature, boundary, pairwise, and 12-project workload tiers). |
| `contracts/` | Solidity smart contracts (`FairPayEscrow`, `ArbitrationPool`, `ReputationNFT`, `RetainerEscrow`, `TemplateRegistry`) configured for Hardhat & Base Sepolia. |
| `backend/` | Express + Prisma + Redis/BullMQ API with structured logging, p95 latency tracking, on-chain event indexer, and `/api/sandbox`. |
| `frontend/` | Next.js 14 App Router UI (Deep Petrol palette, `/sandbox` checkout, Passkey + Paymaster hooks). |
| `scripts/` | Automated PostgreSQL backup & restore verification scripts (`db-backup.sh`, `db-backup.ps1`). |
| `docs/` | Plain-English [Flow & Trust Guide](docs/FLOW_AND_TRUST.md) and [Cost & Simplicity Analysis](docs/COST_AND_SIMPLICITY.md). |

---

## Quick Start (Zero-Cost Local Run)

### 1. Rust Core & Interactive Demo (`$0` gas, no DB required)
```bash
cd core-engine
cargo test
cargo run --bin fairpay-demo
```

Run the 123-test opaque-box E2E suite:
```bash
cd e2e-tests
cargo test
```

### 2. Smart Contracts
```bash
cd contracts
npm install
npx hardhat test
```

### 3. Backend & Frontend
```bash
# Install dependencies
npm run install:all

# Backend tests & server (http://localhost:4000)
cd backend
npm test
npm run dev

# Frontend (http://localhost:3000 & http://localhost:3000/sandbox)
cd frontend
npm run lint
npm run dev
```

---

## Free-Tier Deployment Setup

- **Contracts (Base Sepolia):** Set `DEPLOYER_PRIVATE_KEY` and `BASESCAN_API_KEY` in `contracts/.env`, then run `cd contracts && npm run deploy:base-sepolia` and `npm run verify:base-sepolia`.
- **Database:** Create a free PostgreSQL instance on Neon or Supabase and run `npx prisma db push` in `backend/`.
- **Backend (Render):** Deploy using [render.yaml](render.yaml) (free tier, `/health` probe).
- **Frontend (Vercel):** Deploy `frontend/` using [frontend/vercel.json](frontend/vercel.json) and set `NEXT_PUBLIC_BACKEND_URL`.

---

## Licensing & Notices

- Core engine (`core-engine/`) is licensed under **MIT**.
- See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [LICENSE_LOG.md](LICENSE_LOG.md) for dependency audit records.
