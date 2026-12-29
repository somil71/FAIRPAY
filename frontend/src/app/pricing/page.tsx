import type { Metadata } from "next";
import Link from "next/link";

export const metadata: Metadata = {
  title: "Pricing",
  description: "Every FairPay fee, who pays it, and a worked $3,000 milestone escrow example.",
};

const FEE_ROWS = [
  { item: "Platform Escrow Fee (Beta)", amount: "0%", payer: "None", note: "Free during public beta." },
  { item: "Off-Chain Rust Verification", amount: "$0.00", payer: "None", note: "SHA-256 & 12-project batch checks run off-chain." },
  { item: "Passkey Smart Wallet Gas (Base)", amount: "$0.00", payer: "Sponsored", note: "Covered by FairPay Paymaster when configured." },
  { item: "Dispute Bond (Only if Disputing)", amount: "Contract-defined (e.g. 0.01 ETH / $25)", payer: "Disputing Party", note: "50% pays arbitrator on ruling; 50% awarded to prevailing party." },
  { item: "Fiat Card / Bank Rail (Optional)", amount: "Processor rate (e.g. ~2.9% + $0.30)", payer: "Client (at checkout)", note: "Standard Stripe / on-ramp fee if paying by card." },
];

export default function PricingPage() {
  return (
    <div className="flex flex-col gap-10 py-2">
      <header className="flex flex-col gap-3">
        <span className="badge badge--released w-fit">✓ Transparent Fees</span>
        <h1 className="text-3xl sm:text-4xl font-bold">Pricing &amp; Worked Example</h1>
        <p className="prose-measure text-base text-[var(--text-secondary)]">
          Every fee is disclosed upfront before you lock funds. There are no hidden platform cuts or surprise withdrawal fees.
        </p>
      </header>

      <section className="card overflow-x-auto">
        <table className="w-full text-left border-collapse text-sm">
          <thead>
            <tr className="border-b border-[var(--border)] font-mono text-xs uppercase text-[var(--text-secondary)]">
              <th className="py-3 pr-4">Fee</th>
              <th className="py-3 pr-4">Amount</th>
              <th className="py-3 pr-4">Who Pays</th>
              <th className="py-3">Details</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[var(--border)]">
            {FEE_ROWS.map((r) => (
              <tr key={r.item}>
                <td className="py-3 pr-4 font-semibold text-[#142C35]">{r.item}</td>
                <td className="py-3 pr-4 font-mono font-bold text-[#1B7F4B]">{r.amount}</td>
                <td className="py-3 pr-4 font-mono text-xs">{r.payer}</td>
                <td className="py-3 text-[var(--text-secondary)]">{r.note}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>

      <section className="card flex flex-col gap-4">
        <h2 className="text-xl font-bold">Worked Example: $3,000 Contract (3 Milestones)</h2>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-4 font-mono text-sm tabular-nums">
          <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
            <div className="text-xs text-[var(--text-secondary)]">CLIENT LOCKS</div>
            <div className="text-2xl font-bold text-[#142C35] mt-1">$3,000.00</div>
            <p className="font-sans text-xs text-[var(--text-secondary)] mt-1">Using USDC + Passkey (sponsored gas)</p>
          </div>
          <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
            <div className="text-xs text-[var(--text-secondary)]">FAIRPAY PLATFORM FEE</div>
            <div className="text-2xl font-bold text-[#1B7F4B] mt-1">$0.00</div>
            <p className="font-sans text-xs text-[var(--text-secondary)] mt-1">0% take-rate during beta</p>
          </div>
          <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
            <div className="text-xs text-[var(--text-secondary)]">DEVELOPER RECEIVES</div>
            <div className="text-2xl font-bold text-[#1B7F4B] mt-1">$3,000.00</div>
            <p className="font-sans text-xs text-[var(--text-secondary)] mt-1">100% of milestone payouts</p>
          </div>
        </div>
      </section>

      <div className="flex flex-wrap gap-3">
        <Link href="/sandbox" className="btn-primary">Try Live Sandbox</Link>
        <Link href="/create" className="btn-secondary">Create Contract</Link>
      </div>
    </div>
  );
}
