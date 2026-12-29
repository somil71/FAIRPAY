"use client";
import React, { useState } from "react";
import Link from "next/link";

export default function OnboardingPage() {
  const [role, setRole] = useState<"client" | "developer">("client");

  return (
    <div className="max-w-3xl mx-auto flex flex-col gap-8 py-4">
      <header className="flex flex-col gap-2">
        <span className="badge badge--active w-fit">● Onboarding</span>
        <h1 className="text-3xl font-bold">Choose Your Role</h1>
        <p className="text-sm text-[var(--text-secondary)]">
          Pick how you plan to use FairPay, then try a sample contract in the Live Sandbox with zero real money.
        </p>
      </header>

      <div className="grid grid-cols-1 sm:grid-cols-2 gap-6">
        <button
          type="button"
          onClick={() => setRole("client")}
          className={`card text-left flex flex-col gap-2 ${
            role === "client" ? "border-[#34748A] ring-2 ring-[#34748A]/30" : ""
          }`}
        >
          <span className="font-mono text-xs uppercase text-[#34748A] font-semibold">Client</span>
          <h2 className="text-xl font-bold">I am hiring &amp; funding milestones</h2>
          <p className="text-sm text-[var(--text-secondary)]">
            Lock funds per milestone, verify deliverables, and dispute only the contested slice if something needs fixing.
          </p>
        </button>

        <button
          type="button"
          onClick={() => setRole("developer")}
          className={`card text-left flex flex-col gap-2 ${
            role === "developer" ? "border-[#34748A] ring-2 ring-[#34748A]/30" : ""
          }`}
        >
          <span className="font-mono text-xs uppercase text-[#34748A] font-semibold">Developer</span>
          <h2 className="text-xl font-bold">I am delivering work &amp; getting paid</h2>
          <p className="text-sm text-[var(--text-secondary)]">
            Protected by a one-way work lock and a 48-hour auto-release timer so you never get ghosted after delivery.
          </p>
        </button>
      </div>

      <div className="card flex flex-wrap items-center justify-between gap-4">
        <div className="flex flex-col gap-1">
          <span className="font-bold text-base">
            Selected: {role === "client" ? "Client Flow" : "Developer Flow"}
          </span>
          <span className="text-sm text-[var(--text-secondary)]">
            Try funding, submitting, and partial disputes risk-free in the sandbox.
          </span>
        </div>
        <div className="flex flex-wrap gap-3">
          <Link href="/sandbox" className="btn-primary">Try Sample in Sandbox</Link>
          <Link href={role === "client" ? "/create" : "/jobs"} className="btn-secondary">
            {role === "client" ? "Create Real Contract" : "Browse Job Board"}
          </Link>
        </div>
      </div>
    </div>
  );
}
