"use client";
import React, { useState } from "react";
import Link from "next/link";
import { MoneyRail } from "@/components/shared/MoneyRail";
import { StatusBadge } from "@/components/shared/StatusBadge";

const ROLE_DETAILS = {
  client: {
    badge: "Client Workflow",
    steps: [
      { title: "1. Define Milestones & Budget", desc: "Split the project into clear deliverables with exact dollar/BPS allocations and a 48h review window." },
      { title: "2. Fund Upfront or Per Milestone", desc: "Developers cannot start an unfunded milestone, and unstarted contracts can be cancelled for a 100% refund." },
      { title: "3. Verify or Partially Dispute", desc: "Approve work to release funds, or dispute only the contested percentage (e.g. 20%) while paying out the rest." },
    ],
    rail: { totalUsd: 2000, releasedUsd: 800, lockedUsd: 1200, label: "Sample Client View · $2,000 Contract" },
    primaryHref: "/create",
    primaryLabel: "Create Real Contract",
  },
  developer: {
    badge: "Developer Workflow",
    steps: [
      { title: "1. Lock Terms Before Starting", desc: "Accept the exact terms_hash so scope, payout amounts, and review deadlines cannot be altered silently." },
      { title: "2. Protected by One-Way Work Lock", desc: "The moment you start a milestone, unilateral client withdrawal is blocked—your budget stays reserved." },
      { title: "3. 48-Hour Auto-Release Safety Net", desc: "Submit your deliverable hash or GitHub commit; if the client goes silent past 48h, payment releases automatically." },
    ],
    rail: { totalUsd: 2000, releasedUsd: 1600, lockedUsd: 400, label: "Sample Developer View · 80% Released + 20% In Review" },
    primaryHref: "/jobs",
    primaryLabel: "Browse Job Board",
  },
};

export default function OnboardingPage() {
  const [role, setRole] = useState<"client" | "developer">("client");
  const info = ROLE_DETAILS[role];

  return (
    <div className="flex flex-col gap-8 py-2">
      <header className="flex flex-wrap items-end justify-between gap-4">
        <div className="flex flex-col gap-2">
          <span className="badge badge--active w-fit">● Onboarding</span>
          <h1 className="text-3xl sm:text-4xl font-bold">Choose Your Role</h1>
          <p className="prose-measure text-sm text-[var(--text-secondary)]">
            Pick how you plan to use FairPay to preview your exact protections, money flow, and next steps.
          </p>
        </div>
        <div className="flex flex-wrap gap-3">
          <Link href="/sandbox" className="btn-primary">Try Sample in Sandbox</Link>
          <Link href={info.primaryHref} className="btn-secondary">{info.primaryLabel}</Link>
        </div>
      </header>

      {/* Role Selector */}
      <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
        <button
          type="button"
          onClick={() => setRole("client")}
          className={`card text-left flex flex-col gap-2 ${
            role === "client" ? "border-[#34748A] ring-2 ring-[#34748A]/30" : ""
          }`}
        >
          <div className="flex items-center justify-between w-full">
            <span className="font-mono text-xs uppercase text-[#34748A] font-semibold">Client</span>
            {role === "client" && <StatusBadge kind="locked" label="Selected" />}
          </div>
          <h2 className="text-xl font-bold">I am hiring &amp; funding milestones</h2>
          <p className="text-sm text-[var(--text-secondary)]">
            Lock funds per milestone, verify deliverables objectively, and dispute only the contested slice if something needs fixing.
          </p>
        </button>

        <button
          type="button"
          onClick={() => setRole("developer")}
          className={`card text-left flex flex-col gap-2 ${
            role === "developer" ? "border-[#34748A] ring-2 ring-[#34748A]/30" : ""
          }`}
        >
          <div className="flex items-center justify-between w-full">
            <span className="font-mono text-xs uppercase text-[#34748A] font-semibold">Developer</span>
            {role === "developer" && <StatusBadge kind="released" label="Selected" />}
          </div>
          <h2 className="text-xl font-bold">I am delivering work &amp; getting paid</h2>
          <p className="text-sm text-[var(--text-secondary)]">
            Protected by a one-way work lock and a 48-hour auto-release timer so you never get ghosted after delivery.
          </p>
        </button>
      </div>

      {/* Live Role Preview: Money Rail + 3-Step Flow */}
      <MoneyRail
        totalUsd={info.rail.totalUsd}
        releasedUsd={info.rail.releasedUsd}
        lockedUsd={info.rail.lockedUsd}
        interactive
        label={info.rail.label}
      />

      <section className="grid grid-cols-1 md:grid-cols-3 gap-6">
        {info.steps.map((s) => (
          <div key={s.title} className="card flex flex-col gap-2">
            <h3 className="text-base font-bold">{s.title}</h3>
            <p className="text-sm text-[var(--text-secondary)]">{s.desc}</p>
          </div>
        ))}
      </section>
    </div>
  );
}
