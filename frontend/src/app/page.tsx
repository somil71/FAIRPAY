"use client";
import React, { useState } from "react";
import Link from "next/link";
import { MoneyRail } from "@/components/shared/MoneyRail";
import { StatusBadge } from "@/components/shared/StatusBadge";

const FAQ_ITEMS = [
  {
    q: "Where is my money held during a project?",
    a: "Funds sit in an isolated per-project escrow container (smart contract on Base or regulated sandbox/Stripe rail)—never mixed with company operating funds.",
  },
  {
    q: "What happens if a client stops replying after I deliver?",
    a: "Every submitted milestone starts a 48-hour review timer with an exact timestamp. If the client does not approve or open a staked dispute before that time, funds release automatically.",
  },
  {
    q: "What if we disagree on only part of a milestone?",
    a: "FairPay supports partial disputes: if 20% is contested, the undisputed 80% pays out immediately so the developer is never left stranded.",
  },
];

export default function HomePage() {
  const [roleView, setRoleView] = useState<"client" | "developer">("client");

  return (
    <div className="flex flex-col gap-12 py-2">
      {/* Hero */}
      <section className="flex flex-col gap-6">
        <div className="flex flex-wrap items-center gap-3">
          <span className="highlight-pill">★ Live Beta Sandbox Ready</span>
          <span className="text-xs font-mono text-[var(--text-secondary)]">
            Zero user gas · Deterministic settlement
          </span>
        </div>

        <h1 className="font-[family-name:var(--font-serif)] text-4xl sm:text-5xl font-bold tracking-tight leading-[1.12] text-[var(--heading-color)] max-w-3xl">
          Milestone escrow that never leaves a developer stranded.
        </h1>

        <p className="prose-measure text-base text-[var(--text-secondary)]">
          See exactly how much is locked, where it is held, what happens next, and when it releases—before you commit a dollar.
        </p>

        <div className="flex flex-wrap items-center gap-3">
          <Link href="/sandbox" className="btn-primary">
            Try Live Sandbox
          </Link>
          <Link href="/onboarding" className="btn-secondary">
            Choose Your Role
          </Link>
          <Link href="/pricing" className="btn-secondary">
            View Fees
          </Link>
        </div>
      </section>

      {/* Signature Element: Interactive Money Rail */}
      <section className="flex flex-col gap-4">
        <div className="flex flex-wrap items-end justify-between gap-2">
          <div>
            <h2 className="text-xl font-bold text-[var(--heading-color)]">
              Interactive Money Rail
            </h2>
            <p className="text-sm text-[var(--text-secondary)]">
              Drag the dispute slider to see how FairPay splits a $3,000 contract ($1,000 already released, $2,000 in active review).
            </p>
          </div>
          <StatusBadge kind="held" label="Ends Dec 31, 2026 · 18:00 UTC" />
        </div>
        <MoneyRail
          totalUsd={3000}
          releasedUsd={1000}
          lockedUsd={2000}
          interactive
          label="Contract #FP-1042 · Live Split Preview"
        />
      </section>

      {/* Both Roles: Client vs Developer */}
      <section className="card flex flex-col gap-5">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border)] pb-4">
          <h2 className="text-xl font-bold">Built for Both Sides of the Contract</h2>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              onClick={() => setRoleView("client")}
              className={roleView === "client" ? "btn-primary" : "btn-secondary"}
            >
              Clients
            </button>
            <button
              type="button"
              onClick={() => setRoleView("developer")}
              className={roleView === "developer" ? "btn-primary" : "btn-secondary"}
            >
              Developers
            </button>
          </div>
        </div>

        {roleView === "client" ? (
          <div className="grid grid-cols-1 md:grid-cols-3 gap-6">
            <div>
              <h3 className="text-base font-bold mb-1">Fund per milestone</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                Lock 100% upfront or fund one milestone at a time—developers cannot start unfunded milestones.
              </p>
            </div>
            <div>
              <h3 className="text-base font-bold mb-1">Verify before release</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                Check SHA-256 artifact hashes, GitHub commits, or review deliverables within a 48h window.
              </p>
            </div>
            <div>
              <h3 className="text-base font-bold mb-1">Dispute only the gap</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                Approve the 80% that works and hold only the 20% that needs revision.
              </p>
            </div>
          </div>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-3 gap-6">
            <div>
              <h3 className="text-base font-bold mb-1">One-way work lock</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                Once you start a milestone, the client cannot withdraw locked funds or cancel unilaterally.
              </p>
            </div>
            <div>
              <h3 className="text-base font-bold mb-1">48h anti-ghosting timer</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                If a client disappears after you submit, the review deadline triggers automatic payout.
              </p>
            </div>
            <div>
              <h3 className="text-base font-bold mb-1">Portable reputation</h3>
              <p className="text-sm text-[var(--text-secondary)]">
                Every settled contract builds verifiable history you own—never trapped on one platform.
              </p>
            </div>
          </div>
        )}
      </section>

      {/* Protections & Fees Summary */}
      <section className="grid grid-cols-1 md:grid-cols-2 gap-6">
        <div className="card flex flex-col gap-3">
          <h2 className="text-lg font-bold">Core Protections</h2>
          <ul className="space-y-2 text-sm text-[var(--text-secondary)]">
            <li>• Exact conservation: <span className="font-mono text-[var(--text-primary)]">Deposited = Released + Locked + Refunded</span></li>
            <li>• Staked dispute bonds deter bad-faith freezes and pay arbitration fees</li>
            <li>• Timeout escalation if an arbitrator stalls past the ruling window</li>
          </ul>
          <Link href="/security" className="text-sm font-semibold underline mt-1">
            Read Security &amp; Limits →
          </Link>
        </div>

        <div className="card flex flex-col gap-3">
          <h2 className="text-lg font-bold">Transparent Fees</h2>
          <ul className="space-y-2 text-sm text-[var(--text-secondary)]">
            <li>• Off-chain Rust verification &amp; local simulation: <span className="font-mono text-[#1B7F4B] font-semibold">$0.00</span></li>
            <li>• Passkey Smart Wallet gas on Base: <span className="font-mono text-[#1B7F4B] font-semibold">$0 user gas</span> (sponsored)</li>
            <li>• Platform fee on milestone release: <span className="font-mono text-[var(--text-primary)] font-semibold">0% in Beta</span></li>
          </ul>
          <Link href="/pricing" className="text-sm font-semibold underline mt-1">
            See Worked $3,000 Example →
          </Link>
        </div>
      </section>

      {/* FAQ */}
      <section className="card flex flex-col gap-4">
        <h2 className="text-xl font-bold">Frequently Asked Questions</h2>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-6">
          {FAQ_ITEMS.map((item) => (
            <div key={item.q} className="flex flex-col gap-1.5">
              <h3 className="text-sm font-bold text-[var(--heading-color)]">{item.q}</h3>
              <p className="text-sm text-[var(--text-secondary)]">{item.a}</p>
            </div>
          ))}
        </div>
      </section>

      {/* Footer */}
      <footer className="border-t border-[var(--border)] pt-6 pb-4 flex flex-wrap items-center justify-between gap-4 text-xs text-[var(--text-secondary)]">
        <span className="font-mono text-[var(--heading-color)] font-semibold">FairPay · Milestone Escrow</span>
        <div className="flex flex-wrap gap-5">
          <Link href="/how-it-works">How It Works</Link>
          <Link href="/pricing">Pricing</Link>
          <Link href="/security">Security</Link>
          <Link href="/legal">Legal</Link>
          <Link href="/help">Help &amp; Status</Link>
        </div>
      </footer>
    </div>
  );
}
