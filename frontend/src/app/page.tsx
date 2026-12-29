"use client";
import React from "react";
import Link from "next/link";

const SAMPLE_MILESTONES = [
  {
    name: "M1 · API Architecture & Schema",
    amount: "$1,000",
    status: "Released",
    badgeClass: "badge--released",
    note: "Verified by SHA-256 artifact match",
  },
  {
    name: "M2 · Checkout & Webhook Sync",
    amount: "$1,200",
    status: "48h Auto-Release",
    badgeClass: "badge--active",
    note: "Releases automatically if client is silent",
  },
  {
    name: "M3 · UI Polish & Handoff",
    amount: "$800",
    status: "20% Partial Dispute",
    badgeClass: "badge--pending",
    note: "$640 paid immediately · $160 held in review",
  },
];

const SAFEGUARDS = [
  {
    title: "No Unilateral Clawback",
    body: "Once a developer starts a milestone, the client cannot pull locked funds out of escrow and leave the work unpaid.",
  },
  {
    title: "48-Hour Auto-Release",
    body: "Submitted deliverables start a fixed review timer. If the client ghosts or stalls, payment releases automatically.",
  },
  {
    title: "Partial Disputes Only",
    body: "Disputing 20% of a milestone pays the undisputed 80% right away instead of freezing the entire contract.",
  },
];

const FLOW_STEPS = [
  { step: "01", title: "Agree Terms & Cost", desc: "Propose milestones, review windows, and zero-dust BPS splits." },
  { step: "02", title: "Lock Escrow Funds", desc: "Fund all milestones upfront or unlock one milestone at a time." },
  { step: "03", title: "Verify Deliverables", desc: "Check SHA-256 hashes or GitHub commits concurrently across 10+ projects." },
  { step: "04", title: "Settle Fairly", desc: "Approve, auto-release after 48h, or resolve only the contested slice." },
];

export default function HomePage() {
  return (
    <div className="flex flex-col gap-16 py-2">
      {/* Hero + Live Escrow Breakdown */}
      <section className="grid grid-cols-1 lg:grid-cols-12 gap-10 items-center">
        <div className="lg:col-span-6 flex flex-col gap-6">
          <div className="flex items-center gap-3">
            <span className="badge badge--active">Escrow &amp; Settlement</span>
            <span className="text-xs font-mono text-[var(--text-muted)]">Zero user gas</span>
          </div>

          <h1 className="text-4xl sm:text-5xl font-bold tracking-tight leading-[1.1] text-[var(--text-primary)]">
            Milestone escrow that never leaves a developer stranded.
          </h1>

          <p className="prose-measure text-base text-[var(--text-secondary)]">
            Clients and developers agree on costs and milestones upfront. Funds are locked in isolated containers, verified objectively, and released automatically—even if someone stops responding.
          </p>

          <div className="flex flex-wrap items-center gap-4 pt-2">
            <Link href="/sandbox" className="btn-primary">
              Try Live Sandbox
            </Link>
            <Link href="/create" className="btn-secondary">
              Create Contract
            </Link>
          </div>
        </div>

        {/* Concrete Money-Flow Card */}
        <div className="lg:col-span-6">
          <div className="card flex flex-col gap-5 border-[var(--border-light)]">
            <div className="flex items-center justify-between gap-4 border-b border-[var(--border)] pb-4">
              <div>
                <div className="text-xs font-mono uppercase text-[var(--text-muted)]">
                  Project #FP-1042 · Full Upfront
                </div>
                <div className="text-lg font-bold text-[var(--text-primary)]">
                  Escrow Container Ledger
                </div>
              </div>
              <div className="text-right font-mono">
                <div className="text-xs text-[var(--text-muted)]">TOTAL</div>
                <div className="text-xl font-bold text-[var(--primary-light)]">$3,000</div>
              </div>
            </div>

            <div className="flex flex-col gap-3">
              {SAMPLE_MILESTONES.map((m) => (
                <div
                  key={m.name}
                  className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)] flex flex-col gap-2"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">
                      {m.name}
                    </span>
                    <div className="flex items-center gap-3">
                      <span className="font-mono text-sm font-bold text-[var(--text-primary)]">
                        {m.amount}
                      </span>
                      <span className={`badge ${m.badgeClass}`}>{m.status}</span>
                    </div>
                  </div>
                  <p className="text-xs text-[var(--text-secondary)]">{m.note}</p>
                </div>
              ))}
            </div>

            <div className="pt-3 border-t border-[var(--border)] flex flex-wrap items-center justify-between gap-2 text-xs font-mono text-[var(--text-secondary)]">
              <span>Deposited: $3,000</span>
              <span>Released: $1,640 · Locked: $1,360</span>
            </div>
          </div>
        </div>
      </section>

      {/* Three Concrete Safeguards */}
      <section className="flex flex-col gap-6">
        <div className="flex flex-col gap-2">
          <span className="text-xs font-mono uppercase tracking-wider text-[var(--primary-light)]">
            Built-In Protections
          </span>
          <h2 className="text-2xl sm:text-3xl font-bold">
            Clear rules for money, conflicts, and timelines
          </h2>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-6">
          {SAFEGUARDS.map((item) => (
            <div key={item.title} className="card flex flex-col gap-3">
              <h3 className="text-lg font-bold text-[var(--text-primary)]">{item.title}</h3>
              <p className="prose-measure text-sm text-[var(--text-secondary)]">{item.body}</p>
            </div>
          ))}
        </div>
      </section>

      {/* 4-Step Flow */}
      <section className="card flex flex-col gap-6">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <h2 className="text-xl font-bold">How Every Contract Flows</h2>
          <Link href="/how-it-works" className="btn-secondary py-2 px-4 text-xs">
            Read Full Rules
          </Link>
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-6">
          {FLOW_STEPS.map((s) => (
            <div key={s.step} className="flex flex-col gap-2">
              <span className="font-mono text-xs font-bold text-[var(--primary-light)]">
                STEP {s.step}
              </span>
              <h3 className="text-base font-bold">{s.title}</h3>
              <p className="text-sm text-[var(--text-secondary)]">{s.desc}</p>
            </div>
          ))}
        </div>
      </section>

      {/* Footer with only real, working routes */}
      <footer className="border-t border-[var(--border)] pt-8 pb-4 flex flex-wrap items-center justify-between gap-4 text-xs text-[var(--text-muted)]">
        <span className="font-mono">FairPay · Deterministic Milestone Escrow</span>
        <div className="flex flex-wrap gap-6">
          <Link href="/sandbox" className="hover:text-[var(--text-primary)]">Sandbox</Link>
          <Link href="/create" className="hover:text-[var(--text-primary)]">Create Contract</Link>
          <Link href="/jobs" className="hover:text-[var(--text-primary)]">Job Board</Link>
          <Link href="/arbitrate" className="hover:text-[var(--text-primary)]">Arbitration</Link>
          <Link href="/how-it-works" className="hover:text-[var(--text-primary)]">How It Works</Link>
        </div>
      </footer>
    </div>
  );
}
