"use client";
import React, { useState } from "react";
import { MoneyRail } from "@/components/shared/MoneyRail";
import { StatusBadge } from "@/components/shared/StatusBadge";

interface SandboxEscrow {
  id: string;
  title: string;
  rail: "stripe-test" | "base-sepolia-usdc";
  totalUsd: number;
  lockedUsd: number;
  releasedUsd: number;
  refundedUsd: number;
  status: string;
  txHash: string;
  receiptId: string;
  updatedAt: string;
}

export default function SandboxCheckoutPage() {
  const [title, setTitle] = useState("API Integration Milestone");
  const [amountUsd, setAmountUsd] = useState("250");
  const [rail, setRail] = useState<"base-sepolia-usdc" | "stripe-test">("base-sepolia-usdc");
  const [escrow, setEscrow] = useState<SandboxEscrow | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const handleFund = async () => {
    setError(null);
    setBusy(true);
    try {
      const res = await fetch("/api/sandbox/fund", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title, amountUsd: Number(amountUsd), rail }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || "Unable to fund sandbox escrow.");
      setEscrow(data);
    } catch (e: any) {
      setError(e?.message || "Failed to connect to backend sandbox.");
    } finally {
      setBusy(false);
    }
  };

  const handleAction = async (action: "submit" | "auto_release" | "partial_dispute") => {
    if (!escrow) return;
    setError(null);
    setBusy(true);
    try {
      const res = await fetch(`/api/sandbox/${escrow.id}/action`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action, disputedPercent: 20 }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || "Sandbox action failed.");
      setEscrow(data);
    } catch (e: any) {
      setError(e?.message || "Sandbox action failed.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="max-w-4xl mx-auto flex flex-col gap-10 py-6">
      <header className="flex flex-col gap-3">
        <span className="badge badge--active w-fit">Live Beta Sandbox</span>
        <h1 className="text-4xl font-bold tracking-tight">Interactive Escrow Checkout</h1>
        <p className="prose-measure text-sm text-[var(--text-secondary)]">
          Test the full FairPay lifecycle without spending real money: fund a milestone via Base Sepolia USDC or Stripe Test Mode, trigger a 20% partial dispute, or simulate a 48h auto-release.
        </p>
      </header>

      {error && (
        <div role="alert" className="card border-[var(--danger)] text-sm text-[var(--danger)]">
          {error}
        </div>
      )}

      <section className="card flex flex-col gap-6">
        <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
          <label className="flex flex-col gap-2 text-sm">
            <span className="font-mono text-xs uppercase text-[var(--text-secondary)]">Milestone Title</span>
            <input
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              className="bg-[var(--bg-primary)] border border-[var(--border-light)] rounded-lg px-4 py-3 text-[var(--text-primary)]"
            />
          </label>
          <label className="flex flex-col gap-2 text-sm">
            <span className="font-mono text-xs uppercase text-[var(--text-secondary)]">Amount (USD)</span>
            <input
              type="number"
              min={1}
              max={10000}
              value={amountUsd}
              onChange={(e) => setAmountUsd(e.target.value)}
              className="bg-[var(--bg-primary)] border border-[var(--border-light)] rounded-lg px-4 py-3 font-mono text-[var(--text-primary)]"
            />
          </label>
        </div>

        <div className="flex flex-wrap gap-3">
          <button
            type="button"
            onClick={() => setRail("base-sepolia-usdc")}
            className={rail === "base-sepolia-usdc" ? "btn-primary" : "btn-secondary"}
          >
            Base Sepolia USDC
          </button>
          <button
            type="button"
            onClick={() => setRail("stripe-test")}
            className={rail === "stripe-test" ? "btn-primary" : "btn-secondary"}
          >
            Stripe Test Card
          </button>
        </div>

        <div>
          <button type="button" disabled={busy} onClick={handleFund} className="btn-primary">
            {busy ? "Processing..." : "Fund Sandbox Escrow"}
          </button>
        </div>
      </section>

      {escrow && (
        <div className="flex flex-col gap-6">
          <MoneyRail
            totalUsd={escrow.totalUsd}
            releasedUsd={escrow.releasedUsd}
            lockedUsd={escrow.lockedUsd}
            disputedUsd={escrow.status === "PARTIAL_DISPUTE" ? escrow.lockedUsd : 0}
            label={`Money Rail · ${escrow.id}`}
          />
          <section className="card flex flex-col gap-6">
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div>
                <span className="font-mono text-xs text-[var(--text-muted)]">{escrow.id}</span>
                <h2 className="text-2xl font-bold">{escrow.title}</h2>
              </div>
              <StatusBadge
                kind={
                  escrow.status === "RELEASED"
                    ? "released"
                    : escrow.status === "PARTIAL_DISPUTE"
                    ? "disputed"
                    : escrow.status === "SUBMITTED"
                    ? "held"
                    : "locked"
                }
                label={escrow.status}
              />
            </div>

            <div className="text-xs font-mono text-[var(--text-secondary)]">
              Updated:{" "}
              {new Intl.DateTimeFormat("en-US", {
                year: "numeric",
                month: "short",
                day: "numeric",
                hour: "2-digit",
                minute: "2-digit",
                timeZoneName: "short",
              }).format(new Date(escrow.updatedAt))}
            </div>

          <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 font-mono">
            <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
              <div className="text-xs text-[var(--text-muted)]">LOCKED</div>
              <div className="text-xl font-bold">${escrow.lockedUsd}</div>
            </div>
            <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
              <div className="text-xs text-[var(--text-muted)]">RELEASED</div>
              <div className="text-xl font-bold text-[var(--primary-light)]">${escrow.releasedUsd}</div>
            </div>
            <div className="p-4 rounded-lg bg-[var(--bg-primary)] border border-[var(--border)]">
              <div className="text-xs text-[var(--text-muted)]">RECEIPT</div>
              <div className="text-sm font-bold truncate">{escrow.receiptId}</div>
            </div>
          </div>

          <div className="text-xs font-mono text-[var(--text-secondary)] break-all">
            Settlement Hash: {escrow.txHash}
          </div>

          <div className="flex flex-wrap gap-3">
            <button type="button" disabled={busy} onClick={() => handleAction("submit")} className="btn-secondary">
              Submit Deliverable
            </button>
            <button type="button" disabled={busy} onClick={() => handleAction("partial_dispute")} className="btn-secondary">
              Trigger 20% Partial Dispute
            </button>
            <button type="button" disabled={busy} onClick={() => handleAction("auto_release")} className="btn-primary">
              Simulate 48h Auto-Release
            </button>
          </div>
        </section>
        </div>
      )}
    </div>
  );
}
