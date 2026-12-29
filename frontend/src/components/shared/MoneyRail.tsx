"use client";
import React, { useState } from "react";

interface MoneyRailProps {
  totalUsd: number;
  releasedUsd: number;
  lockedUsd: number;
  disputedUsd?: number;
  interactive?: boolean;
  label?: string;
}

/**
 * Signature Money Rail: shows Released (#1B7F4B), Locked (#34748A), and
 * Held/Disputed (#925F00 / #B3362D) funds with an optional interactive
 * partial-dispute slider so visitors can see the exact split live.
 */
export function MoneyRail({
  totalUsd,
  releasedUsd,
  lockedUsd,
  disputedUsd = 0,
  interactive = false,
  label = "Money Rail",
}: MoneyRailProps) {
  const [disputePct, setDisputePct] = useState<number>(20);

  const safeTotal = Math.max(1, totalUsd);
  const effectiveDisputed = interactive
    ? Math.round((lockedUsd * disputePct) / 100)
    : disputedUsd;
  const effectiveImmediateRelease = interactive
    ? lockedUsd - effectiveDisputed
    : 0;
  const effectiveReleased = interactive
    ? releasedUsd + effectiveImmediateRelease
    : releasedUsd;
  const effectiveLocked = interactive ? 0 : Math.max(0, lockedUsd - disputedUsd);

  const releasedPct = Math.round((effectiveReleased / safeTotal) * 100);
  const lockedPct = Math.round((effectiveLocked / safeTotal) * 100);
  const disputedBarPct = Math.max(0, 100 - releasedPct - lockedPct);

  const fmt = (n: number) => `$${n.toLocaleString("en-US")}`;

  return (
    <div className="card flex flex-col gap-4" aria-label={label}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs font-mono font-semibold uppercase tracking-wider text-[var(--text-secondary)]">
          {label}
        </span>
        <span className="font-mono text-sm font-bold text-[var(--heading-color)] tabular-nums">
          Total: {fmt(totalUsd)}
        </span>
      </div>

      {/* Segmented Rail */}
      <div className="h-4 w-full rounded-full overflow-hidden bg-[var(--bg-elevated)] border border-[var(--border)] flex">
        {releasedPct > 0 && (
          <div
            style={{ width: `${releasedPct}%`, backgroundColor: "#1B7F4B" }}
            className="h-full transition-all duration-200"
            title={`Released: ${fmt(effectiveReleased)}`}
          />
        )}
        {lockedPct > 0 && (
          <div
            style={{ width: `${lockedPct}%`, backgroundColor: "#34748A" }}
            className="h-full transition-all duration-200"
            title={`Locked: ${fmt(effectiveLocked)}`}
          />
        )}
        {disputedBarPct > 0 && (
          <div
            style={{
              width: `${disputedBarPct}%`,
              backgroundColor: interactive ? "#925F00" : "#B3362D",
            }}
            className="h-full transition-all duration-200"
            title={`Held / Disputed: ${fmt(effectiveDisputed)}`}
          />
        )}
      </div>

      {/* Status Legend (Always colour + icon + label + aligned amount) */}
      <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5 text-xs font-mono tabular-nums">
        <div className="flex flex-col gap-0.5 px-3 py-2 rounded-lg bg-[#1B7F4B]/15 text-[var(--released)] font-semibold min-w-0">
          <span className="truncate">✓ Released</span>
          <span className="text-sm font-bold">{fmt(effectiveReleased)}</span>
        </div>
        <div className="flex flex-col gap-0.5 px-3 py-2 rounded-lg bg-[#34748A]/15 text-[var(--info)] font-semibold min-w-0">
          <span className="truncate">● Locked</span>
          <span className="text-sm font-bold">{fmt(effectiveLocked)}</span>
        </div>
        <div className="flex flex-col gap-0.5 px-3 py-2 rounded-lg bg-[#925F00]/15 text-[var(--held)] font-semibold min-w-0">
          <span className="truncate">◷ Held · {interactive ? `${disputePct}%` : `${disputedBarPct}%`}</span>
          <span className="text-sm font-bold">{fmt(effectiveDisputed)}</span>
        </div>
      </div>

      {interactive && (
        <div className="pt-2 border-t border-[var(--border)] flex flex-col gap-2 select-none">
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <label htmlFor="money-rail-slider" className="font-semibold text-[var(--heading-color)]">
              Drag partial dispute percentage: {disputePct}%
            </label>
            <span className="font-mono text-[var(--text-secondary)]">
              Undisputed {100 - disputePct}% ({fmt(effectiveImmediateRelease)}) pays out immediately
            </span>
          </div>
          <input
            id="money-rail-slider"
            type="range"
            min={0}
            max={100}
            step={5}
            value={disputePct}
            onChange={(e) => setDisputePct(Number(e.target.value))}
            className="w-full accent-[#34748A] cursor-pointer"
          />
        </div>
      )}
    </div>
  );
}
