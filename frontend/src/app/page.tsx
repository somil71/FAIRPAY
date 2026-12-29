"use client";
import React, { useState } from "react";
import Link from "next/link";
import { MoneyRail } from "@/components/shared/MoneyRail";
import { StatusBadge } from "@/components/shared/StatusBadge";
import { FairPayLogo } from "@/components/shared/FairPayLogo";

const WORKSPACE_MILESTONES = [
  {
    id: "M1",
    title: "API Schema & Core Auth",
    amount: "$1,000",
    kind: "released" as const,
    label: "Released",
    detail: "SHA-256 verified · Paid to 0x4a5b...2a3b",
  },
  {
    id: "M2",
    title: "Checkout & Webhook Sync",
    amount: "$1,200",
    kind: "held" as const,
    label: "48h Review",
    detail: "Auto-releases Dec 31, 2026 · 18:00 UTC if silent",
  },
  {
    id: "M3",
    title: "UI Polish & Docs",
    amount: "$800",
    kind: "locked" as const,
    label: "Locked",
    detail: "Reserved in container · Unilateral clawback blocked",
  },
];

const PRODUCT_SURFACES = [
  {
    tag: "01 · Live Checkout",
    title: "Interactive Sandbox",
    desc: "Fund a $250 test milestone with Base Sepolia USDC or Stripe Test Card, trigger a 20% partial dispute, and inspect the settlement receipt.",
    href: "/sandbox",
    cta: "Open Sandbox",
  },
  {
    tag: "02 · Verification",
    title: "12-Project Concurrent Engine",
    desc: "Isolated per-project Rust vaults verify SHA-256 deliverables in parallel at $0 gas—slow projects never block healthy ones.",
    href: "/how-it-works",
    cta: "See Timeline",
  },
  {
    tag: "03 · Transparency",
    title: "Zero Hidden Cuts",
    desc: "0% FairPay platform fee during beta, sponsored Passkey gas on Base, and exact worked examples before you lock a cent.",
    href: "/pricing",
    cta: "View Pricing",
  },
];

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
    <div className="flex flex-col gap-14 py-2">
      {/* Top Brand + Hero + Product Placement */}
      <section className="grid grid-cols-1 lg:grid-cols-12 gap-10 items-start">
        <div className="lg:col-span-6 flex flex-col gap-6">
          <div className="flex flex-wrap items-center gap-3">
            <span className="highlight-pill">★ Zero User Gas · 48h Anti-Ghosting</span>
          </div>

          <h1 className="font-[family-name:var(--font-serif)] text-4xl sm:text-5xl font-bold tracking-tight leading-[1.1] text-[var(--heading-color)]">
            Milestone escrow that never leaves a developer stranded.
          </h1>

          <p className="prose-measure text-base text-[var(--text-secondary)]">
            Clients and developers agree on costs and milestones upfront. Funds sit in isolated containers, deliverables verify objectively, and approved work releases automatically—even if someone stops replying.
          </p>

          <div className="flex flex-wrap items-center gap-3 pt-1">
            <Link href="/sandbox" className="btn-primary">
              Try Live Sandbox
            </Link>
            <Link href="/onboarding" className="btn-secondary">
              Choose Your Role
            </Link>
            <Link href="/create" className="btn-secondary">
              Create Contract
            </Link>
          </div>

          <div className="grid grid-cols-3 gap-4 pt-4 border-t border-[var(--border)] font-mono text-xs">
            <div>
              <div className="text-[var(--text-secondary)]">PLATFORM FEE</div>
              <div className="text-base font-bold text-[var(--released)] mt-0.5">0% Beta</div>
            </div>
            <div>
              <div className="text-[var(--text-secondary)]">AUTO-RELEASE</div>
              <div className="text-base font-bold text-[var(--heading-color)] mt-0.5">48 Hours</div>
            </div>
            <div>
              <div className="text-[var(--text-secondary)]">DISPUTE MODEL</div>
              <div className="text-base font-bold text-[var(--info)] mt-0.5">Partial Split</div>
            </div>
          </div>
        </div>

        {/* Product Placement: Embedded Live Workspace Frame */}
        <div className="lg:col-span-6 flex flex-col gap-4">
          <div className="rounded-xl border border-[var(--border-light)] bg-[var(--bg-secondary)] shadow-[var(--glow-primary)] overflow-hidden">
            {/* Window Chrome */}
            <div className="px-4 py-3 bg-[#142C35] border-b border-[#9EC2CF]/20 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <FairPayLogo size={22} showWordmark={false} />
                <span className="font-mono text-xs font-semibold text-white">
                  app.fairpay / contracts / #FP-1042
                </span>
              </div>
              <StatusBadge kind="held" label="Ends Dec 31, 2026 · 18:00 UTC" />
            </div>

            <div className="p-4 sm:p-5 flex flex-col gap-4">
              <MoneyRail
                totalUsd={3000}
                releasedUsd={1000}
                lockedUsd={2000}
                interactive
                label="Interactive Money Rail · Drag Partial Dispute"
              />

              <div className="flex flex-col gap-2.5">
                {WORKSPACE_MILESTONES.map((m) => (
                  <div
                    key={m.id}
                    className="p-3.5 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)] flex flex-wrap items-center justify-between gap-3"
                  >
                    <div className="flex flex-col gap-0.5 min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-xs font-bold text-[var(--info)]">{m.id}</span>
                        <span className="text-sm font-semibold text-[var(--heading-color)] truncate">
                          {m.title}
                        </span>
                      </div>
                      <span className="text-xs text-[var(--text-secondary)]">{m.detail}</span>
                    </div>
                    <div className="flex items-center gap-3 shrink-0">
                      <span className="font-mono text-sm font-bold text-[var(--heading-color)] tabular-nums">
                        {m.amount}
                      </span>
                      <StatusBadge kind={m.kind} label={m.label} />
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* Product Placement Strip */}
      <section className="flex flex-col gap-5">
        <div className="flex flex-wrap items-end justify-between gap-2">
          <div>
            <span className="font-mono text-xs uppercase tracking-wider text-[var(--info)]">
              Inside the Product
            </span>
            <h2 className="text-2xl font-bold mt-1">Explore FairPay Live</h2>
          </div>
          <Link href="/security" className="text-sm font-semibold underline">
            Security &amp; Beta Limits →
          </Link>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-6">
          {PRODUCT_SURFACES.map((p) => (
            <div key={p.title} className="card flex flex-col justify-between gap-4">
              <div className="flex flex-col gap-2">
                <span className="font-mono text-xs font-semibold text-[var(--info)]">{p.tag}</span>
                <h3 className="text-lg font-bold">{p.title}</h3>
                <p className="text-sm text-[var(--text-secondary)]">{p.desc}</p>
              </div>
              <Link href={p.href} className="btn-secondary w-fit">
                {p.cta}
              </Link>
            </div>
          ))}
        </div>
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

      {/* Brand Footer */}
      <footer className="border-t border-[var(--border)] pt-6 pb-4 flex flex-wrap items-center justify-between gap-4 text-xs text-[var(--text-secondary)]">
        <FairPayLogo size={26} subtitle="Deterministic Milestone Escrow" />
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
