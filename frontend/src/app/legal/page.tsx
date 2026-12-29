import type { Metadata } from "next";

export const metadata: Metadata = {
  title: "Legal & Dispute Rules",
  description: "FairPay terms, privacy, cookies, refund policy, dispute rules, and acceptable use.",
};

const SECTIONS = [
  {
    title: "Terms of Use",
    body: "FairPay provides deterministic milestone escrow software. Users are responsible for reviewing milestone acceptance criteria, review deadlines, and counterparty addresses before locking funds.",
  },
  {
    title: "Privacy Policy",
    body: "FairPay stores minimal operational metadata (contract IDs, milestone hashes, and public wallet addresses). Secret keys are never logged, and users can export or request deletion of off-chain profile records in Settings.",
  },
  {
    title: "Cookies",
    body: "FairPay uses strictly necessary HttpOnly, SameSite=Lax session cookies for authenticated API requests. No third-party ad tracking cookies are used.",
  },
  {
    title: "Refunds & Cancellations",
    body: "Unstarted contracts can be cancelled for a 100% refund. Once work begins on a milestone, unilateral clawback is disabled; refunds occur only via mutual cancellation, dispute ruling, or developer abandonment past the grace deadline.",
  },
  {
    title: "Dispute Rules",
    body: "Disputes require a bond. Undisputed milestone portions release immediately. Arbitrators rule within the arbitration window, and rulings become permissionlessly finalizable after the signature window.",
  },
  {
    title: "Acceptable Use",
    body: "FairPay may not be used for unlawful payments, sanctions evasion, or fraudulent milestone fabrication.",
  },
];

export default function LegalPage() {
  return (
    <div className="flex flex-col gap-8 py-2">
      <header className="flex flex-col gap-2">
        <span className="badge badge--active w-fit">● Legal</span>
        <h1 className="text-3xl sm:text-4xl font-bold">Legal, Privacy &amp; Dispute Rules</h1>
      </header>

      <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
        {SECTIONS.map((s) => (
          <section key={s.title} className="card flex flex-col gap-2">
            <h2 className="text-lg font-bold">{s.title}</h2>
            <p className="prose-measure text-sm text-[var(--text-secondary)]">{s.body}</p>
          </section>
        ))}
      </div>
    </div>
  );
}
