import Link from "next/link";
import { MoneyRail } from "@/components/shared/MoneyRail";
import { StatusBadge } from "@/components/shared/StatusBadge";

const TIMELINE = [
  {
    step: "1. Negotiate & Agree",
    when: "Day 0",
    what: "Client and developer agree on total cost, milestone splits (zero-dust BPS), and a 48h review window.",
    badge: <StatusBadge kind="locked" label="● Terms Locked" />,
  },
  {
    step: "2. Fund Escrow Container",
    when: "Before work starts",
    what: "Client locks 100% upfront or funds the first milestone. Unfunded milestones cannot be started.",
    badge: <StatusBadge kind="locked" label="● Funds Locked" />,
  },
  {
    step: "3. Work & Submit Deliverable",
    when: "During sprint",
    what: "Once started, unilateral client clawback is blocked. Developer submits an artifact hash or GitHub commit.",
    badge: <StatusBadge kind="held" label="◷ 48h Review Starts" />,
  },
  {
    step: "4a. Normal Approval or Ghosting",
    when: "Within 48h (exact UTC/local deadline)",
    what: "Client approves, or—if the client ghosts past the deadline—the system auto-releases 100% to the developer.",
    badge: <StatusBadge kind="released" label="✓ Released" />,
  },
  {
    step: "4b. Partial Dispute Path",
    when: "If 20% is contested",
    what: "Client posts a dispute bond. The undisputed 80% releases immediately; only 20% is held for arbitration.",
    badge: <StatusBadge kind="disputed" label="⚠ Held · 20%" />,
  },
];

export default function HowItWorksPage() {
  return (
    <div className="flex flex-col gap-10 py-2">
      <header className="flex flex-col gap-3">
        <span className="badge badge--active w-fit">● Protocol Timeline</span>
        <h1 className="text-3xl sm:text-4xl font-bold">How FairPay Works</h1>
        <p className="prose-measure text-base text-[var(--text-secondary)]">
          Every stage answers four questions: how much money is involved, where it is held, what happens next, and when it moves.
        </p>
      </header>

      <MoneyRail totalUsd={3000} releasedUsd={1000} lockedUsd={2000} interactive label="Interactive Split Simulator" />

      <section className="flex flex-col gap-4">
        {TIMELINE.map((t) => (
          <div key={t.step} className="card flex flex-col sm:flex-row sm:items-center justify-between gap-4">
            <div className="flex flex-col gap-1.5">
              <div className="flex flex-wrap items-center gap-3">
                <h2 className="text-lg font-bold">{t.step}</h2>
                <span className="font-mono text-xs text-[var(--text-secondary)]">{t.when}</span>
              </div>
              <p className="prose-measure text-sm text-[var(--text-secondary)]">{t.what}</p>
            </div>
            <div className="shrink-0">{t.badge}</div>
          </div>
        ))}
      </section>

      <div className="flex flex-wrap gap-3">
        <Link href="/sandbox" className="btn-primary">Try Live Sandbox</Link>
        <Link href="/pricing" className="btn-secondary">See Pricing &amp; Worked Example</Link>
      </div>
    </div>
  );
}
