import type { Metadata } from "next";
import Link from "next/link";

export const metadata: Metadata = {
  title: "Security",
  description: "What FairPay protects, current beta limits, and honest audit status.",
};

export default function SecurityPage() {
  return (
    <div className="flex flex-col gap-10 py-2">
      <header className="flex flex-col gap-3">
        <span className="badge badge--active w-fit">● Security &amp; Limits</span>
        <h1 className="text-3xl sm:text-4xl font-bold">Security Architecture &amp; Honest Status</h1>
        <p className="prose-measure text-base text-[var(--text-secondary)]">
          We never display fake security badges. Below is what is verified today, what is protected by math, and the current limits of the beta.
        </p>
      </header>

      <section className="grid grid-cols-1 md:grid-cols-2 gap-6">
        <div className="card flex flex-col gap-3">
          <h2 className="text-lg font-bold">What Is Protected</h2>
          <ul className="space-y-2 text-sm text-[var(--text-secondary)]">
            <li>• <strong>No Unilateral Clawback:</strong> Once work starts on a milestone, the client cannot withdraw locked funds.</li>
            <li>• <strong>Exact Conservation:</strong> <span className="font-mono">Deposited = Released + Locked + Refunded</span> checked on every state transition.</li>
            <li>• <strong>Tamper-Evident Receipts:</strong> Financial events emit hash-chained receipts.</li>
            <li>• <strong>Cookie &amp; API Hardening:</strong> HttpOnly/SameSite auth cookies, Zod input validation, parameterized Prisma queries, and rate limiting.</li>
          </ul>
        </div>

        <div className="card flex flex-col gap-3">
          <h2 className="text-lg font-bold">Audit Status &amp; Beta Limits</h2>
          <ul className="space-y-2 text-sm text-[var(--text-secondary)]">
            <li>• <strong>Automated Tests:</strong> 62 Rust core tests, 123 E2E tests, 12 Hardhat contract tests, and 5 backend integration tests pass locally.</li>
            <li>• <strong>External Smart-Contract Audit:</strong> <em>Pending</em> — contracts are currently intended for testnet (Base Sepolia) and capped beta amounts until an independent third-party audit completes.</li>
            <li>• <strong>Recommended Beta Cap:</strong> Keep single sandbox/beta contracts within $25–$10,000 until mainnet audit sign-off.</li>
          </ul>
        </div>
      </section>

      <div className="flex flex-wrap gap-3">
        <Link href="/help" className="btn-primary">System Status &amp; Support</Link>
        <Link href="/legal" className="btn-secondary">Dispute &amp; Legal Rules</Link>
      </div>
    </div>
  );
}
